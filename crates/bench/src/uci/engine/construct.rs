//! The bounded engine constructor and constructor-failure cleanup.
//!
//! Every partial-construction path performs its own bounded cleanup and
//! joins every error structurally (parent correction 4, items 2-4):
//! - the direct child is always reaped or explicitly reported
//!   `CleanupIncomplete`;
//! - every observed exit status (including non-success) is recorded;
//! - stdout is drained to EOF inside a budget when a pipe exists, and a
//!   pipe still held afterwards (e.g. by a descendant) is an explicit
//!   `CleanupIncomplete` — no process is ever signaled beyond the direct
//!   child;
//! - the wait deadline is an OBSERVATION deadline: a status first
//!   observed after it is late, the reap is retained for ownership, and
//!   the timeout is still recorded;
//! - local descriptors (our stdin write end, the drain reader) are
//!   closed on every path.

use std::io;
use std::path::Path;
use std::process::{Child, ChildStdout, ExitStatus};
use std::time::Instant;

use super::super::config::TimeoutConfig;
use super::super::deadline::Deadline;
use super::super::error::{EngineError, EngineErrors, ErrorKind, ErrorStage};
use super::super::pipe::{LineReader, PipeWriter, sleep_slice};
#[cfg(target_os = "linux")]
use super::ops::real_spawn;
use super::ops::{CleanupOps, ESRCH, RealOps, SpawnGuard};
use super::{ChildState, UciEngine};

/// Bounded explicit cleanup of a child not yet owned by an engine
/// (constructor failure paths). Aggregates every failure
/// deterministically — kill result, wait result, late observation,
/// non-success status, incomplete marker, drain result — and never drops
/// a simultaneous error. An observed exit status is the only proof of
/// reaping. `stdout` hands over an already-extracted stdout pipe for the
/// post-reap drain; when `None`, the pipe is taken from the child here
/// (if it was never piped, there is nothing to drain).
pub(crate) fn cleanup_child(
    child: &mut Child,
    ops: &dyn CleanupOps,
    wait_deadline: Deadline,
    drain_deadline: Deadline,
    errors: &mut EngineErrors,
    stdout: Option<ChildStdout>,
) {
    // Resolve the drain reader first so every later early exit still
    // closes our own descriptors deterministically.
    let mut reader = match stdout.or_else(|| child.stdout.take()) {
        Some(stdout) => match LineReader::new(stdout) {
            Ok(reader) => Some(reader),
            Err(error) => {
                errors.push(error);
                None
            }
        },
        None => None,
    };
    // Close our own stdin write end so the child observes EOF.
    drop(child.stdin.take());

    let kill_error = ops.kill(child).err();
    let mut status: Option<ExitStatus> = None;
    let mut late = false;
    let mut wait_error: Option<io::Error> = None;
    loop {
        match ops.try_wait(child) {
            Ok(Some(observed)) => {
                // Observation boundary (correction 4 item 2 + review 4
                // P0): expiry is sampled immediately AFTER try_wait
                // returns and BEFORE the status is accepted. A status
                // first observed after the deadline is late even when the
                // call started before it; the reap is retained for
                // ownership but the timeout is still recorded.
                status = Some(observed);
                late = wait_deadline.expired();
                break;
            }
            Ok(None) => {
                if wait_deadline.expired() {
                    break;
                }
                sleep_slice();
            }
            Err(error) => {
                // Uncertain process state: stop waiting; no further
                // signaling is attempted from this path either.
                wait_error = Some(error);
                break;
            }
        }
    }
    let confirmed = status.is_some();
    if let Some(error) = kill_error {
        let esrch = error.raw_os_error() == Some(ESRCH);
        // ESRCH with a confirmed exit is not an error (the observed status
        // proves reaping); ESRCH without confirmation never is success.
        if !confirmed || !esrch {
            errors.push(EngineError::new(
                ErrorStage::Cleanup,
                ErrorKind::Io,
                format!("kill during constructor cleanup failed: {error}"),
            ));
        }
    }
    if let Some(error) = wait_error {
        errors.push(EngineError::new(
            ErrorStage::Cleanup,
            ErrorKind::Io,
            format!("try_wait failed during constructor cleanup: {error}"),
        ));
        errors.push(EngineError::new(
            ErrorStage::Cleanup,
            ErrorKind::CleanupIncomplete,
            "constructor cleanup ended with uncertain process state; \
             no further signaling attempted",
        ));
    } else if !confirmed {
        errors.push(EngineError::new(
            ErrorStage::Cleanup,
            ErrorKind::CleanupIncomplete,
            "child did not exit within the constructor cleanup budget",
        ));
    }
    if late {
        errors.push(EngineError::new(
            ErrorStage::Cleanup,
            ErrorKind::CleanupIncomplete,
            "child exit was first observed after the constructor cleanup \
             budget; the late reap is retained for ownership but the \
             timeout stands",
        ));
    }
    // Every observed non-success status is recorded, with no causality
    // claims (a natural exit can race the kill).
    if let Some(status) = status
        && !status.success()
    {
        errors.push(EngineError::new(
            ErrorStage::Cleanup,
            ErrorKind::CleanupIncomplete,
            format!("constructor cleanup observed non-success status {status}"),
        ));
    }
    // Post-reap drain within its own budget: EOF proves every write end
    // is closed; a pipe still held (e.g. by a descendant) is an explicit
    // CleanupIncomplete. Only an I/O observation — nobody is signaled.
    if confirmed
        && let Some(mut reader) = reader.take()
        && let Err(error) = reader.drain_to_eof(drain_deadline, ErrorStage::Cleanup)
    {
        errors.push(error);
    }
    // `reader` (when present) drops here, closing our read descriptor.
}

/// Collapses every error from one failed constructor into a single
/// returned error: the first error stays the primary (its stage/kind/
/// message/partial_nps are preserved) and every later error is retained
/// as a structured secondary — never flattened into text (parent
/// correction 4, item 4).
pub(crate) fn into_structured_error(errors: EngineErrors) -> EngineError {
    let mut iter = errors.errors.into_iter();
    let Some(mut primary) = iter.next() else {
        return EngineError::new(
            ErrorStage::Cleanup,
            ErrorKind::CleanupIncomplete,
            "constructor failed without a recorded error",
        );
    };
    primary.secondaries = iter.collect();
    primary
}

impl UciEngine {
    /// Spawns the engine and completes the bounded UCI handshake.
    /// Non-Linux targets refuse with `Unsupported` before spawning.
    pub fn new(path: &Path, timeouts: &TimeoutConfig) -> Result<Self, EngineError> {
        #[cfg(target_os = "linux")]
        {
            Self::new_with(path, timeouts, Box::new(RealOps), &real_spawn)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (path, timeouts);
            Err(EngineError::unsupported(
                ErrorStage::Spawn,
                "bounded direct-child UCI is only supported on Linux (poll-based I/O)",
            ))
        }
    }

    /// Injectable constructor for tests: custom cleanup ops (errno
    /// injection) and a custom spawn function (late-spawn simulation).
    #[cfg(target_os = "linux")]
    pub(crate) fn new_with(
        path: &Path,
        timeouts: &TimeoutConfig,
        ops: Box<dyn CleanupOps>,
        spawn: &dyn Fn(&Path) -> io::Result<Child>,
    ) -> Result<Self, EngineError> {
        timeouts.validate().map_err(|message| {
            EngineError::new(ErrorStage::Spawn, ErrorKind::InvalidConfig, message)
        })?;
        let spawn_start = Instant::now();
        let child = spawn(path).map_err(|error| {
            EngineError::new(
                ErrorStage::Spawn,
                ErrorKind::Io,
                format!("failed to spawn engine {}: {error}", path.display()),
            )
        })?;
        // The guard exists from this instant, before pipe extraction.
        let mut guard = SpawnGuard {
            child: Some(child),
            ops: ops.as_ref(),
        };
        let wait_deadline = Deadline::after(timeouts.kill);
        let drain_deadline = Deadline::after(timeouts.cleanup);
        // Spawn is not cancellable: detect a late return immediately and
        // clean up explicitly (the guard is disarmed only afterwards).
        if spawn_start.elapsed() > timeouts.spawn {
            let mut child = guard.disarm();
            let mut errors = EngineErrors::new();
            errors.push(EngineError::new(
                ErrorStage::Spawn,
                ErrorKind::Timeout,
                format!(
                    "spawn of {} returned after the {:?} spawn budget (spawn itself is not cancellable)",
                    path.display(),
                    timeouts.spawn
                ),
            ));
            cleanup_child(
                &mut child,
                ops.as_ref(),
                wait_deadline,
                drain_deadline,
                &mut errors,
                None,
            );
            return Err(into_structured_error(errors));
        }
        // Pipe extraction: every partial failure performs its own bounded
        // cleanup and joins all errors structurally — no error is left to
        // the guard's error-discarding Drop backstop.
        let mut errors = EngineErrors::new();
        let stdin = guard.child.as_mut().and_then(|child| child.stdin.take());
        let Some(stdin) = stdin else {
            errors.push(EngineError::new(
                ErrorStage::Spawn,
                ErrorKind::Io,
                "engine stdin was not piped",
            ));
            let mut child = guard.disarm();
            cleanup_child(
                &mut child,
                ops.as_ref(),
                wait_deadline,
                drain_deadline,
                &mut errors,
                None,
            );
            return Err(into_structured_error(errors));
        };
        let stdout = guard.child.as_mut().and_then(|child| child.stdout.take());
        let Some(stdout) = stdout else {
            errors.push(EngineError::new(
                ErrorStage::Spawn,
                ErrorKind::Io,
                "engine stdout was not piped",
            ));
            drop(stdin); // close our write end before cleanup
            let mut child = guard.disarm();
            cleanup_child(
                &mut child,
                ops.as_ref(),
                wait_deadline,
                drain_deadline,
                &mut errors,
                None,
            );
            return Err(into_structured_error(errors));
        };
        let writer = match PipeWriter::new(stdin) {
            Ok(writer) => writer,
            Err(error) => {
                errors.push(error);
                let mut child = guard.disarm();
                cleanup_child(
                    &mut child,
                    ops.as_ref(),
                    wait_deadline,
                    drain_deadline,
                    &mut errors,
                    Some(stdout),
                );
                return Err(into_structured_error(errors));
            }
        };
        let reader = match LineReader::new(stdout) {
            Ok(reader) => reader,
            Err(error) => {
                errors.push(error);
                // The failed LineReader::new consumed and closed the
                // stdout pipe, so no drain is possible: record that
                // explicitly instead of claiming drain confirmation.
                errors.push(EngineError::new(
                    ErrorStage::Cleanup,
                    ErrorKind::CleanupIncomplete,
                    "constructor cleanup could not drain stdout (reader \
                     construction failed)",
                ));
                drop(writer); // close our write end before cleanup
                let mut child = guard.disarm();
                cleanup_child(
                    &mut child,
                    ops.as_ref(),
                    wait_deadline,
                    drain_deadline,
                    &mut errors,
                    None,
                );
                return Err(into_structured_error(errors));
            }
        };
        let child = guard.disarm();
        drop(guard); // disarmed: Drop is a no-op and releases the ops borrow
        // Correction 5, item 4: the write-attempt counter is TEST-ONLY.
        // Two cfg-gated literals (cfg on let statements is bedrock-stable;
        // this avoids relying on cfg inside a struct literal, which cannot
        // be compile-checked before the test window). The production
        // literal is byte-identical to impl-5; only test builds add the
        // instrumentation field. Exactly one branch compiles per build, so
        // the moves of child/writer/reader/ops are never duplicated.
        #[cfg(not(test))]
        let mut engine = Self {
            child,
            state: ChildState::Running,
            writer: Some(writer),
            reader: Some(reader),
            name: "unknown".to_owned(),
            timeouts: *timeouts,
            ops,
            cleaned: false,
            drain_confirmed: false,
            cleanup_attempted: false,
            uncertain: false,
            terminal_result: None,
        };
        #[cfg(test)]
        let mut engine = Self {
            child,
            state: ChildState::Running,
            writer: Some(writer),
            reader: Some(reader),
            name: "unknown".to_owned(),
            timeouts: *timeouts,
            ops,
            cleaned: false,
            drain_confirmed: false,
            cleanup_attempted: false,
            uncertain: false,
            terminal_result: None,
            write_attempts: 0,
        };
        let handshake_deadline = Deadline::after(timeouts.handshake);
        if let Err(error) = engine.handshake(handshake_deadline) {
            let mut errors = EngineErrors::new();
            errors.push(error);
            if let Err(cleanup_errors) = engine.shutdown() {
                errors.errors.extend(cleanup_errors.errors);
            }
            return Err(into_structured_error(errors));
        }
        Ok(engine)
    }
}

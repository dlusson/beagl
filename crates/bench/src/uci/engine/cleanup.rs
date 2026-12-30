//! The bounded quit→kill→try_wait shutdown state machine with post-reap
//! drain, and the best-effort `Drop` backstop, for the direct-child
//! engine. Construction-side machinery (spawn guard, constructor
//! cleanup, injectable ops) lives in [`super::construct`] and
//! [`super::ops`]. The engine type and protocol methods live in
//! [`super`].
//!
//! Fail-closed rules implemented here:
//! - Every OS error is recorded; nothing is silently discarded.
//! - An observed exit status is the only proof of reaping. ESRCH without
//!   a confirmed exit is never success.
//! - A `try_wait` OS error makes the process state UNCERTAIN: no further
//!   signaling (kill) is permitted from any path afterwards.
//! - Wait deadlines are OBSERVATION deadlines: a status first observed
//!   after its deadline is late — the reap is retained for ownership but
//!   the timeout is still recorded, never converted to clean.
//! - The first explicit `shutdown()` is terminal: later calls return the
//!   same structured result with no signaling of any kind.
//! - `Drop` never signals after any explicit cleanup attempt.

use std::io;
use std::time::Duration;

use super::super::deadline::Deadline;
use super::super::error::{EngineError, EngineErrors, ErrorKind, ErrorStage};
use super::super::pipe::sleep_slice;
use super::ops::ESRCH;
use super::{ChildState, UciEngine};

/// Outcome of one bounded exit wait.
pub(crate) enum WaitOutcome {
    /// Exit status observed at or before the deadline (stored in the
    /// engine state): reaping is proven.
    Reaped,
    /// Exit status first observed AFTER the deadline. The reap is
    /// retained in the engine state for ownership, but the caller must
    /// still record the timeout — a late success is never clean.
    ReapedLate,
    /// Budget expired while the child was positively still running.
    StillRunning,
    /// `try_wait` failed with an OS error: the process state is
    /// UNCERTAIN and no further signaling is permitted.
    Uncertain(io::Error),
}

impl UciEngine {
    /// Bounded wait for an observed exit status. The deadline is an
    /// OBSERVATION deadline (parent correction 4, item 2; observation
    /// boundary per independent review 4, P0): expiry is sampled
    /// immediately after each `try_wait` returns and before the status is
    /// accepted, so an exit first observed after the deadline returns
    /// `ReapedLate` even when the call started before it — the reap is
    /// retained but the timeout stands. `Uncertain` also latches the
    /// engine's `uncertain` flag: no further signaling is permitted from
    /// any path afterwards.
    pub(crate) fn wait_exit(&mut self, deadline: Deadline) -> WaitOutcome {
        loop {
            match self.ops.try_wait(&mut self.child) {
                Ok(Some(status)) => {
                    // Observation boundary (review 4, P0): sample expiry
                    // immediately AFTER try_wait returns and before the
                    // status is accepted, so a status first observed after
                    // the deadline is late even when the call started
                    // before it.
                    let expired = deadline.expired();
                    self.state = ChildState::Reaped(status);
                    return if expired {
                        WaitOutcome::ReapedLate
                    } else {
                        WaitOutcome::Reaped
                    };
                }
                Ok(None) => {
                    if deadline.expired() {
                        return WaitOutcome::StillRunning;
                    }
                    sleep_slice();
                }
                Err(error) => {
                    self.uncertain = true;
                    return WaitOutcome::Uncertain(error);
                }
            }
        }
    }

    /// Bounded `quit` → kill → `try_wait` cleanup with post-reap drain.
    /// Aggregates every error deterministically; only a confirmed reap
    /// plus a confirmed pipe drain (and no errors) returns `Ok`.
    ///
    /// Terminal semantics (parent correction 4, item 1): the FIRST call
    /// performs the cleanup and stores its complete structured result;
    /// every later call returns that same result and performs no kill,
    /// wait, write, or other signaling of any kind. A failed first
    /// attempt is never retried; a successful one stays idempotently
    /// clean.
    ///
    /// Fail-closed rules (parent early review 2, correction 4):
    /// - A failed `quit` write is always recorded as its own primary
    ///   error; a simultaneous `try_wait` OS error is recorded as its own
    ///   secondary structured error — never flattened into text — and
    ///   latches `uncertain`, stopping all further signaling.
    /// - Quit-deadline expiry with the engine still running is a PRIMARY
    ///   `Timeout` error even when the later kill/reap/drain succeeds;
    ///   escalation is secondary diagnosis and never erases it.
    /// - A status first observed after its wait deadline is late: the
    ///   reap is retained but the quit/kill timeout is still recorded.
    /// - An observed non-success exit status is always recorded. No
    ///   causality claims are made about who caused the status (a natural
    ///   exit can race `Child::kill`, and ESRCH means the kill did not
    ///   happen), so nothing is suppressed.
    pub fn shutdown(&mut self) -> Result<(), EngineErrors> {
        if let Some(result) = &self.terminal_result {
            return result.clone();
        }
        // From this instant no implicit (Drop) signaling may occur.
        self.cleanup_attempted = true;
        let deadline = Deadline::after(self.timeouts.cleanup);
        let mut errors = EngineErrors::new();

        if self.state == ChildState::Running && !self.uncertain {
            // 1. Best-effort quit inside the quit budget. A failed write
            //    is its own primary error; the simultaneous try_wait
            //    result is handled as its own structured entry.
            let quit_deadline = deadline.min(Deadline::after(self.timeouts.quit));
            if let Err(error) = self.write_with_deadline("quit", quit_deadline, ErrorStage::Cleanup)
            {
                errors.push(error);
                // Correction 5 + review 4 P0: sample expiry immediately
                // AFTER the direct try_wait returns and BEFORE accepting
                // the status — the same observation-boundary rule as
                // `wait_exit` and `cleanup_child`. A status first observed
                // after the quit deadline is late even when the call
                // started before it: the reap is retained in the state for
                // ownership, but the primary quit Timeout is appended AFTER
                // the failed-write error (deterministic order; neither
                // error is erased or flattened). Because the state is now
                // reaped, steps 2-3 are skipped, so no duplicate late error
                // can be recorded later. An immediate try_wait OS error
                // keeps the existing structured error + uncertainty latch
                // (no further signaling).
                match self.ops.try_wait(&mut self.child) {
                    Ok(Some(status)) => {
                        let expired = quit_deadline.expired();
                        self.state = ChildState::Reaped(status);
                        if expired {
                            errors.push(EngineError::new(
                                ErrorStage::Cleanup,
                                ErrorKind::Timeout,
                                "engine exit was first observed after the quit budget; \
                                 the late reap is retained for ownership but the quit \
                                 timeout stands",
                            ));
                        }
                    }
                    Ok(None) => {}
                    Err(wait_error) => {
                        self.uncertain = true;
                        errors.push(EngineError::new(
                            ErrorStage::Cleanup,
                            ErrorKind::Io,
                            format!("try_wait after failed quit write: {wait_error}"),
                        ));
                    }
                }
            }
            // 2. Wait for exit within the quit budget, only while the
            //    child is certainly alive. Deadline expiry with the engine
            //    still running is a PRIMARY Timeout error that later
            //    escalation never erases; a status first observed after
            //    the deadline is late and keeps the timeout as well.
            if self.state == ChildState::Running && !self.uncertain {
                match self.wait_exit(quit_deadline) {
                    WaitOutcome::Reaped => {}
                    WaitOutcome::ReapedLate => errors.push(EngineError::new(
                        ErrorStage::Cleanup,
                        ErrorKind::Timeout,
                        "engine exit was first observed after the quit budget; \
                         the late reap is retained for ownership but the quit \
                         timeout stands",
                    )),
                    WaitOutcome::StillRunning => errors.push(EngineError::new(
                        ErrorStage::Cleanup,
                        ErrorKind::Timeout,
                        "engine did not exit within the quit budget after quit; \
                         kill escalation is secondary diagnosis and does not erase \
                         this timeout",
                    )),
                    WaitOutcome::Uncertain(error) => errors.push(EngineError::new(
                        ErrorStage::Cleanup,
                        ErrorKind::Io,
                        format!("try_wait failed during cleanup: {error}"),
                    )),
                }
            }
            // 3. Kill escalation — only while the child is certainly
            //    alive. Never reached after a confirmed reap or an
            //    uncertain wait.
            if self.state == ChildState::Running && !self.uncertain {
                let kill_error = self.ops.kill(&mut self.child).err();
                let kill_deadline = deadline.min(Deadline::after(self.timeouts.kill));
                let outcome = self.wait_exit(kill_deadline);
                let late = matches!(&outcome, WaitOutcome::ReapedLate);
                match outcome {
                    WaitOutcome::Reaped | WaitOutcome::ReapedLate => {
                        if let Some(error) = kill_error
                            && error.raw_os_error() != Some(ESRCH)
                        {
                            // Exit observed despite the kill error. ESRCH
                            // means the engine exited first — the observed
                            // status proves reaping, so the ESRCH itself is
                            // not an error. Any other OS error is recorded.
                            errors.push(EngineError::new(
                                ErrorStage::Cleanup,
                                ErrorKind::Io,
                                format!("kill failed but exit was confirmed: {error}"),
                            ));
                        }
                        if late {
                            errors.push(EngineError::new(
                                ErrorStage::Cleanup,
                                ErrorKind::CleanupIncomplete,
                                "engine exit was first observed after the kill budget; \
                                 the late reap is retained for ownership but the \
                                 kill-budget expiry stands",
                            ));
                        }
                    }
                    WaitOutcome::StillRunning => {
                        if let Some(error) = kill_error {
                            errors.push(EngineError::new(
                                ErrorStage::Cleanup,
                                ErrorKind::Io,
                                format!("kill failed: {error}"),
                            ));
                        }
                        errors.push(EngineError::new(
                            ErrorStage::Cleanup,
                            ErrorKind::CleanupIncomplete,
                            "engine did not exit within the kill budget",
                        ));
                    }
                    WaitOutcome::Uncertain(error) => {
                        if let Some(kill_error) = kill_error {
                            errors.push(EngineError::new(
                                ErrorStage::Cleanup,
                                ErrorKind::Io,
                                format!("kill failed: {kill_error}"),
                            ));
                        }
                        errors.push(EngineError::new(
                            ErrorStage::Cleanup,
                            ErrorKind::Io,
                            format!("try_wait failed during kill escalation: {error}"),
                        ));
                    }
                }
            }
        }

        if self.uncertain && self.state == ChildState::Running {
            errors.push(EngineError::new(
                ErrorStage::Cleanup,
                ErrorKind::CleanupIncomplete,
                "process state is uncertain after a wait error; no further signaling is \
                 permitted from any path",
            ));
        }

        let reaped = matches!(self.state, ChildState::Reaped(_));
        // 4. An observed non-success exit status is always recorded. No
        //    causality is claimed: a natural exit can race `Child::kill`
        //    and ESRCH means the kill did not happen, so no status is ever
        //    suppressed. (When our own escalation produced the status, the
        //    primary quit-timeout above already marks the run incomplete.)
        if let ChildState::Reaped(status) = self.state
            && !status.success()
        {
            errors.push(EngineError::new(
                ErrorStage::Cleanup,
                ErrorKind::CleanupIncomplete,
                format!("engine exited with non-success status {status}"),
            ));
        }
        // 5. Post-reap drain: EOF proves every write end is closed. A pipe
        //    still held (e.g. by a descendant) is CleanupIncomplete; our
        //    descriptors close either way and nobody is signaled.
        if reaped && !self.drain_confirmed {
            match self.reader.take() {
                Some(mut reader) => match reader.drain_to_eof(deadline, ErrorStage::Cleanup) {
                    Ok(()) => self.drain_confirmed = true,
                    Err(error) => errors.push(error),
                },
                None => errors.push(EngineError::new(
                    ErrorStage::Cleanup,
                    ErrorKind::CleanupIncomplete,
                    "stdout pipe drain was not confirmed before descriptors closed",
                )),
            }
        }
        // 6. Close our own stdin descriptor.
        self.writer.take();

        if !reaped && errors.is_empty() {
            errors.push(EngineError::new(
                ErrorStage::Cleanup,
                ErrorKind::CleanupIncomplete,
                "engine was never confirmed reaped",
            ));
        }
        if reaped && !self.drain_confirmed && errors.is_empty() {
            errors.push(EngineError::new(
                ErrorStage::Cleanup,
                ErrorKind::CleanupIncomplete,
                "stdout pipe drain was not confirmed",
            ));
        }
        if errors.is_empty() && reaped && self.drain_confirmed {
            self.cleaned = true;
        }
        let result = errors.into_result();
        // Terminal record (correction 4, item 1): store the complete
        // structured result of this first attempt before returning it.
        self.terminal_result = Some(result.clone());
        result
    }
}

impl Drop for UciEngine {
    fn drop(&mut self) {
        // Best-effort backstop ONLY for engines that were never explicitly
        // cleaned: no signaling after any explicit cleanup attempt, after
        // a confirmed reap, or after an uncertain wait. No success path
        // depends on this, and it cannot report errors.
        if self.cleaned || self.cleanup_attempted || self.uncertain {
            return;
        }
        if self.state == ChildState::Running {
            let _ = self.ops.kill(&mut self.child);
            let deadline = Deadline::after(Duration::from_millis(200));
            while !deadline.expired() {
                match self.ops.try_wait(&mut self.child) {
                    Ok(Some(_)) => break,
                    Ok(None) => sleep_slice(),
                    Err(_) => break,
                }
            }
        }
    }
}

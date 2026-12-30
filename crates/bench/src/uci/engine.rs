//! The bounded direct-child UCI engine (Linux).
//!
//! Contract (scope clarification 3, section 2):
//! - One `std::process::Child` per engine with an explicit
//!   Running/Reaped state. A `SpawnGuard` exists from the instant
//!   `Command::spawn` returns, before pipe extraction or any later
//!   fallible step; explicit error paths disarm it only after performing
//!   their own bounded cleanup.
//! - `Command::spawn` is **not cancellable**: a permanently stuck kernel
//!   spawn cannot be interrupted by this design. The deadline is checked
//!   immediately after return and a late spawn is cleaned up and reported.
//! - Cleanup is bounded `quit` → direct `Child::kill` → `try_wait`
//!   escalation. An unreaped direct child's PID cannot be reused, so the
//!   direct kill is safe; the state machine never signals after a
//!   confirmed reap.
//! - Only an observed exit status proves reaping. Timeout, `EACCES`,
//!   `EPERM`, `ESRCH` without confirmed exit, and every other OS error are
//!   explicit errors, never cleanup success.
//! - After a confirmed reap, stdout is drained to EOF inside the cleanup
//!   budget. A pipe still held afterwards (e.g. by a descendant) is an
//!   explicit `CleanupIncomplete`; our own descriptors are closed and
//!   **no process is signaled** — pipe status is only an I/O observation.
//! - The first explicit `shutdown()` is terminal: a later call returns
//!   the same structured result and performs no signaling of any kind.
//! - `Drop` is a best-effort backstop only; no success path depends on it.
//! - Release `panic=abort` is **not** containable by this design
//!   (no `catch_unwind`, `Drop`, or user-space reap claims); production
//!   paths return `Result` and avoid panics.

use std::process::{Child, ExitStatus};

use super::config::TimeoutConfig;
use super::deadline::Deadline;
use super::error::{EngineError, EngineErrors, ErrorKind, ErrorStage};
use super::pipe::{LineReader, PipeWriter};
use super::{SearchOutput, parse_nps};

pub(crate) mod cleanup;
pub(crate) mod construct;
pub(crate) mod ops;

pub(crate) use self::ops::CleanupOps;
#[cfg(test)]
pub(crate) use self::ops::RealOps;

/// Lifecycle state of the one owned direct child.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ChildState {
    Running,
    Reaped(ExitStatus),
}

pub struct UciEngine {
    pub(crate) child: Child,
    pub(crate) state: ChildState,
    pub(crate) writer: Option<PipeWriter>,
    pub(crate) reader: Option<LineReader>,
    pub name: String,
    pub(crate) timeouts: TimeoutConfig,
    pub(crate) ops: Box<dyn CleanupOps>,
    pub(crate) cleaned: bool,
    pub(crate) drain_confirmed: bool,
    /// Set when an explicit cleanup (shutdown) was attempted. `Drop`
    /// never signals after this, so a failed explicit cleanup is never
    /// retried implicitly from a destructor.
    pub(crate) cleanup_attempted: bool,
    /// Set when a `try_wait` OS error made the process state uncertain.
    /// No further signaling (kill) is permitted from any path afterwards.
    pub(crate) uncertain: bool,
    /// The first explicit `shutdown()` result, stored whole (parent
    /// correction 4, item 1). Every later `shutdown()` call returns this
    /// same structured result and performs no signaling of any kind — a
    /// failed cleanup is never retried, and a successful one stays
    /// idempotently clean.
    pub(crate) terminal_result: Option<Result<(), EngineErrors>>,
    /// Write-attempt instrumentation (parent correction 5, item 4): every
    /// call to `write_with_deadline` increments this counter, so tests can
    /// prove that a repeated shutdown performs no further write attempt.
    /// TEST-ONLY: compiled only under cfg(test) — production/release struct
    /// layout, behavior, and Debug output are identical to impl-5.
    #[cfg(test)]
    pub(crate) write_attempts: u64,
}

impl std::fmt::Debug for UciEngine {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut debug = formatter.debug_struct("UciEngine");
        debug
            .field("child_id", &self.child.id())
            .field("state", &self.state)
            .field("name", &self.name)
            .field("cleaned", &self.cleaned)
            .field("drain_confirmed", &self.drain_confirmed)
            .field("cleanup_attempted", &self.cleanup_attempted)
            .field("uncertain", &self.uncertain)
            .field("terminal_recorded", &self.terminal_result.is_some());
        // Test-only instrumentation (correction 5, item 4): compiled only
        // under cfg(test), so production/release Debug output is identical
        // to impl-5 (same fields, same order, nothing added).
        #[cfg(test)]
        debug.field("write_attempts", &self.write_attempts);
        debug.finish()
    }
}

impl UciEngine {
    pub fn child_id(&self) -> u32 {
        self.child.id()
    }

    fn handshake(&mut self, deadline: Deadline) -> Result<(), EngineError> {
        let write_deadline = deadline.min(Deadline::after(self.timeouts.write));
        self.write_with_deadline("uci", write_deadline, ErrorStage::Handshake)?;
        loop {
            let line = self
                .reader_mut(ErrorStage::Handshake)?
                .read_line(deadline, ErrorStage::Handshake)?;
            if let Some(name) = line.strip_prefix("id name ") {
                self.name = name.to_owned();
            }
            if line == "uciok" {
                return Ok(());
            }
        }
    }

    /// Per-puzzle isolation: `ucinewgame`, Hash/Threads options, and an
    /// exact `isready`/`readyok` round trip under one absolute deadline.
    pub fn new_game(&mut self, hash: u32, threads: u32) -> Result<(), EngineError> {
        let deadline = Deadline::after(self.timeouts.ready);
        let write_deadline = deadline.min(Deadline::after(self.timeouts.write));
        self.write_with_deadline("ucinewgame", write_deadline, ErrorStage::Ready)?;
        self.write_with_deadline(
            &format!("setoption name Hash value {hash}"),
            write_deadline,
            ErrorStage::Ready,
        )?;
        self.write_with_deadline(
            &format!("setoption name Threads value {threads}"),
            write_deadline,
            ErrorStage::Ready,
        )?;
        self.write_with_deadline("isready", write_deadline, ErrorStage::Ready)?;
        self.read_until_exact("readyok", deadline, ErrorStage::Ready)
    }

    /// Sends one command line inside the per-write budget.
    pub fn command(&mut self, line: &str, stage: ErrorStage) -> Result<(), EngineError> {
        let deadline = Deadline::after(self.timeouts.write);
        self.write_with_deadline(line, deadline, stage)
    }

    /// Sends `go nodes N` and waits for `bestmove` under one absolute
    /// deadline. NPS lines are accumulated as they arrive; if the search
    /// later fails, the last parsed NPS travels on the error
    /// (`partial_nps`) so the puzzle layer retains every already-observed
    /// metric — one value per turn, exactly as a completed turn records.
    /// A bare `bestmove` line (null move) returns `Ok` with
    /// `best_move: None`; the puzzle layer turns that into a structured
    /// error.
    pub fn go_nodes(&mut self, nodes: u64) -> Result<SearchOutput, EngineError> {
        let deadline = Deadline::after(self.timeouts.search);
        let write_deadline = deadline.min(Deadline::after(self.timeouts.write));
        self.write_with_deadline(
            &format!("go nodes {nodes}"),
            write_deadline,
            ErrorStage::Search,
        )?;
        let mut output = SearchOutput::default();
        loop {
            let line = match self
                .reader_mut(ErrorStage::Search)?
                .read_line(deadline, ErrorStage::Search)
            {
                Ok(line) => line,
                Err(error) => {
                    return Err(match output.nps {
                        Some(nps) => error.with_partial_nps(nps),
                        None => error,
                    });
                }
            };
            if line.starts_with("info ") {
                output.nps = parse_nps(&line).or(output.nps);
            }
            if line == "bestmove" {
                output.best_move = None;
                return Ok(output);
            }
            if let Some(rest) = line.strip_prefix("bestmove ") {
                output.best_move = rest.split_whitespace().next().map(str::to_owned);
                return Ok(output);
            }
        }
    }

    fn read_until_exact(
        &mut self,
        expected: &str,
        deadline: Deadline,
        stage: ErrorStage,
    ) -> Result<(), EngineError> {
        loop {
            let line = self.reader_mut(stage)?.read_line(deadline, stage)?;
            if line == expected {
                return Ok(());
            }
        }
    }

    fn write_with_deadline(
        &mut self,
        line: &str,
        deadline: Deadline,
        stage: ErrorStage,
    ) -> Result<(), EngineError> {
        // Correction 5, item 4: count every write attempt (including one
        // that finds the writer closed) so tests can prove a terminal
        // repeated shutdown performs no further write. TEST-ONLY: the
        // production/release write path is byte-identical to impl-5.
        // Form: cfg on a LET statement whose entire body — including the
        // field reference — disappears in non-test builds (attempt-2 put
        // the attribute on the assignment expression statement and failed
        // with E0658, issue #15701; parent-preserved red log). The block
        // evaluates to the counter (non-unit) because the parent-prescribed
        // unit form `let _ = { self.write_attempts += 1; };` compiles but
        // trips clippy::let_unit_value under -D warnings (preserved log:
        // clippy-attempt-3a-unit-form.log, exit 101) — a concrete linter
        // issue, fixed with the minimal non-unit tail.
        #[cfg(test)]
        let _ = {
            self.write_attempts += 1;
            self.write_attempts
        };
        match self.writer.as_mut() {
            Some(writer) => writer.write_line(line, deadline, stage),
            None => Err(EngineError::new(
                stage,
                ErrorKind::Io,
                "engine stdin is closed",
            )),
        }
    }

    fn reader_mut(&mut self, stage: ErrorStage) -> Result<&mut LineReader, EngineError> {
        self.reader
            .as_mut()
            .ok_or_else(|| EngineError::new(stage, ErrorKind::Io, "engine stdout is closed"))
    }
}

// The constructor and its tests exercise Linux-only poll-based I/O and
// `/bin/sh` mocks; non-Linux targets get the structured `Unsupported`
// refusal from `UciEngine::new` instead (tested under `uci.rs`).
#[cfg(all(test, target_os = "linux"))]
mod tests;

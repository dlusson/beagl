//! Observation-boundary interleaving tests (independent review 4, P0):
//! deadline expiry DURING `try_wait`, not before it. `DelayingOps` sleeps
//! inside `try_wait` across the deadline and then delegates to the REAL
//! child reap, so the observed status genuinely arrives after the deadline
//! while the call started before it. Helpers are shared with the parent
//! `tests` module.

use std::io;
use std::path::Path;
use std::process::{Child, ExitStatus};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use super::super::super::deadline::Deadline;
use super::super::super::error::{EngineErrors, ErrorKind, ErrorStage};
use super::super::construct::cleanup_child;
use super::super::{ChildState, CleanupOps, UciEngine};
use super::{Counters, fast_timeouts, mock_engine, sh_spawn, temp_script, wait_gone};

/// Shared delay state: the ops sit behind a trait object inside the
/// engine, so the test reads delay progress through an Arc.
#[derive(Default)]
struct DelayState {
    delayed: AtomicUsize,
}

enum KillMode {
    Real,
    NoopOk,
}

/// Ops that delay INSIDE `try_wait` across the deadline before delegating
/// to the real child reap — the review-4 P0 interleaving (expiry during
/// the call, not before it). Kills/waits are counted via the shared
/// `Counters`; the `waits` count also numbers the calls for delay
/// targeting. `kill` behavior is injectable.
struct DelayingOps {
    counters: Arc<Counters>,
    state: Arc<DelayState>,
    delay_call: usize,
    delay: Duration,
    kill_mode: KillMode,
}

impl CleanupOps for DelayingOps {
    fn kill(&self, child: &mut Child) -> io::Result<()> {
        self.counters.kills.fetch_add(1, Ordering::SeqCst);
        match self.kill_mode {
            KillMode::Real => child.kill(),
            KillMode::NoopOk => Ok(()),
        }
    }

    fn try_wait(&self, child: &mut Child) -> io::Result<Option<ExitStatus>> {
        let call = self.counters.waits.fetch_add(1, Ordering::SeqCst) + 1;
        if call == self.delay_call {
            self.state.delayed.fetch_add(1, Ordering::SeqCst);
            std::thread::sleep(self.delay);
        }
        child.try_wait()
    }
}

/// Structured comparison: stage/kind/message of every entry, in order.
fn signature(errors: &EngineErrors) -> Vec<(ErrorStage, ErrorKind, String)> {
    errors
        .errors
        .iter()
        .map(|error| (error.stage, error.kind, error.message.clone()))
        .collect()
}

#[test]
fn normal_shutdown_observing_exit_late_inside_try_wait_records_quit_timeout() {
    // Review 4 P0, requirement 1: try_wait STARTS before quit_deadline but
    // returns the real exit 0 AFTER it (the delay is inside the call). The
    // fix samples expiry immediately after try_wait returns; the old code
    // sampled before the call and misclassified this on-time — potentially
    // FALSELY CLEAN (preserved red log: focused-normal-shutdown-RED.log).
    // End-to-end proof through the actual shutdown() path with a real reap.
    let script = mock_engine("exit 0");
    let counters = Arc::new(Counters::default());
    let state = Arc::new(DelayState::default());
    let ops = DelayingOps {
        counters: Arc::clone(&counters),
        state: Arc::clone(&state),
        delay_call: 1,
        delay: Duration::from_millis(250),
        kill_mode: KillMode::Real,
    };
    let spawn = |path: &Path| sh_spawn(path);
    let mut engine = UciEngine::new_with(&script, &fast_timeouts(), Box::new(ops), &spawn)
        .expect("handshake succeeds");
    let pid = engine.child_id();

    let first = engine
        .shutdown()
        .expect_err("a status observed after the deadline must record the quit timeout");
    assert_eq!(
        state.delayed.load(Ordering::SeqCst),
        1,
        "the delay ran inside try_wait"
    );
    assert_eq!(first.errors.len(), 1, "{first}");
    assert_eq!(first.errors[0].stage, ErrorStage::Cleanup, "{first}");
    assert_eq!(first.errors[0].kind, ErrorKind::Timeout, "{first}");
    assert_eq!(
        first.errors[0].message,
        "engine exit was first observed after the quit budget; the late reap is \
         retained for ownership but the quit timeout stands",
        "{first}"
    );
    assert!(!engine.cleaned, "late observation must never be clean");
    assert!(
        matches!(engine.state, ChildState::Reaped(status) if status.success()),
        "the real reap is retained"
    );
    assert_eq!(
        counters.kills.load(Ordering::SeqCst),
        0,
        "no kill after the confirmed reap"
    );

    // Requirement 3: repeat shutdown — identical complete structured
    // result with unchanged kill/try_wait/write_attempt counters.
    let waits_after_first = counters.waits.load(Ordering::SeqCst);
    let writes_after_first = engine.write_attempts;
    let second = engine
        .shutdown()
        .expect_err("terminal result must be the identical complete failure");
    assert_eq!(signature(&second), signature(&first));
    assert_eq!(counters.kills.load(Ordering::SeqCst), 0);
    assert_eq!(
        counters.waits.load(Ordering::SeqCst),
        waits_after_first,
        "no new try_wait from the terminal repeated call"
    );
    assert_eq!(
        engine.write_attempts, writes_after_first,
        "no new write attempt from the terminal repeated call"
    );

    wait_gone(pid, Duration::from_secs(2), "real reap retained");
    let _ = std::fs::remove_file(&script);
}

#[test]
fn failed_quit_direct_wait_crossing_deadline_inside_try_wait_records_write_error_then_late_timeout()
{
    // Review 4 P0, requirement 2: the quit write fails (EPIPE — the child
    // already exited), then the direct try_wait is delayed INSIDE the call
    // across quit_deadline before delegating to the real reap. Required
    // order: the exact write error first, then the exact late-observation
    // timeout. The old code sampled expiry before the call and omitted the
    // late error (preserved red log: focused-failed-quit-direct-RED.log).
    let script = temp_script("#!/bin/sh\nread line\nprintf 'id name T\\nuciok\\n'\nexit 0\n");
    let counters = Arc::new(Counters::default());
    let state = Arc::new(DelayState::default());
    let ops = DelayingOps {
        counters: Arc::clone(&counters),
        state: Arc::clone(&state),
        delay_call: 1,
        delay: Duration::from_millis(250),
        kill_mode: KillMode::Real,
    };
    let spawn = |path: &Path| sh_spawn(path);
    let mut engine = UciEngine::new_with(&script, &fast_timeouts(), Box::new(ops), &spawn)
        .expect("handshake succeeds");
    let pid = engine.child_id();
    std::thread::sleep(Duration::from_millis(200)); // let the engine exit

    let first = engine
        .shutdown()
        .expect_err("failed quit write must be recorded");
    assert_eq!(
        state.delayed.load(Ordering::SeqCst),
        1,
        "the delay ran inside the direct try_wait"
    );
    assert_eq!(first.errors.len(), 2, "{first}");
    // Deterministic order: the write error first, then the late timeout.
    assert_eq!(first.errors[0].stage, ErrorStage::Cleanup, "{first}");
    assert_eq!(first.errors[0].kind, ErrorKind::Eof, "{first}");
    assert!(first.errors[0].message.contains("closed stdin"), "{first}");
    assert_eq!(first.errors[1].stage, ErrorStage::Cleanup, "{first}");
    assert_eq!(first.errors[1].kind, ErrorKind::Timeout, "{first}");
    assert_eq!(
        first.errors[1].message,
        "engine exit was first observed after the quit budget; the late reap is \
         retained for ownership but the quit timeout stands",
        "{first}"
    );
    assert!(!engine.cleaned, "cleaned must stay false");
    assert!(
        matches!(engine.state, ChildState::Reaped(status) if status.success()),
        "the real reap is retained"
    );
    assert_eq!(
        counters.kills.load(Ordering::SeqCst),
        0,
        "no kill after the confirmed reap"
    );

    // Requirement 3: repeat shutdown — identical complete structured
    // result with unchanged kill/try_wait/write_attempt counters.
    let waits_after_first = counters.waits.load(Ordering::SeqCst);
    let writes_after_first = engine.write_attempts;
    let second = engine
        .shutdown()
        .expect_err("terminal result must be the identical complete failure");
    assert_eq!(signature(&second), signature(&first));
    assert_eq!(counters.kills.load(Ordering::SeqCst), 0);
    assert_eq!(
        counters.waits.load(Ordering::SeqCst),
        waits_after_first,
        "no new try_wait from the terminal repeated call"
    );
    assert_eq!(
        engine.write_attempts, writes_after_first,
        "no new write attempt from the terminal repeated call"
    );

    wait_gone(pid, Duration::from_secs(2), "real reap retained");
    let _ = std::fs::remove_file(&script);
}

#[test]
fn constructor_cleanup_observing_exit_late_inside_try_wait_records_late_marker() {
    // Review 4 P0, requirement 4: the constructor wait loop must sample
    // wait_deadline AFTER try_wait returns. Reader/drain paths are NOT
    // changed — this test only exercises the wait-loop observation boundary
    // through cleanup_child with injected ops. kill is an injected no-op Ok
    // so the child exits 0 naturally during the delayed try_wait (a real
    // kill would produce a SIGKILL status and muddy the late assertion).
    // The old code sampled expiry before the call and recorded no late
    // marker (preserved red log: focused-constructor-RED.log).
    let script = temp_script("#!/bin/sh\nexit 0\n");
    let mut child = sh_spawn(&script).expect("spawn");
    let pid = child.id();
    let counters = Arc::new(Counters::default());
    let state = Arc::new(DelayState::default());
    let ops = DelayingOps {
        counters: Arc::clone(&counters),
        state: Arc::clone(&state),
        delay_call: 1,
        delay: Duration::from_millis(250),
        kill_mode: KillMode::NoopOk,
    };
    let mut errors = EngineErrors::new();
    cleanup_child(
        &mut child,
        &ops,
        Deadline::after(Duration::from_millis(100)),
        Deadline::after(Duration::from_secs(2)),
        &mut errors,
        None,
    );
    assert_eq!(
        state.delayed.load(Ordering::SeqCst),
        1,
        "the delay ran inside try_wait"
    );
    assert_eq!(errors.errors.len(), 1, "{errors}");
    assert_eq!(errors.errors[0].stage, ErrorStage::Cleanup, "{errors}");
    assert_eq!(
        errors.errors[0].kind,
        ErrorKind::CleanupIncomplete,
        "{errors}"
    );
    assert!(
        errors.errors[0]
            .message
            .contains("first observed after the constructor cleanup budget"),
        "{errors}"
    );
    assert_eq!(
        counters.kills.load(Ordering::SeqCst),
        1,
        "one injected no-op kill"
    );
    // The real reap happened via the delegated try_wait inside cleanup_child.
    wait_gone(
        pid,
        Duration::from_secs(2),
        "real reap via delegated try_wait",
    );
    let _ = std::fs::remove_file(&script);
}

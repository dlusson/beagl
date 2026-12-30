//! Terminal-shutdown and observation-deadline regressions (parent
//! correction 4, items 1 and 2). Helpers are shared with the parent
//! `tests` module.
//!
//! Item 1: the first explicit `shutdown()` is terminal — every later
//! call returns the same structured result and performs no kill, wait,
//! or other signaling of any kind.
//! Item 2: wait deadlines are OBSERVATION deadlines — a status first
//! observed after its deadline is late; the reap is retained for
//! ownership but the timeout is still recorded, never converted clean.

use std::collections::VecDeque;
use std::io;
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::{Child, ExitStatus};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::super::super::deadline::Deadline;
use super::super::super::error::{EngineErrors, ErrorKind, ErrorStage};
use super::super::cleanup::WaitOutcome;
use super::super::{ChildState, CleanupOps, UciEngine};
use super::{
    Counters, CountingOps, EPERM, ESRCH, expired_deadline, fast_timeouts, mock_engine, pid_alive,
    real_ops, reap_via_std, sh_spawn, temp_script, wait_gone,
};

/// Structured comparison of two error collections: stage, kind, and
/// message of every entry, in order.
fn signature(errors: &EngineErrors) -> Vec<(ErrorStage, ErrorKind, String)> {
    errors
        .errors
        .iter()
        .map(|error| (error.stage, error.kind, error.message.clone()))
        .collect()
}

/// Ops whose `try_wait` returns scripted results before delegating to
/// the real child; `kill` always delegates (counted).
struct ScriptedOps {
    counters: Arc<Counters>,
    scripted_waits: Mutex<VecDeque<io::Result<Option<ExitStatus>>>>,
}

impl CleanupOps for ScriptedOps {
    fn kill(&self, child: &mut Child) -> io::Result<()> {
        self.counters.kills.fetch_add(1, Ordering::SeqCst);
        child.kill()
    }

    fn try_wait(&self, child: &mut Child) -> io::Result<Option<ExitStatus>> {
        self.counters.waits.fetch_add(1, Ordering::SeqCst);
        if let Some(result) = self.scripted_waits.lock().unwrap().pop_front() {
            return result;
        }
        child.try_wait()
    }
}

#[test]
fn repeated_shutdown_after_quit_timeout_returns_the_same_failure_without_signaling() {
    // Item 1 (a): quit deadline expires; the engine exits 0 naturally at
    // 150ms; the injected kill reports ESRCH. The first shutdown records
    // exactly one primary Timeout. The second call must return the SAME
    // structured failure with cleaned=false and perform no new kill or
    // try_wait call at all.
    let script = mock_engine("sleep 0.15; exit 0");
    let mut timeouts = fast_timeouts();
    timeouts.quit = Duration::from_millis(50);
    timeouts.cleanup = Duration::from_secs(3);
    let counters = Arc::new(Counters::default());
    let ops = CountingOps::new(Arc::clone(&counters), Some(ESRCH), None);
    let spawn = |path: &Path| sh_spawn(path);
    let mut engine =
        UciEngine::new_with(&script, &timeouts, Box::new(ops), &spawn).expect("handshake succeeds");
    let pid = engine.child_id();

    let first = engine
        .shutdown()
        .expect_err("quit timeout must be recorded");
    assert_eq!(first.errors.len(), 1, "{first}");
    assert_eq!(first.errors[0].kind, ErrorKind::Timeout, "{first}");
    assert!(first.errors[0].message.contains("quit budget"), "{first}");
    assert!(!engine.cleaned, "cleaned must stay false");
    let kills_after_first = counters.kills.load(Ordering::SeqCst);
    let waits_after_first = counters.waits.load(Ordering::SeqCst);
    assert_eq!(kills_after_first, 1, "exactly one kill attempt");

    let second = engine
        .shutdown()
        .expect_err("terminal result must be the same failure");
    assert_eq!(
        signature(&second),
        signature(&first),
        "second call must return the identical structured failure"
    );
    assert!(!engine.cleaned, "cleaned must stay false");
    assert_eq!(
        counters.kills.load(Ordering::SeqCst),
        kills_after_first,
        "no new kill from the terminal repeated call"
    );
    assert_eq!(
        counters.waits.load(Ordering::SeqCst),
        waits_after_first,
        "no new try_wait from the terminal repeated call"
    );
    wait_gone(pid, Duration::from_secs(2), "natural exit reap");
    let _ = std::fs::remove_file(&script);
}

#[test]
fn repeated_shutdown_after_failed_quit_write_returns_the_same_failure() {
    // Item 1 (b): the engine exits 0 immediately after the handshake, so
    // the quit write fails with EPIPE while the exit is confirmed. The
    // first shutdown records exactly one Eof error; the second call
    // returns the same structured error and performs no new calls.
    let script = temp_script("#!/bin/sh\nread line\nprintf 'id name T\\nuciok\\n'\nexit 0\n");
    let counters = Arc::new(Counters::default());
    let ops = CountingOps::new(Arc::clone(&counters), None, None);
    let spawn = |path: &Path| sh_spawn(path);
    let mut engine = UciEngine::new_with(&script, &fast_timeouts(), Box::new(ops), &spawn)
        .expect("handshake succeeds");
    let pid = engine.child_id();
    std::thread::sleep(Duration::from_millis(200)); // let the engine exit

    let first = engine
        .shutdown()
        .expect_err("failed quit write must be recorded");
    assert_eq!(first.errors.len(), 1, "{first}");
    assert_eq!(first.errors[0].kind, ErrorKind::Eof, "{first}");
    assert!(first.errors[0].message.contains("closed stdin"), "{first}");
    let kills_after_first = counters.kills.load(Ordering::SeqCst);
    let waits_after_first = counters.waits.load(Ordering::SeqCst);
    assert_eq!(kills_after_first, 0, "confirmed exit: no kill");

    let second = engine
        .shutdown()
        .expect_err("terminal result must be the same failure");
    assert_eq!(signature(&second), signature(&first));
    assert_eq!(counters.kills.load(Ordering::SeqCst), kills_after_first);
    assert_eq!(counters.waits.load(Ordering::SeqCst), waits_after_first);
    wait_gone(pid, Duration::from_secs(2), "quit-write failure reap");
    let _ = std::fs::remove_file(&script);
}

#[test]
fn repeated_shutdown_after_still_running_failure_keeps_exact_call_counts() {
    // Item 1 (c): the kill is refused with EPERM and the engine stays
    // running, so the first attempt ends incomplete with three structured
    // errors. The second call must return the identical failure and keep
    // the exact kill/try_wait counts — no retry signaling of any kind.
    let script = mock_engine(": # ignore quit");
    let mut timeouts = fast_timeouts();
    timeouts.quit = Duration::from_millis(50);
    timeouts.kill = Duration::from_millis(200);
    timeouts.cleanup = Duration::from_secs(3);
    let counters = Arc::new(Counters::default());
    let ops = CountingOps::new(Arc::clone(&counters), Some(EPERM), None);
    let spawn = |path: &Path| sh_spawn(path);
    let mut engine =
        UciEngine::new_with(&script, &timeouts, Box::new(ops), &spawn).expect("handshake succeeds");
    let pid = engine.child_id();

    let first = engine
        .shutdown()
        .expect_err("EPERM kill must be incomplete");
    assert_eq!(first.errors.len(), 3, "{first}");
    assert_eq!(first.errors[0].kind, ErrorKind::Timeout, "{first}");
    assert_eq!(first.errors[1].kind, ErrorKind::Io, "{first}");
    assert_eq!(
        first.errors[2].kind,
        ErrorKind::CleanupIncomplete,
        "{first}"
    );
    let kills_after_first = counters.kills.load(Ordering::SeqCst);
    let waits_after_first = counters.waits.load(Ordering::SeqCst);
    assert_eq!(kills_after_first, 1, "exactly one kill attempt");
    assert!(pid_alive(pid), "refused kill must not have killed");

    let second = engine
        .shutdown()
        .expect_err("terminal result must be the same failure");
    assert_eq!(signature(&second), signature(&first));
    assert_eq!(
        counters.kills.load(Ordering::SeqCst),
        kills_after_first,
        "no retry kill from the terminal repeated call"
    );
    assert_eq!(
        counters.waits.load(Ordering::SeqCst),
        waits_after_first,
        "no retry wait from the terminal repeated call"
    );

    // Test-infrastructure cleanup through the engine's own child handle.
    engine.child.kill().expect("real cleanup kill");
    engine.child.wait().expect("real cleanup wait");
    wait_gone(pid, Duration::from_secs(2), "real cleanup");
    let _ = std::fs::remove_file(&script);
}

#[test]
fn wait_exit_observing_exit_after_the_deadline_is_late_but_retains_the_reap() {
    // COMPONENT evidence (independent review 4, P1): the child exited 0
    // and was reaped through std (status cached). Observing that status
    // on a poll AFTER an already-expired deadline must return ReapedLate
    // and retain the reap in the engine state. This test deliberately
    // does NOT call shutdown() afterwards: end-to-end late mapping
    // through the actual shutdown() path (ReapedLate -> recorded Timeout,
    // cleaned=false, real retained reap, terminal repeat semantics) is
    // proven by observation_boundary::
    // normal_shutdown_observing_exit_late_inside_try_wait_records_quit_timeout.
    let script = temp_script("#!/bin/sh\nread line\nprintf 'id name T\\nuciok\\n'\nexit 0\n");
    let spawn = |path: &Path| sh_spawn(path);
    let mut engine = UciEngine::new_with(&script, &fast_timeouts(), real_ops(), &spawn)
        .expect("handshake succeeds");
    let pid = engine.child_id();
    let status = reap_via_std(&mut engine.child);
    assert!(status.success(), "exit 0 expected");

    let outcome = engine.wait_exit(expired_deadline());
    assert!(
        matches!(outcome, WaitOutcome::ReapedLate),
        "status observed after the deadline must be late"
    );
    assert!(
        matches!(engine.state, ChildState::Reaped(status) if status.success()),
        "the late reap is retained for ownership"
    );

    // No shutdown() call here (review 4 P1): with the state already
    // Reaped this component test would only re-verify status+drain, and
    // asserting cleaned=true here would contradict the late policy. The
    // engine is dropped with state=Reaped, so Drop performs no signaling;
    // the child was already reaped through std above.
    wait_gone(pid, Duration::from_secs(2), "late-observation reap");
    let _ = std::fs::remove_file(&script);
}

#[test]
fn wait_exit_observing_exit_within_the_deadline_is_on_time() {
    // Item 2 control: the same cached exit 0 observed within a fresh
    // deadline is Reaped (not late).
    let script = temp_script("#!/bin/sh\nread line\nprintf 'id name T\\nuciok\\n'\nexit 0\n");
    let spawn = |path: &Path| sh_spawn(path);
    let mut engine = UciEngine::new_with(&script, &fast_timeouts(), real_ops(), &spawn)
        .expect("handshake succeeds");
    let pid = engine.child_id();
    reap_via_std(&mut engine.child);

    let outcome = engine.wait_exit(Deadline::after(Duration::from_secs(60)));
    assert!(
        matches!(outcome, WaitOutcome::Reaped),
        "status observed within the deadline is on time"
    );
    engine.shutdown().expect("clean");
    // Item 1: a successful first cleanup stays idempotently clean — the
    // terminal Ok is returned again with no further signaling.
    engine
        .shutdown()
        .expect("idempotent clean after the terminal Ok");
    assert!(engine.cleaned);
    wait_gone(pid, Duration::from_secs(2), "on-time reap");
    let _ = std::fs::remove_file(&script);
}

#[test]
fn shutdown_records_a_quit_budget_timeout_when_exit_is_observed_after_the_deadline() {
    // Item 2 (shutdown level): with a 1ms quit budget and scripted
    // try_wait results [StillRunning, exit 0], the exit-0 status is
    // observed on the poll after the quit deadline. The primary quit
    // Timeout must be recorded (late-observation wording) and the
    // terminal second call must return the identical failure with no
    // new signaling. If the first poll already sees the expired deadline
    // (scheduler delay), the StillRunning wording is recorded instead —
    // both are primary quit-budget Timeouts, so the assertion is exact
    // about the policy and robust about the interleaving.
    let script = mock_engine(": # ignore quit");
    let mut timeouts = fast_timeouts();
    timeouts.quit = Duration::from_millis(1);
    timeouts.kill = Duration::from_millis(200);
    let counters = Arc::new(Counters::default());
    let mut scripted = VecDeque::new();
    scripted.push_back(Ok(None));
    scripted.push_back(Ok(Some(ExitStatus::from_raw(0))));
    let ops = ScriptedOps {
        counters: Arc::clone(&counters),
        scripted_waits: Mutex::new(scripted),
    };
    let spawn = |path: &Path| sh_spawn(path);
    let mut engine =
        UciEngine::new_with(&script, &timeouts, Box::new(ops), &spawn).expect("handshake succeeds");
    let pid = engine.child_id();

    let first = engine.shutdown().expect_err("quit budget must expire");
    assert!(
        first.errors.iter().any(|error| {
            error.stage == ErrorStage::Cleanup
                && error.kind == ErrorKind::Timeout
                && error.message.contains("quit budget")
        }),
        "a primary quit-budget Timeout must be recorded: {first}"
    );
    assert!(!engine.cleaned, "cleaned must stay false");
    let kills_after_first = counters.kills.load(Ordering::SeqCst);
    let waits_after_first = counters.waits.load(Ordering::SeqCst);

    let second = engine
        .shutdown()
        .expect_err("terminal result must be the same failure");
    assert_eq!(signature(&second), signature(&first));
    assert_eq!(counters.kills.load(Ordering::SeqCst), kills_after_first);
    assert_eq!(counters.waits.load(Ordering::SeqCst), waits_after_first);

    // Test-infrastructure cleanup: in the late-observation interleaving
    // the scripted status did not touch the real (still running) child.
    let _ = engine.child.kill();
    let _ = engine.child.wait();
    wait_gone(pid, Duration::from_secs(2), "shutdown-level cleanup");
    let _ = std::fs::remove_file(&script);
}

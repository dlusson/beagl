//! Additional unit tests for the cleanup state machine: Drop disarm after
//! explicit attempts, uncertainty latching, constructor error aggregation,
//! quit-write error recording, config validation, and stage preservation.
//! Helpers are shared with the parent `tests` module.

use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use super::super::super::deadline::Deadline;
use super::super::super::error::{ErrorKind, ErrorStage};
use super::super::construct::cleanup_child;
use super::super::{ChildState, UciEngine};
use super::{
    Counters, CountingOps, EACCES, EPERM, ESRCH, FakeOps, fast_timeouts, mock_engine, pid_alive,
    real_ops, sh_spawn, temp_script, wait_gone,
};

/// Reaps our own direct child after an out-of-band kill. Test
/// infrastructure only: a killed child stays a zombie (with a `/proc`
/// entry) until the PARENT reaps it, and the engine's `Child` handle is
/// gone in the drop test.
#[cfg(target_os = "linux")]
fn reap_own_child(pid: u32) {
    // Correction 4, item 8b: the pid-to-pid_t conversion is asserted
    // before the unsafe call.
    debug_assert!(pid > 0 && pid <= i32::MAX as u32, "pid must fit pid_t");
    let mut status: libc::c_int = 0;
    // SAFETY: `waitpid` on our own direct child's pid with a valid
    // status pointer; no other memory is touched. The debug assertion
    // above pins the pid-to-pid_t conversion.
    let result = unsafe { libc::waitpid(pid as libc::pid_t, &mut status, 0) };
    assert_eq!(result, pid as libc::pid_t, "waitpid must reap our child");
}

#[test]
fn drop_never_signals_after_an_explicit_cleanup_attempt() {
    // Explicit shutdown fails (kill refused with EPERM). Dropping the
    // engine afterwards must NOT retry the kill from the destructor.
    let script = mock_engine(": # ignore quit");
    let counters = std::sync::Arc::new(Counters::default());
    let ops = CountingOps::new(std::sync::Arc::clone(&counters), Some(EPERM), None);
    let spawn = |path: &Path| sh_spawn(path);
    let mut engine = UciEngine::new_with(&script, &fast_timeouts(), Box::new(ops), &spawn)
        .expect("handshake succeeds");
    let pid = engine.child_id();
    let errors = engine
        .shutdown()
        .expect_err("EPERM kill must be incomplete");
    assert!(errors.to_string().contains("kill failed"), "{errors}");
    assert_eq!(
        counters.kills.load(Ordering::SeqCst),
        1,
        "exactly one explicit kill attempt"
    );
    assert!(pid_alive(pid), "refused kill must not have killed");

    drop(engine);
    // No destructor signaling: verify via the process census (the ops
    // counters are gone with the engine).
    assert!(
        pid_alive(pid),
        "Drop must not have signaled after the explicit attempt"
    );
    // Test-infrastructure cleanup: numeric kill of OUR OWN unreaped
    // direct child (its PID is pinned while unreaped, so it cannot have
    // been reused). Production code never does this.
    let _ = Command::new("kill").arg("-9").arg(pid.to_string()).status();
    reap_own_child(pid);
    wait_gone(pid, Duration::from_secs(2), "post-drop census cleanup");
    let _ = std::fs::remove_file(&script);
}

#[test]
fn uncertain_wait_latches_and_stops_all_further_signaling() {
    // try_wait errors from the start: shutdown must record the error,
    // never kill, and a second explicit shutdown must still not kill.
    let script = mock_engine(": # ignore quit");
    let counters = std::sync::Arc::new(Counters::default());
    let ops = CountingOps::new(std::sync::Arc::clone(&counters), None, Some(EACCES));
    let spawn = |path: &Path| sh_spawn(path);
    let mut engine = UciEngine::new_with(&script, &fast_timeouts(), Box::new(ops), &spawn)
        .expect("handshake succeeds");
    let pid = engine.child_id();
    let errors = engine
        .shutdown()
        .expect_err("uncertain wait must be incomplete");
    let text = errors.to_string();
    assert!(text.contains("try_wait failed"), "{text}");
    assert!(
        errors
            .errors
            .iter()
            .any(|e| e.kind == ErrorKind::CleanupIncomplete),
        "{text}"
    );
    assert_eq!(
        counters.kills.load(Ordering::SeqCst),
        0,
        "no kill after uncertain wait"
    );
    assert!(
        pid_alive(pid),
        "uncertain child must not have been signaled"
    );

    let errors2 = engine
        .shutdown()
        .expect_err("second attempt still incomplete");
    assert!(
        errors2.to_string().contains("uncertain"),
        "the latched uncertainty is reported again: {errors2}"
    );
    assert_eq!(
        counters.kills.load(Ordering::SeqCst),
        0,
        "uncertainty is latched: still no kill"
    );
    // Test-infrastructure cleanup through the engine's own child handle.
    engine.child.kill().expect("real cleanup kill");
    engine.child.wait().expect("real cleanup wait");
    wait_gone(pid, Duration::from_secs(2), "uncertain cleanup");
    let _ = std::fs::remove_file(&script);
}

#[test]
fn constructor_cleanup_aggregates_kill_and_wait_errors() {
    // cleanup_child must record BOTH a simultaneous kill error and a
    // wait error, plus the incomplete marker — nothing dropped.
    let script = temp_script("#!/bin/sh\nsleep 30\n");
    let mut child = sh_spawn(&script).expect("spawn");
    let counters = std::sync::Arc::new(Counters::default());
    let ops = CountingOps::new(std::sync::Arc::clone(&counters), Some(EPERM), Some(EACCES));
    let mut errors = super::super::super::error::EngineErrors::new();
    cleanup_child(
        &mut child,
        &ops,
        Deadline::after(Duration::from_millis(200)),
        Deadline::after(Duration::from_millis(200)),
        &mut errors,
        None,
    );
    let text = errors.to_string();
    assert!(
        text.contains("kill during constructor cleanup failed"),
        "{text}"
    );
    assert!(
        text.contains("try_wait failed during constructor cleanup"),
        "{text}"
    );
    assert!(
        errors
            .errors
            .iter()
            .any(|e| e.kind == ErrorKind::CleanupIncomplete),
        "{text}"
    );
    assert_eq!(
        counters.kills.load(Ordering::SeqCst),
        1,
        "exactly one kill attempt"
    );
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_file(&script);
}

#[test]
fn natural_non_success_exit_racing_esrch_kill_is_recorded() {
    // Regression (parent early review 2, blocker A): the engine ignores
    // quit but exits 42 naturally at 150ms; the quit budget is 50ms and
    // the injected kill reports ESRCH (the kill did not happen). The
    // quit-deadline Timeout AND the natural non-success status must both
    // be recorded; the ESRCH with confirmed exit is not itself an error.
    let script = mock_engine("sleep 0.15; exit 42");
    let mut timeouts = fast_timeouts();
    timeouts.quit = Duration::from_millis(50);
    timeouts.cleanup = Duration::from_secs(3);
    let ops = FakeOps {
        kill_error: Some(ESRCH),
        try_wait_error: None,
        try_wait_never_exits: false,
    };
    let spawn = |path: &Path| sh_spawn(path);
    let mut engine =
        UciEngine::new_with(&script, &timeouts, Box::new(ops), &spawn).expect("handshake succeeds");
    let pid = engine.child_id();
    let errors = engine
        .shutdown()
        .expect_err("quit timeout + natural non-success exit must be recorded");
    let text = errors.to_string();
    assert!(
        !text.contains("kill failed"),
        "ESRCH + confirmed exit: {text}"
    );
    assert_eq!(errors.errors.len(), 2, "{errors}");
    assert_eq!(errors.errors[0].kind, ErrorKind::Timeout, "{errors}");
    assert!(errors.errors[0].message.contains("quit budget"), "{errors}");
    assert_eq!(
        errors.errors[1].kind,
        ErrorKind::CleanupIncomplete,
        "{errors}"
    );
    assert!(
        errors.errors[1].message.contains("non-success status"),
        "{errors}"
    );
    assert!(
        matches!(engine.state, ChildState::Reaped(_)),
        "exit must be observed"
    );
    wait_gone(pid, Duration::from_secs(2), "natural exit reap");
    let _ = std::fs::remove_file(&script);
}

#[test]
fn simultaneous_quit_write_and_try_wait_errors_are_separate_structured_entries() {
    // Regression (parent early review 2, blocker B): the mock closes its
    // stdin right after the handshake and stays alive, so the quit write
    // deterministically fails with EPIPE while the injected try_wait
    // errors with EACCES at the same moment. Both must appear as their
    // own structured EngineError entries (never flattened into text),
    // uncertainty must latch, and no kill may be attempted.
    // The mock closes stdin BEFORE printing uciok: the client can only
    // observe uciok after stdin is already closed, so the quit write
    // deterministically fails with EPIPE (no race with the close).
    let script =
        temp_script("#!/bin/sh\nread line\nexec 0<&-\nprintf 'id name T\\nuciok\\n'\nsleep 30\n");
    let counters = std::sync::Arc::new(Counters::default());
    let ops = CountingOps::new(std::sync::Arc::clone(&counters), None, Some(EACCES));
    let spawn = |path: &Path| sh_spawn(path);
    let mut engine = UciEngine::new_with(&script, &fast_timeouts(), Box::new(ops), &spawn)
        .expect("handshake succeeds");
    let pid = engine.child_id();
    let errors = engine
        .shutdown()
        .expect_err("simultaneous write+wait errors must be incomplete");
    assert_eq!(errors.errors.len(), 3, "{errors}");
    // Primary: the failed quit write, its own entry.
    assert_eq!(errors.errors[0].stage, ErrorStage::Cleanup);
    assert_eq!(errors.errors[0].kind, ErrorKind::Eof);
    assert!(
        errors.errors[0].message.contains("closed stdin"),
        "{errors}"
    );
    // Secondary: the try_wait OS error as its OWN structured entry.
    assert_eq!(errors.errors[1].stage, ErrorStage::Cleanup);
    assert_eq!(errors.errors[1].kind, ErrorKind::Io);
    assert!(
        errors.errors[1]
            .message
            .contains("try_wait after failed quit write"),
        "{errors}"
    );
    // Uncertainty latched: marker entry, and no kill was attempted.
    assert_eq!(errors.errors[2].kind, ErrorKind::CleanupIncomplete);
    assert!(errors.errors[2].message.contains("uncertain"), "{errors}");
    assert_eq!(
        counters.kills.load(Ordering::SeqCst),
        0,
        "no kill after uncertainty"
    );
    assert!(
        pid_alive(pid),
        "uncertain child must not have been signaled"
    );
    // Test-infrastructure cleanup through the engine's own child handle.
    engine.child.kill().expect("real cleanup kill");
    engine.child.wait().expect("real cleanup wait");
    wait_gone(pid, Duration::from_secs(2), "simultaneous-errors cleanup");
    let _ = std::fs::remove_file(&script);
}

#[test]
fn invalid_timeout_config_is_rejected_before_any_spawn() {
    let script = mock_engine("exit 0");
    let spawn_called = std::sync::Arc::new(AtomicUsize::new(0));
    let called = std::sync::Arc::clone(&spawn_called);
    let spawn = move |path: &Path| {
        called.fetch_add(1, Ordering::SeqCst);
        sh_spawn(path)
    };
    // Zero budget.
    let mut timeouts = fast_timeouts();
    timeouts.search = Duration::ZERO;
    let error = UciEngine::new_with(&script, &timeouts, real_ops(), &spawn)
        .expect_err("zero budget must be rejected");
    assert_eq!(error.kind, ErrorKind::InvalidConfig, "{error}");
    // Absurd budget.
    let mut timeouts = fast_timeouts();
    timeouts.search = Duration::MAX;
    let error = UciEngine::new_with(&script, &timeouts, real_ops(), &spawn)
        .expect_err("huge budget must be rejected");
    assert_eq!(error.kind, ErrorKind::InvalidConfig, "{error}");
    assert_eq!(
        spawn_called.load(Ordering::SeqCst),
        0,
        "validation happens before any spawn"
    );
    let _ = std::fs::remove_file(&script);
}

#[test]
fn deadline_after_huge_duration_never_panics() {
    let deadline = Deadline::after(Duration::MAX);
    assert!(deadline.remaining().is_some(), "clamped, not panicking");
    let instant = Deadline::after(Duration::ZERO);
    std::thread::sleep(Duration::from_millis(5));
    assert!(instant.expired(), "zero deadline expires immediately");
}

#[test]
fn closed_reader_errors_carry_the_callers_stage() {
    // Correction 4, item 8a: the WRITER stays present and only the
    // reader is removed, so the writes succeed and the error must come
    // from the read side — carrying the CALLER's stage (Ready for
    // new_game, Search for go_nodes) and the stdout-closed message, not
    // a write-side stdin error and not a hardcoded Search stage.
    let script = mock_engine("exit 0");
    let spawn = |path: &Path| sh_spawn(path);
    let mut engine = UciEngine::new_with(&script, &fast_timeouts(), real_ops(), &spawn)
        .expect("handshake succeeds");
    let pid = engine.child_id();
    // Kept alive (not dropped) so the mock's writes do not SIGPIPE and
    // the client's own writes keep succeeding: the errors under test
    // must come from the read side.
    let _taken_reader = engine.reader.take().expect("reader present");
    assert!(engine.writer.is_some(), "writer stays present");
    let error = engine.new_game(16, 1).expect_err("reader is closed");
    assert_eq!(error.stage, ErrorStage::Ready, "{error}");
    assert!(
        error.message.contains("engine stdout is closed"),
        "read-side message at Ready: {error}"
    );
    let error = engine.go_nodes(1).expect_err("reader is closed");
    assert_eq!(error.stage, ErrorStage::Search, "{error}");
    assert!(
        error.message.contains("engine stdout is closed"),
        "read-side message at Search: {error}"
    );
    // Cleanup: the mock exits 0 on quit; the missing reader makes the
    // drain unconfirmable, which is itself recorded (fail-closed) — the
    // test only requires the reap.
    let _ = engine.shutdown();
    wait_gone(pid, Duration::from_secs(2), "closed-reader cleanup");
    let _ = std::fs::remove_file(&script);
}

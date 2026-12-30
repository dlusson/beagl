//! Escalation and cleanup-state-machine unit tests: EPERM/ESRCH/EACCES
//! injection, quit-deadline timeout recording, non-success status
//! recording, held pipes, and Drop-adjacent behavior. Helpers are shared
//! with the parent `tests` module. (Parent early review 2 regressions
//! live in `more.rs`.)

use super::*;

#[test]
fn kill_eperm_without_confirmed_exit_is_cleanup_incomplete() {
    let script = mock_engine(": # ignore quit");
    let timeouts = fast_timeouts();
    let ops = FakeOps {
        kill_error: Some(EPERM),
        try_wait_error: None,
        try_wait_never_exits: false,
    };
    let spawn = |path: &Path| sh_spawn(path);
    let mut engine =
        UciEngine::new_with(&script, &timeouts, Box::new(ops), &spawn).expect("handshake succeeds");
    let pid = engine.child_id();
    let result = engine.shutdown();
    let errors = result.expect_err("EPERM kill must be incomplete");
    let text = errors.to_string();
    assert!(text.contains("kill failed"), "{text}");
    assert!(text.contains("did not exit"), "{text}");
    assert!(
        errors
            .errors
            .iter()
            .any(|e| e.kind == ErrorKind::CleanupIncomplete),
        "{text}"
    );
    // The engine is still running (kill was refused): clean up for real.
    assert!(pid_alive(pid), "refused kill must not have killed");
    engine.child.kill().expect("real cleanup kill");
    engine.child.wait().expect("real cleanup wait");
    wait_gone(pid, Duration::from_secs(2), "real cleanup");
    let _ = std::fs::remove_file(&script);
}

#[test]
fn kill_esrch_with_confirmed_exit_is_not_an_error_but_quit_timeout_is() {
    // The mock ignores quit but exits 0 on its own after 150ms; the fake
    // kill reports ESRCH. The observed exit status proves reaping, so the
    // ESRCH itself is not an error — but the quit deadline expired first,
    // and that primary Timeout is recorded and never erased.
    let script = mock_engine("sleep 0.15; exit 0");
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
        .expect_err("quit deadline expiry must be recorded");
    let text = errors.to_string();
    assert!(
        !text.contains("kill failed"),
        "ESRCH + confirmed exit: {text}"
    );
    assert_eq!(errors.errors.len(), 1, "{errors}");
    assert_eq!(errors.errors[0].kind, ErrorKind::Timeout, "{errors}");
    assert!(errors.errors[0].message.contains("quit budget"), "{errors}");
    wait_gone(pid, Duration::from_secs(2), "esrch confirmed exit");
    let _ = std::fs::remove_file(&script);
}

#[test]
fn kill_esrch_without_confirmed_exit_is_cleanup_incomplete() {
    let script = mock_engine(": # ignore quit");
    let mut timeouts = fast_timeouts();
    timeouts.kill = Duration::from_millis(200);
    let ops = FakeOps {
        kill_error: Some(ESRCH),
        try_wait_error: None,
        try_wait_never_exits: true, // injected uncertainty: never observes exit
    };
    let spawn = |path: &Path| sh_spawn(path);
    let mut engine =
        UciEngine::new_with(&script, &timeouts, Box::new(ops), &spawn).expect("handshake succeeds");
    let pid = engine.child_id();
    let errors = engine
        .shutdown()
        .expect_err("ESRCH without confirmed exit must be incomplete");
    let text = errors.to_string();
    assert!(text.contains("did not exit"), "{text}");
    assert!(
        errors
            .errors
            .iter()
            .any(|e| e.kind == ErrorKind::CleanupIncomplete),
        "{text}"
    );
    engine.child.kill().expect("real cleanup kill");
    engine.child.wait().expect("real cleanup wait");
    wait_gone(pid, Duration::from_secs(2), "real cleanup");
    let _ = std::fs::remove_file(&script);
}

#[test]
fn try_wait_eacces_is_an_explicit_error() {
    let script = mock_engine(": # ignore quit");
    let ops = FakeOps {
        kill_error: None,
        try_wait_error: Some(EACCES),
        try_wait_never_exits: false,
    };
    let spawn = |path: &Path| sh_spawn(path);
    let mut engine = UciEngine::new_with(&script, &fast_timeouts(), Box::new(ops), &spawn)
        .expect("handshake succeeds");
    let pid = engine.child_id();
    let errors = engine
        .shutdown()
        .expect_err("EACCES try_wait must be an explicit error");
    let text = errors.to_string();
    assert!(text.contains("try_wait failed"), "{text}");
    engine.child.kill().expect("real cleanup kill");
    engine.child.wait().expect("real cleanup wait");
    wait_gone(pid, Duration::from_secs(2), "real cleanup");
    let _ = std::fs::remove_file(&script);
}

#[test]
fn nonzero_self_exit_is_an_error() {
    let script = mock_engine("exit 42");
    let spawn = |path: &Path| sh_spawn(path);
    let mut engine = UciEngine::new_with(&script, &fast_timeouts(), real_ops(), &spawn)
        .expect("handshake succeeds");
    let pid = engine.child_id();
    let errors = engine
        .shutdown()
        .expect_err("nonzero self-exit must be an error");
    assert!(
        errors.to_string().contains("non-success status"),
        "{errors}"
    );
    wait_gone(pid, Duration::from_secs(2), "nonzero exit reap");
    let _ = std::fs::remove_file(&script);
}

#[test]
fn ignored_quit_escalation_records_quit_timeout_and_observed_status() {
    // Regression (parent early review 2, blocker A): an engine that ignores
    // quit and must be killed is NOT clean. The quit-deadline expiry is a
    // primary Timeout that successful kill/reap/drain never erases, and the
    // observed SIGKILL status is recorded without causality claims.
    let script = mock_engine(": # ignore quit");
    let mut timeouts = fast_timeouts();
    timeouts.cleanup = Duration::from_secs(3);
    let spawn = |path: &Path| sh_spawn(path);
    let mut engine =
        UciEngine::new_with(&script, &timeouts, real_ops(), &spawn).expect("handshake succeeds");
    let pid = engine.child_id();
    let started = Instant::now();
    let errors = engine
        .shutdown()
        .expect_err("ignored quit must be incomplete, never clean");
    assert!(started.elapsed() < Duration::from_secs(5), "bounded");
    assert_eq!(errors.errors.len(), 2, "{errors}");
    // Primary: quit-deadline Timeout (escalation never erases it).
    assert_eq!(errors.errors[0].stage, ErrorStage::Cleanup);
    assert_eq!(errors.errors[0].kind, ErrorKind::Timeout);
    assert!(errors.errors[0].message.contains("quit budget"), "{errors}");
    // Secondary: the observed non-success status (our SIGKILL), recorded
    // without suppressing it.
    assert_eq!(errors.errors[1].kind, ErrorKind::CleanupIncomplete);
    assert!(
        errors.errors[1].message.contains("non-success status"),
        "{errors}"
    );
    assert!(!engine.cleaned, "cleaned must stay false");
    wait_gone(pid, Duration::from_secs(2), "kill escalation reap");
    let _ = std::fs::remove_file(&script);
}

#[test]
fn held_pipe_after_reap_is_incomplete_and_nobody_is_signaled() {
    // The mock backgrounds a `sleep 2` that inherits stdout (holds the
    // pipe), then exits 0 on quit. The drain must time out -> explicit
    // CleanupIncomplete; the descendant must NOT be signaled and exits
    // naturally on its own.
    let pidfile = temp_script("").with_extension("heldpid");
    let script = temp_script(&format!(
        "#!/bin/sh\nwhile read line; do\n  case \"$line\" in\n    uci) echo 'id name T'; echo uciok;;\n    isready) echo readyok;;\n    quit) sleep 2 & echo $! > '{}'; exit 0;;\n  esac\ndone\n",
        pidfile.display()
    ));
    let mut timeouts = fast_timeouts();
    timeouts.cleanup = Duration::from_millis(400);
    let spawn = |path: &Path| sh_spawn(path);
    let mut engine =
        UciEngine::new_with(&script, &timeouts, real_ops(), &spawn).expect("handshake succeeds");
    let leader = engine.child_id();
    let errors = engine
        .shutdown()
        .expect_err("held pipe must be CleanupIncomplete");
    let text = errors.to_string();
    assert!(text.contains("pipe remains held"), "{text}");
    assert!(
        errors
            .errors
            .iter()
            .any(|e| e.kind == ErrorKind::CleanupIncomplete),
        "{text}"
    );
    wait_gone(leader, Duration::from_secs(2), "leader reap");
    // The descendant was NOT signaled: it is still alive right now.
    let descendant: u32 = std::fs::read_to_string(&pidfile)
        .expect("descendant pidfile")
        .trim()
        .parse()
        .expect("descendant pid");
    assert!(
        pid_alive(descendant),
        "descendant {descendant} must not have been signaled"
    );
    // It exits naturally on its own; nobody reaps or kills it here.
    wait_gone(
        descendant,
        Duration::from_secs(4),
        "descendant natural exit",
    );
    let _ = std::fs::remove_file(&script);
    let _ = std::fs::remove_file(&pidfile);
}

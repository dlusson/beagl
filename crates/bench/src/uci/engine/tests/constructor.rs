//! Production-constructor regressions (parent correction 4, item 3):
//! the late-spawn and partial-pipe construction paths of
//! `UciEngine::new_with` must retain reader/writer ownership, reap the
//! direct child, record every non-success status, drain stdout to EOF
//! within budget, report held pipes as CleanupIncomplete, close local
//! descriptors, and never signal descendants. Helpers are shared with
//! the parent `tests` module.

use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::super::super::deadline::Deadline;
use super::super::super::error::{EngineErrors, ErrorKind, ErrorStage};
use super::super::RealOps;
use super::super::UciEngine;
use super::super::construct::cleanup_child;
use super::{
    ESRCH, FakeOps, expired_deadline, fast_timeouts, pid_alive, real_ops, reap_via_std, sh_spawn,
    temp_script, wait_gone,
};

#[test]
fn constructor_late_spawn_records_natural_non_success_status_alongside_injected_esrch() {
    // Production late-spawn path: the spawn closure returns after the
    // spawn budget with a child that exits 42 on its own; the injected
    // kill reports ESRCH (the kill did not happen). The construction
    // error must keep the primary Spawn/Timeout AND retain the observed
    // non-success status as a STRUCTURED secondary (correction 4, items
    // 3 and 4) — not flattened into the message text.
    let script = temp_script("#!/bin/sh\nexit 42\n");
    let pid_slot = Arc::new(Mutex::new(None));
    let slot = Arc::clone(&pid_slot);
    let mut timeouts = fast_timeouts();
    timeouts.spawn = Duration::from_millis(50);
    let spawn = move |path: &Path| {
        std::thread::sleep(Duration::from_millis(300));
        let child = sh_spawn(path)?;
        *slot.lock().unwrap() = Some(child.id());
        Ok(child)
    };
    let ops = FakeOps {
        kill_error: Some(ESRCH),
        try_wait_error: None,
        try_wait_never_exits: false,
    };
    let error = UciEngine::new_with(&script, &timeouts, Box::new(ops), &spawn)
        .expect_err("late spawn must fail construction");
    assert_eq!(error.stage, ErrorStage::Spawn, "{error}");
    assert_eq!(error.kind, ErrorKind::Timeout, "{error}");
    assert!(error.message.contains("spawn budget"), "{error}");
    assert_eq!(
        error.secondaries.len(),
        1,
        "structured secondaries retained: {error:?}"
    );
    let secondary = &error.secondaries[0];
    assert_eq!(secondary.stage, ErrorStage::Cleanup, "{secondary}");
    assert_eq!(secondary.kind, ErrorKind::CleanupIncomplete, "{secondary}");
    assert!(
        secondary.message.contains("non-success status"),
        "natural exit 42 must be recorded: {secondary}"
    );
    assert!(
        !error.message.contains("non-success status"),
        "secondary must not be flattened into the primary message: {error}"
    );
    let pid = pid_slot.lock().unwrap().expect("spawn captured pid");
    wait_gone(pid, Duration::from_secs(3), "late-spawn constructor reap");
    let _ = std::fs::remove_file(&script);
}

#[test]
fn constructor_late_spawn_with_pipe_holding_descendant_reports_held_pipe_without_signaling() {
    // Production late-spawn path with a descendant holding stdout: the
    // direct child backgrounds a `sleep 2` (inherits stdout) and execs
    // `sleep 30`. Constructor cleanup kills and reaps ONLY the direct
    // child; the post-reap drain must report the still-held pipe as
    // CleanupIncomplete, and the descendant must NOT be signaled — it
    // exits naturally on its own.
    let pidfile = temp_script("").with_extension("constructorholder");
    let script = temp_script(&format!(
        "#!/bin/sh\nsleep 2 & echo $! > '{}'\nexec sleep 30\n",
        pidfile.display()
    ));
    let pid_slot = Arc::new(Mutex::new(None));
    let slot = Arc::clone(&pid_slot);
    let mut timeouts = fast_timeouts();
    timeouts.spawn = Duration::from_millis(50);
    timeouts.cleanup = Duration::from_millis(400);
    let pidfile_for_spawn = pidfile.clone();
    let spawn = move |path: &Path| {
        std::thread::sleep(Duration::from_millis(300));
        let child = sh_spawn(path)?;
        *slot.lock().unwrap() = Some(child.id());
        // Wait until the script has backgrounded the holder, so the
        // holder deterministically exists before constructor cleanup
        // runs (no kill-before-fork race).
        let start = Instant::now();
        while !pidfile_for_spawn.exists() {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "holder pidfile must appear"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        Ok(child)
    };
    let error = UciEngine::new_with(&script, &timeouts, real_ops(), &spawn)
        .expect_err("late spawn must fail construction");
    assert_eq!(error.stage, ErrorStage::Spawn, "{error}");
    assert_eq!(error.kind, ErrorKind::Timeout, "{error}");
    assert!(
        error
            .secondaries
            .iter()
            .any(|secondary| secondary.kind == ErrorKind::CleanupIncomplete
                && secondary.message.contains("non-success status")),
        "direct child's kill status recorded: {error:?}"
    );
    assert!(
        error
            .secondaries
            .iter()
            .any(|secondary| secondary.kind == ErrorKind::CleanupIncomplete
                && secondary.message.contains("pipe remains held")),
        "held pipe reported as CleanupIncomplete: {error:?}"
    );
    let leader = pid_slot.lock().unwrap().expect("spawn captured pid");
    wait_gone(leader, Duration::from_secs(2), "leader reap");
    // The descendant was NOT signaled: still alive right now.
    let holder: u32 = std::fs::read_to_string(&pidfile)
        .expect("holder pidfile")
        .trim()
        .parse()
        .expect("holder pid");
    assert!(
        pid_alive(holder),
        "holder {holder} must not have been signaled"
    );
    // It exits naturally on its own; nobody reaps or kills it here.
    wait_gone(holder, Duration::from_secs(4), "holder natural exit");
    let _ = std::fs::remove_file(&script);
    let _ = std::fs::remove_file(&pidfile);
}

#[test]
fn constructor_pipe_extraction_failure_reaps_and_drains_without_false_claims() {
    // Production partial-pipe paths (correction 4, item 3).
    // (a) stdin not piped, stdout piped: the extraction error is
    //     primary; cleanup still reaps the direct child, records the
    //     kill status, and drains the piped stdout to EOF — no false
    //     held-pipe claim.
    let pid_slot = Arc::new(Mutex::new(None));
    let slot = Arc::clone(&pid_slot);
    let spawn = move |_path: &Path| {
        // `exec sleep 30`: the shell replaces itself, so the direct child
        // can never leave a grandchild holding the pipe (a plain
        // `sh -c "sleep 30"` may fork, and the drain would then correctly
        // report a held pipe — see attempt-1 red evidence).
        let child = Command::new("/bin/sh")
            .arg("-c")
            .arg("exec sleep 30")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()?;
        *slot.lock().unwrap() = Some(child.id());
        Ok(child)
    };
    let script = temp_script("#!/bin/sh\nexit 0\n");
    let error = UciEngine::new_with(&script, &fast_timeouts(), real_ops(), &spawn)
        .expect_err("unpiped stdin must fail construction");
    assert_eq!(error.stage, ErrorStage::Spawn, "{error}");
    assert_eq!(error.kind, ErrorKind::Io, "{error}");
    assert!(error.message.contains("stdin was not piped"), "{error}");
    assert!(
        error
            .secondaries
            .iter()
            .any(|secondary| secondary.message.contains("non-success status")),
        "kill status recorded: {error:?}"
    );
    assert!(
        !error
            .secondaries
            .iter()
            .any(|secondary| secondary.message.contains("pipe remains held")),
        "piped stdout drained to EOF: no false held-pipe claim: {error:?}"
    );
    let pid = pid_slot.lock().unwrap().expect("spawn captured pid");
    wait_gone(pid, Duration::from_secs(2), "stdin-not-piped reap");

    // (b) stdout not piped, stdin piped: extraction error primary;
    // cleanup reaps the child and makes NO drain claim at all (there is
    // no pipe) — in particular no false held-pipe error.
    let pid_slot = Arc::new(Mutex::new(None));
    let slot = Arc::clone(&pid_slot);
    let spawn = move |_path: &Path| {
        let child = Command::new("/bin/sh")
            .arg("-c")
            .arg("exec sleep 30")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()?;
        *slot.lock().unwrap() = Some(child.id());
        Ok(child)
    };
    let error = UciEngine::new_with(&script, &fast_timeouts(), real_ops(), &spawn)
        .expect_err("unpiped stdout must fail construction");
    assert_eq!(error.stage, ErrorStage::Spawn, "{error}");
    assert!(error.message.contains("stdout was not piped"), "{error}");
    assert!(
        !error
            .secondaries
            .iter()
            .any(|secondary| secondary.message.contains("pipe remains held")),
        "no stdout pipe exists: no drain claim: {error:?}"
    );
    let pid = pid_slot.lock().unwrap().expect("spawn captured pid");
    wait_gone(pid, Duration::from_secs(2), "stdout-not-piped reap");
    let _ = std::fs::remove_file(&script);
}

#[test]
fn constructor_cleanup_observing_exit_after_the_budget_is_late_but_retains_the_reap() {
    // Item 2 (constructor wait): cleanup_child with an already-expired
    // wait deadline observes the cached exit 0 on its first poll. The
    // reap is retained (confirmed) and the late observation is recorded
    // as CleanupIncomplete; the drain still reaches EOF.
    let script = temp_script("#!/bin/sh\nexit 0\n");
    let mut child = sh_spawn(&script).expect("spawn");
    reap_via_std(&mut child);
    let mut errors = EngineErrors::new();
    cleanup_child(
        &mut child,
        &RealOps,
        expired_deadline(),
        Deadline::after(Duration::from_secs(2)),
        &mut errors,
        None,
    );
    assert_eq!(errors.errors.len(), 1, "{errors}");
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
    let _ = std::fs::remove_file(&script);
}

#[test]
fn constructor_cleanup_observing_exit_within_the_budget_is_on_time() {
    // Item 2 constructor control: same cached exit 0 within a fresh
    // budget produces no errors at all (kill on the reaped child is Ok
    // or ESRCH-with-confirmed-exit, status is success, drain reaches
    // EOF).
    let script = temp_script("#!/bin/sh\nexit 0\n");
    let mut child = sh_spawn(&script).expect("spawn");
    reap_via_std(&mut child);
    let mut errors = EngineErrors::new();
    cleanup_child(
        &mut child,
        &RealOps,
        Deadline::after(Duration::from_secs(2)),
        Deadline::after(Duration::from_secs(2)),
        &mut errors,
        None,
    );
    assert!(errors.is_empty(), "{errors}");
    let _ = std::fs::remove_file(&script);
}

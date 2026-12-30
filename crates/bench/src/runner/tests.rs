//! Debug-unwind evidence for worker panic containment. Gated on
//! `debug_assertions`: under release `panic=abort` the injected panic
//! would abort the whole test process, which is exactly the documented
//! residual this design does not claim to solve.

use std::io;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::Duration;

use super::*;
use crate::uci::TimeoutConfig;
use crate::uci::engine::RealOps;

fn test_timeouts() -> TimeoutConfig {
    TimeoutConfig {
        spawn: Duration::from_secs(5),
        handshake: Duration::from_secs(2),
        write: Duration::from_secs(1),
        ready: Duration::from_secs(2),
        search: Duration::from_secs(2),
        quit: Duration::from_millis(60),
        kill: Duration::from_secs(2),
        cleanup: Duration::from_secs(3),
    }
}

/// Spawns the mock through `/bin/sh <path>` (the shell reads the script
/// as input, so the overlayfs ETXTBSY exec race does not apply).
fn sh_spawn(path: &Path) -> io::Result<Child> {
    Command::new("/bin/sh")
        .arg(path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
}

#[test]
fn worker_panic_is_contained_and_shutdown_still_runs() {
    // Handshake-completing mock built only from shell builtins (printf,
    // read) so no descendant process can hold the pipes open. The mock
    // reads but never exits, so shutdown escalates: the quit-deadline
    // Timeout and the observed SIGKILL status are recorded (parent early
    // review 2, blocker A) alongside the contained worker panic.
    let dir = std::env::temp_dir().join(format!("beagl-runner-panic-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let script = dir.join("mock.sh");
    std::fs::write(
        &script,
        "#!/bin/sh\nprintf 'id name t\\nuciok\\n'\nwhile read -r line; do :; done\n",
    )
    .unwrap();
    let _ = std::fs::read(&script).unwrap();

    let mut engine = UciEngine::new_with(&script, &test_timeouts(), Box::new(RealOps), &sh_spawn)
        .expect("mock construction");
    let failures = Mutex::new(Vec::new());
    let cleanup_log = Mutex::new(CleanupLog::default());

    supervise_worker(&mut engine, 7, &failures, &cleanup_log, |_engine| {
        panic!("injected worker panic");
    });

    let failures = failures.into_inner().unwrap();
    assert_eq!(failures.len(), 3, "{failures:?}");
    // The explicit shutdown ran on the panic path and aggregated its
    // errors deterministically: quit-deadline Timeout first, then the
    // observed non-success status, then the contained worker panic.
    assert_eq!(failures[0].stage, ErrorStage::Cleanup);
    assert_eq!(failures[0].kind, ErrorKind::Timeout);
    assert!(failures[0].message.contains("quit budget"), "{failures:?}");
    assert_eq!(failures[1].stage, ErrorStage::Cleanup);
    assert_eq!(failures[1].kind, ErrorKind::CleanupIncomplete);
    assert!(
        failures[1].message.contains("non-success status"),
        "{failures:?}"
    );
    assert_eq!(failures[2].stage, ErrorStage::Worker);
    assert_eq!(failures[2].kind, ErrorKind::WorkerPanic);
    assert_eq!(failures[2].worker, Some(7));
    assert!(
        failures.iter().all(|failure| failure.worker == Some(7)),
        "{failures:?}"
    );
    // Cleanup was actually timed (the quit budget was consumed before
    // kill escalation).
    let log = cleanup_log.into_inner().unwrap();
    assert!(log.sum() >= Duration::from_millis(50), "cleanup was timed");
    assert!(
        log.wall() >= Duration::from_millis(50),
        "wall span recorded"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

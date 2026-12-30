#![cfg(target_os = "linux")]

//! Constructor-failure integration tests through the public runner:
//! structured stage/kind preservation, cleanup of already-spawned
//! engines, and structured secondary retention (parent correction 4,
//! item 4). Split from `cleanup_bounded.rs` to keep every module below
//! the 400-line aim.

mod common;

use std::time::{Duration, Instant};

use bench::uci::{ErrorKind, ErrorStage};

use common::*;

fn assert_all_reaped(dir: &TestDir) {
    for pid in read_pids(dir.path(), "engine.pid") {
        wait_gone(pid, Duration::from_secs(3), "engine reap");
    }
}

/// A mock whose SECOND spawn exits immediately (counter file), so worker
/// 0 constructs successfully and worker 1 fails the handshake.
const COUNTER_MOCK: &str = r#"#!/usr/bin/env python3
import os, sys

COUNTER = "__COUNTER__"
PIDFILE = "__PIDFILE__"

try:
    with open(COUNTER) as handle:
        n = int(handle.read().strip() or "0")
except FileNotFoundError:
    n = 0
n += 1
with open(COUNTER, "w") as handle:
    handle.write(str(n))
with open(PIDFILE + "." + str(os.getpid()), "w") as handle:
    handle.write(str(os.getpid()))

if n >= 2:
    sys.exit(0)

for raw in sys.stdin:
    cmd = raw.strip()
    if cmd == "uci":
        print("id name MockCount\nuciok", flush=True)
    elif cmd == "isready":
        print("readyok", flush=True)
    elif cmd == "quit":
        sys.exit(0)
"#;

#[test]
fn constructor_failure_preserves_structured_stage_and_cleans_up() {
    // Worker 0 spawns fine; worker 1's engine exits before the handshake.
    // The run error must keep the underlying Handshake/Eof stage/kind,
    // clean up worker 0's engine, and write no report.
    let dir = TestDir::new();
    let rows = vec![suite_row("p1", MATE_FEN, "g8h8 a1a8")];
    let suite = write_suite(dir.path(), "suite.csv", &rows);
    let counter = dir.path().join("counter");
    let script = render(
        COUNTER_MOCK,
        &[
            ("__COUNTER__", counter.to_str().unwrap()),
            (
                "__PIDFILE__",
                dir.path().join("engine.pid").to_str().unwrap(),
            ),
        ],
    );
    let engine = write_executable(&dir.path().join("counter_mock.py"), &script);
    let output = dir.path().join("report.json");

    // Local retry loop that resets the counter state on the transient
    // overlayfs ETXTBSY (test infrastructure only).
    let start = Instant::now();
    let error = loop {
        let _ = std::fs::remove_file(&counter);
        for entry in std::fs::read_dir(dir.path()).unwrap() {
            let name = entry.unwrap().file_name().to_string_lossy().into_owned();
            if name.starts_with("engine.pid.") {
                let _ = std::fs::remove_file(dir.path().join(name));
            }
        }
        match bench::runner::run_benchmark_bounded(
            &engine,
            &suite,
            1000,
            2,
            16,
            &output,
            &fast_timeouts(),
        ) {
            Ok(run) => panic!("expected constructor failure, got clean={}", run.clean),
            Err(error) if error.to_string().contains("Text file busy") => {
                assert!(
                    start.elapsed() < Duration::from_secs(60),
                    "ETXTBSY retry storm"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => break error,
        }
    };

    assert_eq!(error.stage, ErrorStage::Handshake, "{error}");
    assert_eq!(error.kind, ErrorKind::Eof, "{error}");
    assert!(
        error
            .message
            .contains("worker 1 engine construction failed"),
        "{error}"
    );
    assert!(
        !error.message.contains("cleanup after spawn failure"),
        "worker 0 cleaned up cleanly: {error}"
    );
    assert!(!output.exists(), "no report written on constructor failure");
    assert_eq!(read_pids(dir.path(), "engine.pid").len(), 2, "both spawned");
    assert_all_reaped(&dir);
}

/// Counter mock whose FIRST spawn handshakes but ignores quit (so its
/// shutdown during the constructor-failure drain records cleanup
/// errors), while the SECOND spawn exits before the handshake.
const COUNTER_MOCK_IGNORING_QUIT: &str = r#"#!/usr/bin/env python3
import os, sys, time

COUNTER = "__COUNTER__"
PIDFILE = "__PIDFILE__"

try:
    with open(COUNTER) as handle:
        n = int(handle.read().strip() or "0")
except FileNotFoundError:
    n = 0
n += 1
with open(COUNTER, "w") as handle:
    handle.write(str(n))
with open(PIDFILE + "." + str(os.getpid()), "w") as handle:
    handle.write(str(os.getpid()))

if n >= 2:
    sys.exit(0)

for raw in sys.stdin:
    cmd = raw.strip()
    if cmd == "uci":
        print("id name MockCountQuit\nuciok", flush=True)
    elif cmd == "isready":
        print("readyok", flush=True)
    elif cmd == "quit":
        time.sleep(30)
"#;

#[test]
fn constructor_failure_retains_worker_cleanup_failures_as_structured_secondaries() {
    // Correction 4, item 4: worker 1's construction fails (Handshake/Eof)
    // while worker 0's already-spawned engine fails its cleanup during
    // the drain (it ignores quit: quit-deadline Timeout + observed
    // SIGKILL status). The RunError must keep the primary stage/kind,
    // retain every worker-0 cleanup failure as its own structured,
    // worker-attributed secondary entry, and NOT flatten them into the
    // primary message text.
    let dir = TestDir::new();
    let rows = vec![suite_row("p1", MATE_FEN, "g8h8 a1a8")];
    let suite = write_suite(dir.path(), "suite.csv", &rows);
    let counter = dir.path().join("counter");
    let script = render(
        COUNTER_MOCK_IGNORING_QUIT,
        &[
            ("__COUNTER__", counter.to_str().unwrap()),
            (
                "__PIDFILE__",
                dir.path().join("engine.pid").to_str().unwrap(),
            ),
        ],
    );
    let engine = write_executable(&dir.path().join("counter_mock_quit.py"), &script);
    let output = dir.path().join("report.json");

    // Local retry loop that resets the counter state on the transient
    // overlayfs ETXTBSY (test infrastructure only).
    let start = Instant::now();
    let error = loop {
        let _ = std::fs::remove_file(&counter);
        for entry in std::fs::read_dir(dir.path()).unwrap() {
            let name = entry.unwrap().file_name().to_string_lossy().into_owned();
            if name.starts_with("engine.pid.") {
                let _ = std::fs::remove_file(dir.path().join(name));
            }
        }
        match bench::runner::run_benchmark_bounded(
            &engine,
            &suite,
            1000,
            2,
            16,
            &output,
            &fast_timeouts(),
        ) {
            Ok(run) => panic!("expected constructor failure, got clean={}", run.clean),
            Err(error) if error.to_string().contains("Text file busy") => {
                assert!(
                    start.elapsed() < Duration::from_secs(60),
                    "ETXTBSY retry storm"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => break error,
        }
    };

    // Primary: worker 1's handshake failure, stage/kind preserved.
    assert_eq!(error.stage, ErrorStage::Handshake, "{error}");
    assert_eq!(error.kind, ErrorKind::Eof, "{error}");
    assert!(
        error
            .message
            .contains("worker 1 engine construction failed"),
        "{error}"
    );
    // Nothing flattened into the primary message text.
    assert!(
        !error.message.contains("quit budget"),
        "secondaries must not be flattened into the message: {error}"
    );
    assert!(
        !error.message.contains("non-success status"),
        "secondaries must not be flattened into the message: {error}"
    );
    // Structured secondaries: worker 0's cleanup failures, each its own
    // worker-attributed entry.
    assert!(
        error.secondary.iter().any(|failure| {
            failure.worker == Some(0)
                && failure.stage == ErrorStage::Cleanup
                && failure.kind == ErrorKind::Timeout
                && failure.message.contains("quit budget")
        }),
        "worker 0 quit-timeout secondary retained: {:?}",
        error.secondary
    );
    assert!(
        error.secondary.iter().any(|failure| {
            failure.worker == Some(0)
                && failure.stage == ErrorStage::Cleanup
                && failure.kind == ErrorKind::CleanupIncomplete
                && failure.message.contains("non-success status")
        }),
        "worker 0 non-success-status secondary retained: {:?}",
        error.secondary
    );
    // Every secondary is a worker-attributed cleanup entry. Worker 0's
    // drain failures are deterministic (it ignores quit); worker 1's own
    // constructor-cleanup secondaries may also appear, attributed to
    // worker 1, depending on whether its quit write races the mock's
    // immediate exit — both are correctly retained and attributed.
    assert!(
        error
            .secondary
            .iter()
            .all(|failure| failure.worker.is_some() && failure.puzzle_id.is_none()),
        "secondaries are worker-attributed cleanup entries: {:?}",
        error.secondary
    );
    assert!(error.outcomes.is_empty(), "no puzzle work happened");
    assert!(!output.exists(), "no report written on constructor failure");
    assert_eq!(read_pids(dir.path(), "engine.pid").len(), 2, "both spawned");
    assert_all_reaped(&dir);
}

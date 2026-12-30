#![cfg(target_os = "linux")]

//! Lifecycle integration tests through the public runner: timeout-config
//! validation, a descendant holding the stdout pipe after leader exit
//! (never signaled), ignored quit escalation, and nonzero exit on quit.
//! Constructor-failure tests live in `constructor_bounded.rs`.

mod common;

use std::time::{Duration, Instant};

use bench::uci::{ErrorKind, ErrorStage};

use common::*;

fn assert_all_reaped(dir: &TestDir) {
    for pid in read_pids(dir.path(), "engine.pid") {
        wait_gone(pid, Duration::from_secs(3), "engine reap");
    }
}

#[test]
fn invalid_timeout_config_is_rejected_before_any_spawn() {
    let dir = TestDir::new();
    let rows = vec![suite_row("p1", MATE_FEN, "g8h8 a1a8")];
    let suite = write_suite(dir.path(), "suite.csv", &rows);
    let engine = mock_engine(&dir, &[("g8h8", "a1a8")], &[]);
    let output = dir.path().join("report.json");
    let mut timeouts = fast_timeouts();
    timeouts.search = Duration::ZERO;

    let error = run_bounded_err(&engine, &suite, 1000, 1, 16, &output, &timeouts);
    assert_eq!(error.stage, ErrorStage::Suite, "{error}");
    assert_eq!(error.kind, ErrorKind::InvalidConfig, "{error}");
    assert!(read_pids(dir.path(), "engine.pid").is_empty(), "no spawn");
    assert!(!output.exists(), "no report written");
}

#[test]
fn held_pipe_after_leader_exit_is_incomplete_and_holder_is_not_signaled() {
    // The engine solves the puzzle, then on quit forks a child that
    // inherits stdout (holds the pipe) and exits. The drain cannot
    // confirm EOF -> CleanupIncomplete; the holder must NOT be signaled
    // and exits naturally on its own.
    let dir = TestDir::new();
    let rows = vec![suite_row("p1", MATE_FEN, "g8h8 a1a8")];
    let suite = write_suite(dir.path(), "suite.csv", &rows);
    let engine = mock_engine(&dir, &[("g8h8", "a1a8")], &[("quit", "fork-hold")]);
    let output = dir.path().join("report.json");

    let run = run_bounded(&engine, &suite, 1000, 1, 16, &output, &fast_timeouts());

    assert!(!run.clean, "held pipe must make the run incomplete");
    assert_eq!(run.failures.len(), 1, "{:?}", run.failures);
    let failure = &run.failures[0];
    assert_eq!(failure.stage, ErrorStage::Cleanup, "{failure:?}");
    assert_eq!(failure.kind, ErrorKind::CleanupIncomplete, "{failure:?}");
    assert_eq!(failure.worker, Some(0), "{failure:?}");
    assert!(failure.puzzle_id.is_none(), "{failure:?}");
    assert!(failure.message.contains("pipe remains held"), "{failure:?}");
    // The puzzle itself succeeded; only the cleanup is incomplete.
    assert!(run.outcomes[0].full_solve, "{:?}", run.outcomes[0]);
    assert_eq!(run.report.puzzle_results.get("p1"), Some(&true));
    // The leader is reaped; the holder was never signaled.
    assert_all_reaped(&dir);
    let holder: u32 = std::fs::read_to_string(dir.path().join("engine.pid.holder"))
        .expect("holder pidfile")
        .trim()
        .parse()
        .expect("holder pid");
    assert!(
        pid_alive(holder),
        "holder {holder} must not have been signaled"
    );
    wait_gone(holder, Duration::from_secs(5), "holder natural exit");
}

#[test]
fn ignored_quit_escalation_is_incomplete_with_quit_timeout() {
    // Regression (parent early review 2, blocker A): the engine reads but
    // ignores quit. Bounded wait, then kill escalation with confirmed
    // reap and drained pipe — but the quit-deadline Timeout is a primary
    // error that the successful escalation never erases, and the observed
    // SIGKILL status is recorded without causality claims. The run is
    // incomplete, never clean.
    let dir = TestDir::new();
    let rows = vec![suite_row("p1", MATE_FEN, "g8h8 a1a8")];
    let suite = write_suite(dir.path(), "suite.csv", &rows);
    let engine = mock_engine(&dir, &[("g8h8", "a1a8")], &[("quit", "ignore")]);
    let output = dir.path().join("report.json");

    let started = Instant::now();
    let run = run_bounded(&engine, &suite, 1000, 1, 16, &output, &fast_timeouts());

    assert!(!run.clean, "ignored quit must make the run incomplete");
    assert!(started.elapsed() < Duration::from_secs(10), "bounded");
    assert_eq!(run.failures.len(), 2, "{:?}", run.failures);
    assert_eq!(run.failures[0].stage, ErrorStage::Cleanup);
    assert_eq!(run.failures[0].kind, ErrorKind::Timeout);
    assert!(
        run.failures[0].message.contains("quit budget"),
        "{:?}",
        run.failures
    );
    assert_eq!(run.failures[1].stage, ErrorStage::Cleanup);
    assert_eq!(run.failures[1].kind, ErrorKind::CleanupIncomplete);
    assert!(
        run.failures[1].message.contains("non-success status"),
        "{:?}",
        run.failures
    );
    assert!(
        run.failures
            .iter()
            .all(|f| f.worker == Some(0) && f.puzzle_id.is_none()),
        "{:?}",
        run.failures
    );
    assert!(run.outcomes[0].full_solve, "the puzzle itself solved");
    assert_all_reaped(&dir);
}

#[test]
fn nonzero_exit_on_quit_is_cleanup_incomplete() {
    // The engine exits 42 on quit: the observed non-success status is an
    // explicit cleanup failure even though the reap is confirmed.
    let dir = TestDir::new();
    let rows = vec![suite_row("p1", MATE_FEN, "g8h8 a1a8")];
    let suite = write_suite(dir.path(), "suite.csv", &rows);
    let engine = mock_engine(&dir, &[("g8h8", "a1a8")], &[("quit", "exit42")]);
    let output = dir.path().join("report.json");

    let run = run_bounded(&engine, &suite, 1000, 1, 16, &output, &fast_timeouts());

    assert!(!run.clean);
    assert_eq!(run.failures.len(), 1, "{:?}", run.failures);
    let failure = &run.failures[0];
    assert_eq!(failure.stage, ErrorStage::Cleanup, "{failure:?}");
    assert_eq!(failure.kind, ErrorKind::CleanupIncomplete, "{failure:?}");
    assert!(
        failure.message.contains("non-success status"),
        "{failure:?}"
    );
    assert!(run.outcomes[0].full_solve, "the puzzle itself solved");
    assert_all_reaped(&dir);
}

#![cfg(target_os = "linux")]

//! Runner failure-path integration tests: quarantine without retry,
//! surviving workers continuing, partial metrics and partial NPS
//! retention across later failures, and pre-spawn PuzzleId validation.

mod common;

use std::time::Duration;

use bench::uci::{ErrorKind, ErrorStage};

use common::*;

fn assert_all_reaped(dir: &TestDir) {
    for pid in read_pids(dir.path(), "engine.pid") {
        wait_gone(pid, Duration::from_secs(3), "engine reap");
    }
}

fn count_log(dir: &TestDir, predicate: impl Fn(&str) -> bool) -> usize {
    read_log(&dir.path().join("engine.log"))
        .iter()
        .filter(|line| predicate(line))
        .count()
}

/// Four puzzles where p2 (index 1) makes the engine return a malformed
/// move; p1/p3/p4 are solvable. Distinct Moves[0] keep log lines
/// attributable.
fn quarantine_suite(dir: &TestDir) -> (std::path::PathBuf, std::path::PathBuf) {
    let rows = vec![
        suite_row("p1", MATE_FEN, "g8h8 a1a8"),
        suite_row("p2", MATE_FEN, "g8f8 a1a8"),
        suite_row("p3", MATE_FEN, "f7f6 a1a8"),
        suite_row("p4", MATE_FEN, "f7f5 a1a8"),
    ];
    let suite = write_suite(dir.path(), "suite.csv", &rows);
    let engine = mock_engine(
        dir,
        &[
            ("g8h8", "a1a8"),
            ("g8f8", "RAW:bestmove zzz"),
            ("f7f6", "a1a8"),
            ("f7f5", "a1a8"),
        ],
        &[],
    );
    (suite, engine)
}

#[test]
fn quarantine_retires_the_worker_without_retry() {
    // One worker: p1 solves, p2 fails and retires the worker; p3/p4 are
    // never claimed. The bad puzzle is attempted exactly once.
    let dir = TestDir::new();
    let (suite, engine) = quarantine_suite(&dir);
    let output = dir.path().join("report.json");

    let run = run_bounded(&engine, &suite, 1000, 1, 16, &output, &fast_timeouts());

    assert!(!run.clean);
    assert_eq!(run.failures.len(), 3, "{:?}", run.failures);
    // Deterministic order: index 1 protocol failure, then missing outcomes.
    assert_eq!(run.failures[0].index, Some(1));
    assert_eq!(run.failures[0].kind, ErrorKind::Protocol);
    assert_eq!(run.failures[0].puzzle_id.as_deref(), Some("p2"));
    assert_eq!(run.failures[0].worker, Some(0));
    assert_eq!(run.failures[1].kind, ErrorKind::MissingOutcome);
    assert_eq!(run.failures[1].puzzle_id.as_deref(), Some("p3"));
    assert_eq!(run.failures[2].kind, ErrorKind::MissingOutcome);
    assert_eq!(run.failures[2].puzzle_id.as_deref(), Some("p4"));
    // Only p1 (full) and p2 (partial) received outcomes.
    assert_eq!(run.outcomes.len(), 2);
    assert!(run.outcomes[0].full_solve);
    assert_eq!(run.outcomes[1].id, "p2");
    assert_eq!(run.outcomes[1].tested, 1, "answered before validation");
    // No retry, no respawn, no reuse: the bad puzzle appears exactly once
    // and the never-claimed puzzles never appear at all.
    let bad = format!("position fen {MATE_FEN} moves g8f8");
    assert_eq!(count_log(&dir, |line| line == bad), 1, "no retry");
    assert_eq!(count_log(&dir, |line| line.contains("moves f7f6")), 0);
    assert_eq!(count_log(&dir, |line| line.contains("moves f7f5")), 0);
    assert_eq!(read_pids(dir.path(), "engine.pid").len(), 1, "no respawn");
    assert_all_reaped(&dir);
}

#[test]
fn quarantine_retires_one_worker_but_survivors_continue() {
    // Two workers: whichever worker claims p2 retires; the survivor
    // finishes p1/p3/p4. Exactly one failure, no missing outcomes.
    let dir = TestDir::new();
    let (suite, engine) = quarantine_suite(&dir);
    let output = dir.path().join("report.json");

    let run = run_bounded(&engine, &suite, 1000, 2, 16, &output, &fast_timeouts());

    assert!(!run.clean);
    assert_eq!(run.failures.len(), 1, "{:?}", run.failures);
    let failure = &run.failures[0];
    assert_eq!(failure.kind, ErrorKind::Protocol);
    assert_eq!(failure.puzzle_id.as_deref(), Some("p2"));
    assert_eq!(failure.index, Some(1));
    assert!(failure.worker.is_some(), "worker-attributed: {failure:?}");
    assert_eq!(run.outcomes.len(), 4, "survivors finished the rest");
    for outcome in &run.outcomes {
        if outcome.id == "p2" {
            assert!(!outcome.full_solve);
        } else {
            assert!(outcome.full_solve, "{outcome:?}");
        }
    }
    let bad = format!("position fen {MATE_FEN} moves g8f8");
    assert_eq!(count_log(&dir, |line| line == bad), 1, "no retry");
    assert_eq!(read_pids(dir.path(), "engine.pid").len(), 2, "no respawn");
    assert_all_reaped(&dir);
}

/// Multi-turn puzzle: turn 1 solves a1a2, then the reply h8g8, then turn 2
/// (expected b1b2) fails according to `turn_two`.
fn multi_turn_run(turn_two: &str) -> (TestDir, bench::runner::BoundedRun) {
    let dir = TestDir::new();
    let rows = vec![suite_row("p1", MATE_FEN, "g8h8 a1a2 h8g8 b1b2")];
    let suite = write_suite(dir.path(), "suite.csv", &rows);
    let engine = mock_engine(&dir, &[("g8h8", "a1a2"), ("g8h8 a1a2 h8g8", turn_two)], &[]);
    let output = dir.path().join("report.json");
    let run = run_bounded(&engine, &suite, 1000, 1, 16, &output, &fast_timeouts());
    (dir, run)
}

#[test]
fn partial_metrics_survive_a_later_search_hang() {
    // Turn 1 is correct (nps 1000); turn 2 hangs with no output. The
    // completed turn's tested/correct/NPS are retained. Shutdown then
    // records the quit-deadline Timeout and the observed SIGKILL status
    // (parent early review 2, blocker A) in addition to the search
    // failure — all deterministically ordered.
    let (dir, run) = multi_turn_run("HANG");
    assert!(!run.clean);
    assert_eq!(run.failures.len(), 3, "{:?}", run.failures);
    // Deterministic order: cleanup failures (index None) first, then the
    // puzzle failure (index Some(0)).
    assert_eq!(run.failures[0].stage, ErrorStage::Cleanup);
    assert_eq!(run.failures[0].kind, ErrorKind::Timeout);
    assert!(
        run.failures[0].message.contains("quit budget"),
        "{:?}",
        run.failures
    );
    assert_eq!(run.failures[1].stage, ErrorStage::Cleanup);
    assert_eq!(run.failures[1].kind, ErrorKind::CleanupIncomplete);
    assert_eq!(run.failures[2].stage, ErrorStage::Search);
    assert_eq!(run.failures[2].kind, ErrorKind::Timeout);
    assert_eq!(run.failures[2].puzzle_id.as_deref(), Some("p1"));
    assert_eq!(run.failures[2].index, Some(0));
    let outcome = &run.outcomes[0];
    assert_eq!(outcome.tested, 1, "turn 2 never answered: {outcome:?}");
    assert_eq!(outcome.correct, 1, "turn 1 retained: {outcome:?}");
    assert!(outcome.first_correct);
    assert!(!outcome.full_solve);
    assert_eq!(outcome.nps_count, 1, "{outcome:?}");
    assert_eq!(outcome.nps_total, 1000, "{outcome:?}");
    assert!(outcome.error.is_some());
    // Both turns were attempted with the exact node budget; the turn-2
    // position command carries the full move line (Moves[0] first).
    assert_eq!(count_log(&dir, |line| line == "go nodes 1000"), 2);
    let turn_two = format!("position fen {MATE_FEN} moves g8h8 a1a2 h8g8");
    assert_eq!(count_log(&dir, |line| line == turn_two), 1);
    assert!(run.report.errors.contains_key("p1"));
    assert_all_reaped(&dir);
}

#[test]
fn partial_nps_survives_a_late_read_eof() {
    // Turn 2 emits an info line with nps 777 and then dies before
    // bestmove: the already-parsed NPS of the FAILED turn is retained
    // (one value per turn, as a completed turn would record), and the
    // quit write to the dead engine is recorded as a secondary cleanup
    // failure (fail-closed).
    let (dir, run) = multi_turn_run("NPS-EOF");
    assert!(!run.clean);
    let outcome = &run.outcomes[0];
    assert_eq!(outcome.tested, 1, "no bestmove arrived: {outcome:?}");
    assert_eq!(outcome.correct, 1, "{outcome:?}");
    assert_eq!(outcome.nps_count, 2, "both turns observed nps: {outcome:?}");
    assert_eq!(outcome.nps_total, 1000 + 777, "{outcome:?}");
    // Puzzle failure plus the recorded quit-write failure to the dead engine.
    assert_eq!(run.failures.len(), 2, "{:?}", run.failures);
    assert!(run.failures.iter().any(|f| f.stage == ErrorStage::Search
        && f.kind == ErrorKind::Eof
        && f.puzzle_id.as_deref() == Some("p1")));
    assert!(
        run.failures.iter().any(|f| f.stage == ErrorStage::Cleanup
            && f.kind == ErrorKind::Eof
            && f.puzzle_id.is_none()
            && f.worker == Some(0)),
        "quit write to the deterministically-closed stdin must be recorded: {:?}",
        run.failures
    );
    assert_eq!(run.report.summary.avg_nps, (1000 + 777) / 2);
    assert_all_reaped(&dir);
}

#[test]
fn partial_nps_survives_a_late_read_timeout() {
    // Turn 2 emits nps 777 then hangs: the failed turn's parsed NPS is
    // retained, and shutdown records the quit-deadline Timeout plus the
    // observed SIGKILL status (parent early review 2, blocker A) after
    // kill escalation reaps the sleeping engine.
    let (dir, run) = multi_turn_run("NPS-HANG");
    assert!(!run.clean);
    assert_eq!(run.failures.len(), 3, "{:?}", run.failures);
    assert_eq!(run.failures[0].stage, ErrorStage::Cleanup);
    assert_eq!(run.failures[0].kind, ErrorKind::Timeout);
    assert_eq!(run.failures[1].stage, ErrorStage::Cleanup);
    assert_eq!(run.failures[1].kind, ErrorKind::CleanupIncomplete);
    assert_eq!(run.failures[2].stage, ErrorStage::Search);
    assert_eq!(run.failures[2].kind, ErrorKind::Timeout);
    assert_eq!(run.failures[2].puzzle_id.as_deref(), Some("p1"));
    let outcome = &run.outcomes[0];
    assert_eq!(outcome.tested, 1, "{outcome:?}");
    assert_eq!(outcome.correct, 1, "{outcome:?}");
    assert_eq!(outcome.nps_count, 2, "{outcome:?}");
    assert_eq!(outcome.nps_total, 1000 + 777, "{outcome:?}");
    assert_all_reaped(&dir);
}

#[test]
fn duplicate_and_empty_puzzle_ids_are_rejected_before_any_spawn() {
    // Duplicate ids.
    let dir = TestDir::new();
    let rows = vec![
        suite_row("dup", MATE_FEN, "g8h8 a1a8"),
        suite_row("dup", MATE_FEN, "g8f8 a1a8"),
    ];
    let suite = write_suite(dir.path(), "suite.csv", &rows);
    let engine = mock_engine(&dir, &[("g8h8", "a1a8")], &[]);
    let output = dir.path().join("report.json");
    let error = run_bounded_err(&engine, &suite, 1000, 1, 16, &output, &fast_timeouts());
    assert_eq!(error.stage, ErrorStage::Suite, "{error}");
    assert_eq!(error.kind, ErrorKind::InvalidSuite, "{error}");
    assert!(error.message.contains("duplicate PuzzleId"), "{error}");
    assert!(read_pids(dir.path(), "engine.pid").is_empty(), "no spawn");
    assert!(!output.exists(), "no report written");

    // Empty id.
    let dir = TestDir::new();
    let rows = vec![suite_row("", MATE_FEN, "g8h8 a1a8")];
    let suite = write_suite(dir.path(), "suite.csv", &rows);
    let engine = mock_engine(&dir, &[("g8h8", "a1a8")], &[]);
    let output = dir.path().join("report.json");
    let error = run_bounded_err(&engine, &suite, 1000, 1, 16, &output, &fast_timeouts());
    assert_eq!(error.kind, ErrorKind::InvalidSuite, "{error}");
    assert!(error.message.contains("empty PuzzleId"), "{error}");
    assert!(read_pids(dir.path(), "engine.pid").is_empty(), "no spawn");
    assert!(!output.exists(), "no report written");
}

#[test]
fn report_write_failure_retains_prior_failures_and_partial_outcomes() {
    // Correction 4, item 4: the puzzle run fails (p2 malformed move ->
    // quarantine; p3/p4 unclaimed with one worker) and THEN the report
    // write fails (the output path is an existing directory, so
    // File::create fails deterministically with EISDIR). The returned
    // RunError must be the write failure (Suite/Io) while RETAINING all
    // prior structured failures as secondaries and the partial outcomes
    // as diagnostics — never dropping them behind the new I/O error.
    let dir = TestDir::new();
    let (suite, engine) = quarantine_suite(&dir);
    let output = dir.path().join("report_target");
    std::fs::create_dir_all(&output).unwrap();

    let error = run_bounded_err(&engine, &suite, 1000, 1, 16, &output, &fast_timeouts());

    assert_eq!(error.stage, ErrorStage::Suite, "{error}");
    assert_eq!(error.kind, ErrorKind::Io, "{error}");
    assert!(error.message.contains("failed to write report"), "{error}");
    // Every prior structured failure is retained as a secondary.
    assert!(
        error.secondary.iter().any(|failure| {
            failure.stage == ErrorStage::Search
                && failure.kind == ErrorKind::Protocol
                && failure.puzzle_id.as_deref() == Some("p2")
                && failure.index == Some(1)
                && failure.worker == Some(0)
        }),
        "puzzle failure retained: {:?}",
        error.secondary
    );
    assert_eq!(
        error
            .secondary
            .iter()
            .filter(|failure| failure.kind == ErrorKind::MissingOutcome)
            .count(),
        2,
        "p3/p4 missing outcomes retained once each: {:?}",
        error.secondary
    );
    // Partial-outcome diagnostics are retained.
    assert_eq!(error.outcomes.len(), 2, "{:?}", error.outcomes);
    assert!(error.outcomes[0].full_solve);
    assert_eq!(error.outcomes[1].id, "p2");
    assert_eq!(error.outcomes[1].tested, 1, "answered before validation");
    assert_all_reaped(&dir);
}

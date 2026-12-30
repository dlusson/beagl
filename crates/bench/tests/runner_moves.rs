#![cfg(target_os = "linux")]

//! Returned-move validation through the runner: special moves (promotion,
//! underpromotion, en passant, castling) score normally, while malformed,
//! illegal, wrong-side, and null returns are structured errors that
//! quarantine the worker. A legal wrong move remains an ordinary miss
//! (covered in runner_bounded.rs).

mod common;

use std::time::Duration;

use bench::uci::{ErrorKind, ErrorStage};

use common::*;

fn assert_all_reaped(dir: &TestDir) {
    for pid in read_pids(dir.path(), "engine.pid") {
        wait_gone(pid, Duration::from_secs(3), "engine reap");
    }
}

#[test]
fn special_moves_validate_through_the_runner() {
    // Promotion, underpromotion, en passant, and castling returns are all
    // legal in their exact positions and score as full solves.
    let dir = TestDir::new();
    let rows = vec![
        suite_row("promo", PROMO_FEN, "h1h2 e7e8q"),
        suite_row("underpromo", PROMO_FEN, "h1g1 e7e8n"),
        suite_row("ep", EP_FEN, "d7d5 e5d6"),
        suite_row("castle", CASTLE_FEN, "a8a7 e1g1"),
    ];
    let suite = write_suite(dir.path(), "suite.csv", &rows);
    let engine = mock_engine(
        &dir,
        &[
            ("h1h2", "e7e8q"),
            ("h1g1", "e7e8n"),
            ("d7d5", "e5d6"),
            ("a8a7", "e1g1"),
        ],
        &[],
    );
    let output = dir.path().join("report.json");

    let run = run_bounded(&engine, &suite, 1000, 2, 16, &output, &fast_timeouts());

    assert!(run.clean, "failures: {:?}", run.failures);
    assert_eq!(run.outcomes.len(), 4);
    for outcome in &run.outcomes {
        assert!(outcome.full_solve, "{outcome:?}");
        assert_eq!(outcome.correct, 1, "{outcome:?}");
        assert!(outcome.error.is_none(), "{outcome:?}");
    }
    assert_all_reaped(&dir);
}

/// Runs one single-puzzle suite whose engine returns `response` and
/// asserts the structured quarantine semantics shared by every invalid
/// returned-move case.
fn assert_invalid_return_quarantines(response: &str, expected_message: &str) {
    let dir = TestDir::new();
    let rows = vec![suite_row("p1", MATE_FEN, "g8h8 a1a8")];
    let suite = write_suite(dir.path(), "suite.csv", &rows);
    let engine = mock_engine(&dir, &[("g8h8", response)], &[]);
    let output = dir.path().join("report.json");

    let run = run_bounded(&engine, &suite, 1000, 1, 16, &output, &fast_timeouts());

    assert!(!run.clean, "an invalid return must make the run incomplete");
    assert_eq!(run.failures.len(), 1, "{:?}", run.failures);
    let failure = &run.failures[0];
    assert_eq!(failure.stage, ErrorStage::Search, "{failure:?}");
    assert_eq!(failure.kind, ErrorKind::Protocol, "{failure:?}");
    assert_eq!(failure.puzzle_id.as_deref(), Some("p1"), "{failure:?}");
    assert_eq!(failure.index, Some(0), "{failure:?}");
    assert_eq!(failure.worker, Some(0), "{failure:?}");
    assert!(
        failure.message.contains(expected_message),
        "expected {expected_message:?} in {:?}",
        failure.message
    );
    // The answered turn counts as tested BEFORE validation; the partial
    // outcome and its stringified error are retained for the report.
    assert_eq!(run.outcomes.len(), 1);
    let outcome = &run.outcomes[0];
    assert_eq!(outcome.tested, 1, "{outcome:?}");
    assert_eq!(outcome.correct, 0, "{outcome:?}");
    assert!(!outcome.full_solve, "{outcome:?}");
    let error = outcome.error.as_ref().expect("partial outcome error");
    assert!(error.contains("Protocol"), "{error}");
    assert!(
        run.report.errors.contains_key("p1"),
        "report errors carry the puzzle: {:?}",
        run.report.errors
    );
    assert_all_reaped(&dir);
}

#[test]
fn malformed_returned_move_is_a_structured_error() {
    assert_invalid_return_quarantines("RAW:bestmove zzz", "malformed UCI move");
}

#[test]
fn illegal_returned_move_is_a_structured_error() {
    assert_invalid_return_quarantines("RAW:bestmove e2e5", "illegal UCI move");
}

#[test]
fn wrong_side_returned_move_is_rejected() {
    // g8h7 is a black move while white is to move after Moves[0].
    assert_invalid_return_quarantines("RAW:bestmove g8h7", "illegal UCI move");
}

#[test]
fn null_move_token_is_rejected() {
    assert_invalid_return_quarantines("RAW:bestmove 0000", "illegal UCI move");
}

#[test]
fn bare_null_bestmove_is_a_structured_error() {
    assert_invalid_return_quarantines("NULL", "null bestmove");
}

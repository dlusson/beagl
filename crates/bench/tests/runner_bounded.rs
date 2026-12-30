#![cfg(target_os = "linux")]

//! Runner-level integration tests for the bounded benchmark: persistent
//! engines, dynamic claims, deterministic outcomes across worker counts,
//! exact transcripts, and base scoring semantics (misses and alternate
//! mates). All mocks are synthetic python engines.

mod common;

use std::time::Duration;

use common::*;

fn count_log(dir: &TestDir, predicate: impl Fn(&str) -> bool) -> usize {
    read_log(&dir.path().join("engine.log"))
        .iter()
        .filter(|line| predicate(line))
        .count()
}

fn assert_all_reaped(dir: &TestDir) {
    for pid in read_pids(dir.path(), "engine.pid") {
        wait_gone(pid, Duration::from_secs(3), "engine reap");
    }
}

#[test]
fn persistent_engines_spawn_once_per_worker_and_isolate_each_puzzle() {
    // Five puzzles, two workers: exactly two engine processes exist for
    // the whole run, and every puzzle gets its own
    // ucinewgame/options/isready isolation round trip.
    let dir = TestDir::new();
    let first_moves = ["g8h8", "g8f8", "f7f6", "f7f5", "g7g6"];
    let rows: Vec<String> = first_moves
        .iter()
        .enumerate()
        .map(|(index, mv)| suite_row(&format!("p{index}"), MATE_FEN, &format!("{mv} a1a8")))
        .collect();
    let suite = write_suite(dir.path(), "suite.csv", &rows);
    let responses: Vec<(&str, &str)> = first_moves.iter().map(|mv| (*mv, "a1a8")).collect();
    let engine = mock_engine(&dir, &responses, &[]);
    let output = dir.path().join("report.json");

    let run = run_bounded(&engine, &suite, 1000, 2, 16, &output, &fast_timeouts());

    assert!(run.clean, "failures: {:?}", run.failures);
    assert_eq!(
        read_pids(dir.path(), "engine.pid").len(),
        2,
        "one spawn per worker"
    );
    assert_eq!(
        count_log(&dir, |line| line == "uci"),
        2,
        "one handshake per engine"
    );
    assert_eq!(count_log(&dir, |line| line == "ucinewgame"), 5);
    assert_eq!(count_log(&dir, |line| line == "isready"), 5);
    assert_eq!(
        count_log(&dir, |line| line == "setoption name Hash value 16"),
        5
    );
    assert_eq!(
        count_log(&dir, |line| line == "setoption name Threads value 1"),
        5
    );
    assert_eq!(count_log(&dir, |line| line.starts_with("position fen ")), 5);
    assert_eq!(count_log(&dir, |line| line == "go nodes 1000"), 5);
    assert_eq!(count_log(&dir, |line| line == "quit"), 2);
    assert_eq!(run.outcomes.len(), 5);
    for outcome in &run.outcomes {
        assert!(outcome.full_solve, "{outcome:?}");
        assert_eq!(outcome.tested, 1, "{outcome:?}");
        assert_eq!(outcome.correct, 1, "{outcome:?}");
        assert_eq!(outcome.nps_count, 1, "{outcome:?}");
        assert_eq!(outcome.nps_total, 1000, "{outcome:?}");
        assert!(outcome.error.is_none(), "{outcome:?}");
    }
    assert!(run.durations.run_ms > 0, "run duration recorded");
    assert_all_reaped(&dir);
}

#[test]
fn dynamic_claims_cover_each_puzzle_exactly_once() {
    // Six puzzles, three workers: every puzzle is attempted exactly once
    // (distinct Moves[0] make each position command identifiable).
    let dir = TestDir::new();
    let first_moves = ["g8h8", "g8f8", "f7f6", "f7f5", "g7g6", "g7g5"];
    let rows: Vec<String> = first_moves
        .iter()
        .enumerate()
        .map(|(index, mv)| suite_row(&format!("p{index}"), MATE_FEN, &format!("{mv} a1a8")))
        .collect();
    let suite = write_suite(dir.path(), "suite.csv", &rows);
    let responses: Vec<(&str, &str)> = first_moves.iter().map(|mv| (*mv, "a1a8")).collect();
    let engine = mock_engine(&dir, &responses, &[]);
    let output = dir.path().join("report.json");

    let run = run_bounded(&engine, &suite, 1000, 3, 16, &output, &fast_timeouts());

    assert!(run.clean, "failures: {:?}", run.failures);
    assert_eq!(run.outcomes.len(), 6);
    let mut ids: Vec<&str> = run.outcomes.iter().map(|o| o.id.as_str()).collect();
    ids.sort_unstable();
    assert_eq!(ids, ["p0", "p1", "p2", "p3", "p4", "p5"]);
    for mv in first_moves {
        let expected = format!("position fen {MATE_FEN} moves {mv}");
        assert_eq!(
            count_log(&dir, |line| line == expected),
            1,
            "puzzle with Moves[0] {mv} attempted exactly once"
        );
    }
    assert_all_reaped(&dir);
}

#[test]
fn outcomes_are_deterministic_across_worker_counts() {
    // Same suite with 1 and 3 workers must produce identical per-puzzle
    // outcomes and report semantics (wall time excluded).
    let rows = vec![
        suite_row("p1", MATE_FEN, "g8h8 a1a8"),
        suite_row("p2", MATE_FEN, "g8f8 a1a8"),
        suite_row("p3", MATE_FEN_MIRRORED, "b8a8 h1h8"),
        suite_row("p4", PROMO_FEN, "h1h2 e7e8q"),
    ];
    let responses = [
        ("g8h8", "a1a8"),  // expected match -> full solve
        ("g8f8", "a1a2"),  // legal wrong move -> ordinary miss
        ("b8a8", "g1g8"),  // alternate mate -> full credit
        ("h1h2", "e7e8q"), // promotion -> full solve
    ];

    let run_one = {
        let dir = TestDir::new();
        let suite = write_suite(dir.path(), "suite.csv", &rows);
        let engine = mock_engine(&dir, &responses, &[]);
        let output = dir.path().join("report.json");
        let run = run_bounded(&engine, &suite, 1000, 1, 16, &output, &fast_timeouts());
        assert_all_reaped(&dir);
        run
    };
    let run_three = {
        let dir = TestDir::new();
        let suite = write_suite(dir.path(), "suite.csv", &rows);
        let engine = mock_engine(&dir, &responses, &[]);
        let output = dir.path().join("report.json");
        let run = run_bounded(&engine, &suite, 1000, 3, 16, &output, &fast_timeouts());
        assert_all_reaped(&dir);
        run
    };

    assert!(run_one.clean && run_three.clean);
    type Semantics = (String, usize, usize, bool, bool, u64, usize, Option<String>);
    let semantics = |run: &bench::runner::BoundedRun| -> Vec<Semantics> {
        run.outcomes
            .iter()
            .map(|o| {
                (
                    o.id.clone(),
                    o.tested,
                    o.correct,
                    o.first_correct,
                    o.full_solve,
                    o.nps_total,
                    o.nps_count,
                    o.error.clone(),
                )
            })
            .collect()
    };
    assert_eq!(semantics(&run_one), semantics(&run_three));
    assert_eq!(
        run_one.report.puzzle_results,
        run_three.report.puzzle_results
    );
    assert_eq!(
        run_one.report.summary.first_move_acc,
        run_three.report.summary.first_move_acc
    );
    assert_eq!(
        run_one.report.summary.full_solve_acc,
        run_three.report.summary.full_solve_acc
    );
    assert_eq!(
        run_one.report.summary.move_acc,
        run_three.report.summary.move_acc
    );
    assert_eq!(
        run_one.report.summary.avg_nps,
        run_three.report.summary.avg_nps
    );
    // Spot-check the mixed semantics itself.
    fn by_id<'a>(run: &'a bench::runner::BoundedRun, id: &str) -> &'a bench::puzzle::PuzzleOutcome {
        run.outcomes.iter().find(|o| o.id == id).expect("outcome")
    }
    assert!(by_id(&run_one, "p1").full_solve);
    assert!(!by_id(&run_one, "p2").full_solve);
    assert_eq!(by_id(&run_one, "p2").correct, 0, "legal miss scores zero");
    assert!(
        by_id(&run_one, "p3").full_solve,
        "alternate mate keeps credit"
    );
    assert!(by_id(&run_one, "p4").full_solve);
}

#[test]
fn exact_transcript_and_tt_isolation_commands() {
    // One worker, two puzzles: the engine log must be exactly the base
    // sequence with Moves[0] applied first, exact `go nodes N`, and
    // per-puzzle ucinewgame/Hash/Threads/isready isolation.
    let dir = TestDir::new();
    let rows = vec![
        suite_row("p1", MATE_FEN, "g8h8 a1a8"),
        suite_row("p2", PROMO_FEN, "h1h2 e7e8q"),
    ];
    let suite = write_suite(dir.path(), "suite.csv", &rows);
    let engine = mock_engine(&dir, &[("g8h8", "a1a8"), ("h1h2", "e7e8q")], &[]);
    let output = dir.path().join("report.json");

    let run = run_bounded(&engine, &suite, 1000, 1, 16, &output, &fast_timeouts());

    assert!(run.clean, "failures: {:?}", run.failures);
    let log = read_log(&dir.path().join("engine.log"));
    assert_eq!(
        log,
        vec![
            "uci".to_owned(),
            "ucinewgame".to_owned(),
            "setoption name Hash value 16".to_owned(),
            "setoption name Threads value 1".to_owned(),
            "isready".to_owned(),
            format!("position fen {MATE_FEN} moves g8h8"),
            "go nodes 1000".to_owned(),
            "ucinewgame".to_owned(),
            "setoption name Hash value 16".to_owned(),
            "setoption name Threads value 1".to_owned(),
            "isready".to_owned(),
            format!("position fen {PROMO_FEN} moves h1h2"),
            "go nodes 1000".to_owned(),
            "quit".to_owned(),
        ],
        "exact transcript: {log:?}"
    );
    // Single worker: the cleanup wall span and the worker sum are the
    // same interval (item: never confuse a worker-sum with wall time).
    assert_eq!(
        run.durations.cleanup_wall_ms, run.durations.cleanup_sum_ms,
        "single-worker wall equals sum"
    );
    assert_all_reaped(&dir);
}

#[test]
fn legal_wrong_move_is_an_ordinary_miss_not_a_failure() {
    let dir = TestDir::new();
    let rows = vec![suite_row("p1", MATE_FEN, "g8h8 a1a8")];
    let suite = write_suite(dir.path(), "suite.csv", &rows);
    let engine = mock_engine(&dir, &[("g8h8", "a1a2")], &[]);
    let output = dir.path().join("report.json");

    let run = run_bounded(&engine, &suite, 1000, 1, 16, &output, &fast_timeouts());

    assert!(
        run.clean,
        "a legal miss is not a run failure: {:?}",
        run.failures
    );
    assert!(run.failures.is_empty());
    let outcome = &run.outcomes[0];
    assert_eq!(outcome.tested, 1);
    assert_eq!(outcome.correct, 0);
    assert!(!outcome.first_correct);
    assert!(!outcome.full_solve);
    assert!(outcome.error.is_none(), "{outcome:?}");
    assert_eq!(run.report.puzzle_results.get("p1"), Some(&false));
    assert!(run.report.errors.is_empty(), "{:?}", run.report.errors);
    assert_all_reaped(&dir);
}

#[test]
fn alternate_mate_retains_full_credit() {
    // The engine returns g1g8 (mate) where the suite expects h1h8 (also
    // mate): base alternate-mate semantics retain full credit.
    let dir = TestDir::new();
    let rows = vec![suite_row("p1", MATE_FEN_MIRRORED, "b8a8 h1h8")];
    let suite = write_suite(dir.path(), "suite.csv", &rows);
    let engine = mock_engine(&dir, &[("b8a8", "g1g8")], &[]);
    let output = dir.path().join("report.json");

    let run = run_bounded(&engine, &suite, 1000, 1, 16, &output, &fast_timeouts());

    assert!(run.clean, "failures: {:?}", run.failures);
    let outcome = &run.outcomes[0];
    assert_eq!(outcome.tested, 1);
    assert_eq!(outcome.correct, 1);
    assert!(outcome.first_correct);
    assert!(
        outcome.full_solve,
        "alternate mate retains credit: {outcome:?}"
    );
    assert!(outcome.error.is_none());
    assert_eq!(run.report.puzzle_results.get("p1"), Some(&true));
    assert_all_reaped(&dir);
}

#![cfg(unix)]

mod common;

use bench::diff::{DiffError, compute_diff, diff_json, diff_markdown};
use bench::schema::decode_report;
use common::{legacy_json, make_report, outcome};

const HEAD_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const HEAD_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn base_report() -> bench::report::Report {
    make_report(
        "smoke_100",
        "suite-sha",
        25_000,
        "engine-sha-a",
        HEAD_A,
        vec![
            outcome("a", true, true, 3, 3),
            outcome("b", false, false, 1, 0),
            outcome("c", true, false, 2, 1),
            outcome("d", false, true, 2, 2),
        ],
    )
}

fn candidate_report() -> bench::report::Report {
    make_report(
        "smoke_100",
        "suite-sha",
        25_000,
        "engine-sha-b",
        HEAD_B,
        vec![
            outcome("a", true, true, 3, 3),
            outcome("b", true, true, 2, 2),
            outcome("c", false, false, 2, 0),
            outcome("d", false, false, 2, 1),
        ],
    )
}

#[test]
fn exact_transitions_are_computed_per_id() {
    let diff = compute_diff(&base_report(), &candidate_report()).unwrap();
    assert_eq!(diff.newly_solved.iter().collect::<Vec<_>>(), vec!["b"]);
    assert_eq!(diff.regressed.iter().collect::<Vec<_>>(), vec!["d"]);
    assert_eq!(diff.first_move_gained.iter().collect::<Vec<_>>(), vec!["b"]);
    assert_eq!(diff.first_move_lost.iter().collect::<Vec<_>>(), vec!["c"]);
    assert_eq!(diff.move_gained.iter().collect::<Vec<_>>(), vec!["b"]);
    assert_eq!(diff.move_lost.iter().collect::<Vec<_>>(), vec!["c", "d"]);
    assert_eq!(diff.puzzle_count, 4);
}

#[test]
fn identical_reports_have_no_transitions() {
    let base = base_report();
    let candidate = base_report();
    let diff = compute_diff(&base, &candidate).unwrap();
    assert!(diff.newly_solved.is_empty());
    assert!(diff.regressed.is_empty());
    assert!(diff.first_move_gained.is_empty());
    assert!(diff.first_move_lost.is_empty());
    assert!(diff.move_gained.is_empty());
    assert!(diff.move_lost.is_empty());
}

#[test]
fn missing_id_in_candidate_is_explicit_error_not_defaulted() {
    let base = base_report();
    let candidate = make_report(
        "smoke_100",
        "suite-sha",
        25_000,
        "engine-sha-b",
        HEAD_B,
        vec![
            outcome("a", true, true, 3, 3),
            outcome("b", true, true, 2, 2),
            outcome("c", false, false, 2, 0),
            // "d" is missing from the candidate.
        ],
    );
    match compute_diff(&base, &candidate) {
        Err(DiffError::IdSetMismatch {
            missing_in_candidate,
            extra_in_candidate,
        }) => {
            assert_eq!(missing_in_candidate.iter().collect::<Vec<_>>(), vec!["d"]);
            assert!(extra_in_candidate.is_empty());
        }
        other => panic!("expected IdSetMismatch, got {other:?}"),
    }
}

#[test]
fn extra_id_in_candidate_is_explicit_error() {
    let base = base_report();
    let mut outcomes = vec![
        outcome("a", true, true, 3, 3),
        outcome("b", true, true, 2, 2),
        outcome("c", false, false, 2, 0),
        outcome("d", false, false, 2, 1),
    ];
    outcomes.push(outcome("e", true, true, 1, 1));
    let candidate = make_report(
        "smoke_100",
        "suite-sha",
        25_000,
        "engine-sha-b",
        HEAD_B,
        outcomes,
    );
    match compute_diff(&base, &candidate) {
        Err(DiffError::IdSetMismatch {
            missing_in_candidate,
            extra_in_candidate,
        }) => {
            assert!(missing_in_candidate.is_empty());
            assert_eq!(extra_in_candidate.iter().collect::<Vec<_>>(), vec!["e"]);
        }
        other => panic!("expected IdSetMismatch, got {other:?}"),
    }
}

#[test]
fn budget_mismatch_is_refused() {
    let base = base_report();
    let candidate = make_report(
        "smoke_100",
        "suite-sha",
        50_000,
        "engine-sha-b",
        HEAD_B,
        vec![
            outcome("a", true, true, 3, 3),
            outcome("b", true, true, 2, 2),
            outcome("c", false, false, 2, 0),
            outcome("d", false, false, 2, 1),
        ],
    );
    assert!(matches!(
        compute_diff(&base, &candidate),
        Err(DiffError::BudgetMismatch { .. })
    ));
}

#[test]
fn suite_name_mismatch_is_refused() {
    let base = base_report();
    let candidate = make_report(
        "dev_5500",
        "suite-sha",
        25_000,
        "engine-sha-b",
        HEAD_B,
        vec![
            outcome("a", true, true, 3, 3),
            outcome("b", true, true, 2, 2),
            outcome("c", false, false, 2, 0),
            outcome("d", false, false, 2, 1),
        ],
    );
    assert!(matches!(
        compute_diff(&base, &candidate),
        Err(DiffError::SuiteMismatch { .. })
    ));
}

#[test]
fn suite_content_identity_mismatch_is_refused() {
    let base = base_report();
    // Same suite name, same PuzzleIds, but a different suite content SHA.
    let candidate = make_report(
        "smoke_100",
        "different-suite-sha",
        25_000,
        "engine-sha-b",
        HEAD_B,
        vec![
            outcome("a", true, true, 3, 3),
            outcome("b", true, true, 2, 2),
            outcome("c", false, false, 2, 0),
            outcome("d", false, false, 2, 1),
        ],
    );
    assert!(matches!(
        compute_diff(&base, &candidate),
        Err(DiffError::SuiteIdentityMismatch { field, .. }) if field == "sha256"
    ));
}

#[test]
fn diff_output_includes_base_and_candidate_identities() {
    let json = diff_json(&base_report(), &candidate_report()).unwrap();
    assert_eq!(json["base"]["executable_sha256"], "engine-sha-a");
    assert_eq!(json["candidate"]["executable_sha256"], "engine-sha-b");
    assert_eq!(json["base"]["head"], HEAD_A);
    assert_eq!(json["candidate"]["head"], HEAD_B);
    assert_eq!(json["puzzle_count"], 4);
    assert_eq!(json["newly_solved"], serde_json::json!(["b"]));
    assert_eq!(json["regressed"], serde_json::json!(["d"]));

    let markdown = diff_markdown(&base_report(), &candidate_report()).unwrap();
    assert!(markdown.contains("engine-sha-a"));
    assert!(markdown.contains("engine-sha-b"));
    assert!(markdown.contains(HEAD_A));
    assert!(markdown.contains(HEAD_B));
    assert!(markdown.contains("## Newly solved (1)"));
    assert!(markdown.contains("## Regressed (1)"));
}

#[test]
fn legacy_diff_computes_full_solve_but_not_unrecorded_fields() {
    let base = decode_report(&legacy_json(r#"{"a": false, "b": true}"#, "{}")).unwrap();
    let candidate = decode_report(&legacy_json(r#"{"a": true, "b": true}"#, "{}")).unwrap();
    let diff = compute_diff(&base, &candidate).unwrap();
    assert_eq!(diff.newly_solved.iter().collect::<Vec<_>>(), vec!["a"]);
    assert!(diff.regressed.is_empty());
    // Legacy recorded no first_correct/correct data, so those transitions are
    // not fabricated.
    assert!(diff.first_move_gained.is_empty());
    assert!(diff.first_move_lost.is_empty());
    assert!(diff.move_gained.is_empty());
    assert!(diff.move_lost.is_empty());
    // F3: headline deltas come from the per-ID records. Legacy lacks
    // first_correct/correct, so those deltas are explicitly unavailable (None)
    // rather than read from the unvalidated summary; full_solve (always
    // recorded) is computed from records: base 1/2=0.5, candidate 2/2=1.0.
    assert_eq!(diff.first_move_delta_pp, None);
    assert_eq!(diff.move_delta_pp, None);
    assert_eq!(diff.full_solve_delta_pp, 50.0);
}

/// F3 regression: compute_diff must derive headline deltas from the per-ID
/// records, so a tampered in-memory `summary` cannot skew the accepted deltas.
#[test]
fn diff_headline_deltas_ignore_tampered_summary() {
    let mut base = make_report(
        "smoke_100",
        "suite-sha",
        25_000,
        "engine-sha-a",
        HEAD_A,
        vec![
            outcome("a", true, true, 2, 2),
            outcome("b", false, false, 1, 0),
        ],
    );
    let candidate = make_report(
        "smoke_100",
        "suite-sha",
        25_000,
        "engine-sha-b",
        HEAD_B,
        vec![
            outcome("a", true, true, 2, 2),
            outcome("b", true, true, 2, 2),
        ],
    );
    // Records: base full_solve=1/2=0.5, first_move=1/2=0.5, move=(2+0)/(2+1)=2/3.
    // Candidate: full_solve=1.0, first_move=1.0, move=1.0.
    // Tamper the base STORED summary to claim perfect scores.
    base.summary.full_solve_acc = 1.0;
    base.summary.first_move_acc = 1.0;
    base.summary.move_acc = 1.0;
    let diff = compute_diff(&base, &candidate).unwrap();
    // Record-derived deltas ignore the tampered summary (which would give 0.0).
    assert_eq!(diff.base_full_solve_acc, 0.5);
    assert_eq!(diff.full_solve_delta_pp, 50.0);
    assert_eq!(diff.first_move_delta_pp, Some(50.0));
    let expected_move = (1.0 - (2.0_f64 / 3.0_f64)) * 100.0;
    assert!(
        (diff.move_delta_pp.unwrap() - expected_move).abs() < 1e-9,
        "move delta must come from records, not the tampered summary"
    );
}

#[test]
fn legacy_id_set_mismatch_is_refused() {
    let base = decode_report(&legacy_json(r#"{"a": false, "b": true}"#, "{}")).unwrap();
    let candidate = decode_report(&legacy_json(r#"{"a": true}"#, "{}")).unwrap();
    assert!(matches!(
        compute_diff(&base, &candidate),
        Err(DiffError::IdSetMismatch { .. })
    ));
}

#[test]
fn diagnostics_never_affect_semantic_parity_or_diff() {
    use bench::puzzle::PuzzleOutcome;
    fn with_diag(id: &str, full_solve: bool, worker: u32, wall_ms: u64, nps: u64) -> PuzzleOutcome {
        PuzzleOutcome {
            id: id.to_owned(),
            rating: 1500,
            themes: vec!["fork".to_owned()],
            first_correct: full_solve,
            full_solve,
            tested: 2,
            correct: if full_solve { 2 } else { 0 },
            nps_total: nps,
            nps_count: 1,
            error: None,
            worker: Some(worker),
            wall_ms,
        }
    }
    // Identical semantic outcomes, deliberately different worker/wall_ms/NPS.
    let base = make_report(
        "smoke_100",
        "suite-sha",
        25_000,
        "engine-sha-a",
        HEAD_A,
        vec![
            with_diag("a", true, 0, 5, 1000),
            with_diag("b", false, 1, 9, 2000),
        ],
    );
    let candidate = make_report(
        "smoke_100",
        "suite-sha",
        25_000,
        "engine-sha-b",
        HEAD_B,
        vec![
            with_diag("a", true, 1, 999, 12_345),
            with_diag("b", false, 0, 1, 777),
        ],
    );
    // Canonical parity hash depends only on the Boolean full_solve map.
    assert_eq!(
        base.canonical_puzzle_results_sha256(),
        candidate.canonical_puzzle_results_sha256()
    );
    // Semantic projections match despite different diagnostics.
    for id in ["a", "b"] {
        assert_eq!(
            base.puzzles[id].semantic(),
            candidate.puzzles[id].semantic()
        );
        assert_ne!(base.puzzles[id].worker, candidate.puzzles[id].worker);
        assert_ne!(base.puzzles[id].wall_ms, candidate.puzzles[id].wall_ms);
    }
    // Diff computes no transitions: diagnostics are ignored.
    let diff = compute_diff(&base, &candidate).unwrap();
    assert!(diff.newly_solved.is_empty() && diff.regressed.is_empty());
    assert!(diff.first_move_gained.is_empty() && diff.first_move_lost.is_empty());
    assert!(diff.move_gained.is_empty() && diff.move_lost.is_empty());
}

/// Overflow regression (parent-verification-2): in-memory compute_diff must
/// return a structured DiffError::NumericOverflow, never panic.
#[test]
fn compute_diff_overflow_returns_structured_error() {
    let mut base = make_report(
        "smoke_100",
        "suite-sha",
        25_000,
        "engine-sha-a",
        HEAD_A,
        vec![
            outcome("a", true, true, 1, 1),
            outcome("b", false, false, 1, 0),
        ],
    );
    let candidate = make_report(
        "smoke_100",
        "suite-sha",
        25_000,
        "engine-sha-b",
        HEAD_B,
        vec![
            outcome("a", true, true, 1, 1),
            outcome("b", false, false, 1, 0),
        ],
    );
    for id in ["a", "b"] {
        base.puzzles.get_mut(id).unwrap().tested = Some(u64::MAX);
    }
    assert!(matches!(
        compute_diff(&base, &candidate),
        Err(DiffError::NumericOverflow { field }) if field == "tested"
    ));
}

#[test]
fn record_metrics_single_u64_max_boundary_ok() {
    // Boundary: one record at u64::MAX sums to exactly u64::MAX (no overflow).
    let mut report = make_report(
        "smoke_100",
        "suite-sha",
        25_000,
        "engine-sha-a",
        HEAD_A,
        vec![outcome("a", true, true, 1, 1)],
    );
    let record = report.puzzles.get_mut("a").unwrap();
    record.tested = Some(u64::MAX);
    record.correct = Some(u64::MAX);
    assert!(
        report.record_metrics().is_ok(),
        "a single u64::MAX record must not overflow"
    );
}

#[test]
fn record_metrics_exact_u64_max_sum_boundary_ok() {
    // Boundary: two records whose tested sum is exactly u64::MAX (no overflow).
    let mut report = make_report(
        "smoke_100",
        "suite-sha",
        25_000,
        "engine-sha-a",
        HEAD_A,
        vec![
            outcome("a", true, true, 1, 1),
            outcome("b", true, true, 1, 1),
        ],
    );
    let half = u64::MAX / 2;
    report.puzzles.get_mut("a").unwrap().tested = Some(half);
    report.puzzles.get_mut("b").unwrap().tested = Some(u64::MAX - half);
    assert!(
        report.record_metrics().is_ok(),
        "an exact u64::MAX sum must not overflow"
    );
}

#[test]
fn record_metrics_one_past_u64_max_overflows() {
    // tested sums to u64::MAX + 1: structured overflow error, no panic.
    let mut report = make_report(
        "smoke_100",
        "suite-sha",
        25_000,
        "engine-sha-a",
        HEAD_A,
        vec![
            outcome("a", true, true, 1, 1),
            outcome("b", true, true, 1, 1),
        ],
    );
    report.puzzles.get_mut("a").unwrap().tested = Some(u64::MAX);
    report.puzzles.get_mut("b").unwrap().tested = Some(1);
    assert!(matches!(
        report.record_metrics(),
        Err(bench::report::NumericOverflow { field: "tested" })
    ));
}

#[test]
fn report_new_overflow_returns_structured_error() {
    // Report::new must not retain an unchecked pre-computation path: huge
    // run-path counters overflow the aggregate and return a structured error.
    use bench::report::{Budget, Report, ReportContext};
    let ids: std::collections::BTreeSet<String> =
        ["a".to_owned(), "b".to_owned()].into_iter().collect();
    let context = ReportContext {
        engine_name: "T".to_owned(),
        engine_identity: common::engine("T", "sha"),
        harness_identity: common::harness(HEAD_A),
        suite_identity: common::suite("smoke_100", "suite-sha", &ids),
        suite: "smoke_100".to_owned(),
        budget: Budget {
            kind: "nodes".to_owned(),
            value: 1,
        },
        worker_count: 1,
        workers: vec![],
        total_wall_ms: 0,
    };
    let huge = |id: &str| bench::puzzle::PuzzleOutcome {
        id: id.to_owned(),
        rating: 1500,
        themes: vec!["fork".to_owned()],
        first_correct: true,
        full_solve: true,
        tested: usize::MAX,
        correct: 0,
        nps_total: 0,
        nps_count: 0,
        error: None,
        worker: Some(0),
        wall_ms: 0,
    };
    let result = Report::new(context, vec![huge("a"), huge("b")]);
    assert!(matches!(
        result,
        Err(bench::report::ReportError::NumericOverflow(
            bench::report::NumericOverflow { field: "tested" }
        ))
    ));
}

#[test]
fn report_new_returns_err_on_duplicate_ids() {
    use bench::report::{Budget, Report, ReportContext};
    let ids: std::collections::BTreeSet<String> = ["a".to_owned()].into_iter().collect();
    let context = ReportContext {
        engine_name: "T".to_owned(),
        engine_identity: common::engine("T", "sha"),
        harness_identity: common::harness(HEAD_A),
        suite_identity: common::suite("smoke_100", "suite-sha", &ids),
        suite: "smoke_100".to_owned(),
        budget: Budget {
            kind: "nodes".to_owned(),
            value: 1,
        },
        worker_count: 1,
        workers: vec![],
        total_wall_ms: 0,
    };
    let result = Report::new(
        context,
        vec![
            outcome("a", true, true, 1, 1),
            outcome("a", false, false, 1, 0),
        ],
    );
    assert!(matches!(
        result,
        Err(bench::report::ReportError::DuplicatePuzzleId(id)) if id == "a"
    ));
}

//! Regression tests for the v2 run-path semantic invariants, the exact
//! summary-ratio equality (via `float_roundtrip`), and the finite [0, 1] ratio
//! range checks. Synthetic data only.

mod common;

use bench::puzzle::PuzzleOutcome;
use bench::report::Report;
use bench::schema::{SchemaError, decode_report};
use common::{TestDir, make_report, outcome};

/// Build a report from outcomes and return it as a JSON value for tampering.
fn report_value(outcomes: Vec<PuzzleOutcome>) -> serde_json::Value {
    let report = make_report(
        "smoke_100",
        "suite-sha",
        25_000,
        "engine-sha",
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        outcomes,
    );
    serde_json::to_value(&report).unwrap()
}

fn decode_value(value: &serde_json::Value) -> Result<Report, SchemaError> {
    decode_report(&serde_json::to_string(value).unwrap())
}

/// A valid two-record document: one full solve, one untouched puzzle.
fn valid_doc() -> serde_json::Value {
    report_value(vec![
        outcome("00008", true, true, 3, 3),
        outcome("00sHx", false, false, 1, 0),
    ])
}

fn decode_outcomes(outcomes: Vec<PuzzleOutcome>) -> Result<Report, SchemaError> {
    decode_value(&report_value(outcomes))
}

// ---------------------------------------------------------------------------
// Run-path semantic invariants: each proven violation is rejected, and valid
// controls are accepted. Invariants are proven from puzzle::run_puzzle_inner.
// ---------------------------------------------------------------------------

fn assert_invariant(outcomes: Vec<PuzzleOutcome>, expected: &str) {
    match decode_outcomes(outcomes) {
        Err(SchemaError::SemanticInvariant { invariant, .. }) => {
            assert_eq!(invariant, expected, "wrong invariant reported");
        }
        other => panic!("expected SemanticInvariant `{expected}`, got {other:?}"),
    }
}

#[test]
fn correct_greater_than_tested_rejected() {
    assert_invariant(vec![outcome("x", false, false, 1, 5)], "correct <= tested");
}

#[test]
fn full_solve_without_first_correct_rejected() {
    assert_invariant(
        vec![outcome("x", false, true, 2, 2)],
        "full_solve implies first_correct",
    );
}

#[test]
fn full_solve_with_zero_tested_rejected() {
    assert_invariant(
        vec![outcome("x", true, true, 0, 0)],
        "full_solve implies tested > 0",
    );
}

#[test]
fn full_solve_with_zero_correct_rejected() {
    assert_invariant(
        vec![outcome("x", true, true, 2, 0)],
        "full_solve implies correct > 0",
    );
}

#[test]
fn full_solve_with_correct_ne_tested_rejected() {
    assert_invariant(
        vec![outcome("x", true, true, 3, 2)],
        "full_solve implies correct == tested",
    );
}

#[test]
fn first_correct_with_zero_tested_rejected() {
    assert_invariant(
        vec![outcome("x", true, false, 0, 0)],
        "first_correct implies tested > 0",
    );
}

#[test]
fn first_correct_with_zero_correct_rejected() {
    assert_invariant(
        vec![outcome("x", true, false, 2, 0)],
        "first_correct implies correct > 0",
    );
}

#[test]
fn valid_full_solve_accepted() {
    // full_solve with first_correct and correct == tested > 0.
    assert!(decode_outcomes(vec![outcome("x", true, true, 3, 3)]).is_ok());
}

#[test]
fn valid_partial_first_correct_accepted() {
    // first_correct without full_solve and 0 < correct < tested.
    assert!(decode_outcomes(vec![outcome("x", true, false, 3, 2)]).is_ok());
}

#[test]
fn valid_untouched_accepted() {
    // No first_correct, no full_solve, correct == 0 <= tested.
    assert!(decode_outcomes(vec![outcome("x", false, false, 1, 0)]).is_ok());
}

// ---------------------------------------------------------------------------
// Summary-ratio finite [0, 1] range checks (records stay valid; only the
// stored summary ratio is tampered).
// ---------------------------------------------------------------------------

fn assert_ratio_out_of_range(field: &str, value: f64) {
    let mut doc = valid_doc();
    doc["summary"][field] = serde_json::Value::from(value);
    match decode_value(&doc) {
        Err(SchemaError::SummaryRatioOutOfRange { field: f }) => {
            assert_eq!(f, field, "wrong field reported");
        }
        other => panic!("expected SummaryRatioOutOfRange for {field}, got {other:?}"),
    }
}

#[test]
fn negative_summary_ratio_rejected() {
    assert_ratio_out_of_range("full_solve_acc", -0.5);
}

#[test]
fn summary_ratio_above_one_rejected() {
    assert_ratio_out_of_range("full_solve_acc", 1.5);
}

#[test]
fn semantic_tamper_ratio_value_rejected_on_valid_records() {
    // The exact out-of-range value from the parent's semantic-tamper probe,
    // but on otherwise-valid records so the range check (not an invariant)
    // is what fires.
    assert_ratio_out_of_range("full_solve_acc", 1.0000000005);
}

// ---------------------------------------------------------------------------
// Exact summary-ratio equality: even a tiny nonzero tamper is rejected (the
// old 1e-9 tolerance would have accepted a 5e-10 change).
// ---------------------------------------------------------------------------

#[test]
fn small_nonzero_summary_tamper_rejected_by_exact_equality() {
    let mut doc = valid_doc();
    // valid full_solve_acc is 0.5; nudge it by 5e-10 (within the old 1e-9
    // tolerance, so this proves exact equality is now enforced).
    doc["summary"]["full_solve_acc"] = serde_json::Value::from(0.5000000005);
    match decode_value(&doc) {
        Err(SchemaError::SummaryMismatch { field }) => {
            assert_eq!(field, "full_solve_acc");
        }
        other => panic!("expected SummaryMismatch, got {other:?}"),
    }
}

#[test]
fn untampered_valid_doc_accepted() {
    assert!(decode_value(&valid_doc()).is_ok());
}

// ---------------------------------------------------------------------------
// A valid non-trivial ratio that drifts 1 ULP under serde_json's default
// parsing must round-trip and validate exactly with `float_roundtrip` enabled.
// This is a canary: without the feature, exact equality would false-positive.
// ---------------------------------------------------------------------------

#[test]
fn valid_one_eleventh_ratio_roundtrips_and_validates_exactly() {
    // 11 puzzles, exactly one full solve => full_solve_acc = 1/11 (a ratio
    // measured to drift 1 ULP under default serde_json parsing).
    let mut outcomes = vec![outcome("p00", true, true, 2, 2)];
    for i in 1..11 {
        outcomes.push(outcome(&format!("p{i:02}"), false, false, 1, 0));
    }
    let report = make_report(
        "smoke_100",
        "suite-sha",
        25_000,
        "engine-sha",
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        outcomes,
    );
    assert_eq!(report.summary.full_solve_acc, 1.0 / 11.0);
    let text = serde_json::to_string_pretty(&report).unwrap();
    let decoded = decode_report(&text).expect("1/11 ratio must validate exactly");
    assert_eq!(decoded.summary.full_solve_acc, 1.0 / 11.0);
}

// ---------------------------------------------------------------------------
// The parent's semantic-tamper input, reconstructed fully self-contained (no
// machine-local or results/ path): valid_doc() with 00sHx marked full_solve
// (and its puzzle_results projection) while first_correct=false, tested=1,
// correct=0, plus an out-of-range summary ratio. Both the decode rejection and
// the CLI exit-1 are asserted on the semantic-invariant error so that a
// missing-file I/O error cannot satisfy them.
// ---------------------------------------------------------------------------

/// Build the parent's semantic-tamper input from the synthetic valid_doc().
fn semantic_tamper_doc() -> serde_json::Value {
    let mut doc = valid_doc();
    doc["puzzles"]["00sHx"]["full_solve"] = serde_json::Value::from(true);
    doc["puzzle_results"]["00sHx"] = serde_json::Value::from(true);
    doc["summary"]["full_solve_acc"] = serde_json::Value::from(1.0000000005);
    doc
}

#[test]
fn parent_semantic_tamper_input_rejected_at_decode() {
    let text = serde_json::to_string(&semantic_tamper_doc()).unwrap();
    match decode_report(&text) {
        Err(SchemaError::SemanticInvariant { invariant, .. }) => {
            assert_eq!(invariant, "full_solve implies first_correct");
        }
        other => panic!("expected SemanticInvariant, got {other:?}"),
    }
}

#[test]
fn parent_semantic_tamper_cli_exits_1_no_success_diff() {
    // Write the self-contained input to a test-owned temporary file (removed
    // on drop) so the CLI reads a real file with no machine-local path.
    let dir = TestDir::new("semantic-tamper");
    let path = dir.path().join("semantic-tamper.json");
    std::fs::write(
        &path,
        serde_json::to_string_pretty(&semantic_tamper_doc()).unwrap(),
    )
    .unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_bench"))
        .arg("diff")
        .arg("--base")
        .arg(&path)
        .arg("--candidate")
        .arg(&path)
        .output()
        .expect("run bench diff");
    assert_eq!(
        output.status.code(),
        Some(1),
        "semantic-tamper diff must exit 1; stdout={}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert!(
        output.stdout.is_empty(),
        "no success diff may be printed on rejection"
    );
    // Assert the semantic-invariant error specifically, so a missing-file I/O
    // error (which also exits 1 with empty stdout) cannot satisfy this test.
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("run-path semantic invariant")
            && stderr.contains("full_solve implies first_correct"),
        "expected the semantic-invariant error, got stderr={stderr}"
    );
}

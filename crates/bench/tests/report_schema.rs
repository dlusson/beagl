#![cfg(unix)]

mod common;

use bench::identity::REPORT_SCHEMA;
use bench::report::Report;
use bench::schema::{SchemaError, SchemaKind, decode_report, detect_schema_kind};
use common::{legacy_json, make_report, outcome};

fn valid_report_json() -> String {
    let report = make_report(
        "smoke_100",
        "suite-sha-a",
        25_000,
        "engine-sha-a",
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        vec![
            outcome("00008", true, true, 3, 3),
            outcome("00sHx", false, false, 1, 0),
        ],
    );
    serde_json::to_string_pretty(&report).unwrap()
}

#[test]
fn v2_roundtrip_is_byte_stable() {
    let text = valid_report_json();
    let decoded = decode_report(&text).expect("v2 decodes");
    assert_eq!(decoded.schema, REPORT_SCHEMA);
    assert_eq!(decoded.schema_version, 2);
    let reencoded = serde_json::to_string_pretty(&decoded).unwrap();
    assert_eq!(text, reencoded, "v2 roundtrip must be byte-stable");
}

#[test]
fn v2_preserves_semantic_and_diagnostic_fields() {
    let text = valid_report_json();
    let decoded = decode_report(&text).unwrap();
    let solved = &decoded.puzzles["00008"];
    assert_eq!(solved.first_correct, Some(true));
    assert!(solved.full_solve);
    assert_eq!(solved.tested, Some(3));
    assert_eq!(solved.correct, Some(3));
    // Diagnostics are present but separate from the semantic projection.
    assert_eq!(solved.worker, Some(0));
    assert_eq!(solved.nps_total, Some(1000));
    assert!(solved.semantic().full_solve);
    assert!(decoded.puzzle_results["00008"]);
    assert!(!decoded.puzzle_results["00sHx"]);
}

#[test]
fn legacy_report_decodes_with_full_solve_parity() {
    let text = legacy_json(r#"{"00008": true, "00sHx": false, "zzz": true}"#, "{}");
    assert_eq!(detect_schema_kind(&text).unwrap(), SchemaKind::Legacy);
    let report = decode_report(&text).expect("legacy decodes");
    assert_eq!(report.schema_version, 1);
    assert_eq!(report.engine_name, "Beagl");
    assert_eq!(report.git_sha, "65da4b7");
    // Legacy recorded only full_solve; richer semantic fields stay None.
    assert!(report.puzzles["00008"].full_solve);
    assert_eq!(report.puzzles["00008"].first_correct, None);
    assert_eq!(report.puzzles["00008"].tested, None);
    assert!(!report.puzzles["00sHx"].full_solve);
    assert!(!report.harness_identity.git.available);
    assert!(!report.engine_identity.available);
    // Exact per-PuzzleId parity hash matches the historical CPython canonical form.
    assert_eq!(
        report.canonical_puzzle_results_sha256(),
        "ad41eeb6600fb2a0ed50d7d80c189dac3862262785e2176edc375626e83f86f6"
    );
}

#[test]
fn legacy_errors_are_preserved_as_structured() {
    let text = legacy_json(
        r#"{"00008": false}"#,
        r#"{"00008": "engine returned no bestmove"}"#,
    );
    let report = decode_report(&text).unwrap();
    let error = report.puzzles["00008"].error.as_ref().unwrap();
    assert_eq!(error.message, "engine returned no bestmove");
    assert_eq!(report.errors["00008"], "engine returned no bestmove");
}

#[test]
fn duplicate_top_level_field_fails() {
    let text = r#"{"schema": "beagl-puzzle-report", "schema_version": 2, "schema_version": 2}"#;
    assert!(matches!(
        decode_report(text),
        Err(SchemaError::DuplicateOrMalformed(_))
    ));
}

#[test]
fn duplicate_nested_field_fails() {
    let text = r#"{"budget": {"type": "nodes", "type": "nodes", "value": 1}}"#;
    assert!(matches!(
        decode_report(text),
        Err(SchemaError::DuplicateOrMalformed(_))
    ));
}

#[test]
fn duplicate_puzzle_id_fails() {
    let text = r#"{"puzzles": {"00008": {"full_solve": true}, "00008": {"full_solve": false}}}"#;
    assert!(matches!(
        decode_report(text),
        Err(SchemaError::DuplicateOrMalformed(_))
    ));
}

#[test]
fn unknown_top_level_field_fails() {
    let mut value: serde_json::Value = serde_json::from_str(&valid_report_json()).unwrap();
    value["bogus_field"] = serde_json::Value::from(1);
    let text = serde_json::to_string(&value).unwrap();
    assert!(matches!(decode_report(&text), Err(SchemaError::Decode(_))));
}

#[test]
fn missing_required_semantic_field_fails() {
    let mut value: serde_json::Value = serde_json::from_str(&valid_report_json()).unwrap();
    value["puzzles"]["00008"]["first_correct"] = serde_json::Value::Null;
    let text = serde_json::to_string(&value).unwrap();
    assert!(matches!(
        decode_report(&text),
        Err(SchemaError::MissingOutcomeField(id)) if id == "00008"
    ));
}

#[test]
fn inconsistent_puzzle_results_projection_fails() {
    let mut value: serde_json::Value = serde_json::from_str(&valid_report_json()).unwrap();
    // puzzles["00008"].full_solve is true; flip the Boolean projection to false.
    value["puzzle_results"]["00008"] = serde_json::Value::from(false);
    let text = serde_json::to_string(&value).unwrap();
    assert!(matches!(
        decode_report(&text),
        Err(SchemaError::InconsistentProjection(id)) if id == "00008"
    ));
}

#[test]
fn puzzle_results_id_set_mismatch_fails() {
    let mut value: serde_json::Value = serde_json::from_str(&valid_report_json()).unwrap();
    // Remove a puzzle from the rich map but leave it in puzzle_results.
    value["puzzles"].as_object_mut().unwrap().remove("00sHx");
    let text = serde_json::to_string(&value).unwrap();
    assert!(matches!(
        decode_report(&text),
        Err(SchemaError::IdSetMismatch { .. })
    ));
}

#[test]
fn errors_referencing_unknown_id_fails() {
    let mut value: serde_json::Value = serde_json::from_str(&valid_report_json()).unwrap();
    value["errors"]["ghost"] = serde_json::Value::from("boom");
    let text = serde_json::to_string(&value).unwrap();
    assert!(matches!(
        decode_report(&text),
        Err(SchemaError::UnknownId(id)) if id == "ghost"
    ));
}

#[test]
fn dropped_failure_fails() {
    // Build a report whose puzzle carries a structured error, then remove the
    // corresponding legacy errors entry: the failure would be dropped.
    let mut errored = outcome("00008", false, false, 1, 0);
    errored.error = Some(bench::error::StructuredError::new(
        bench::error::ErrorKind::UciProtocol,
        bench::error::ErrorStage::ReadBestMove,
        "engine returned no bestmove",
    ));
    let report = make_report(
        "smoke_100",
        "suite-sha-a",
        25_000,
        "engine-sha-a",
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        vec![errored],
    );
    let mut value = serde_json::to_value(&report).unwrap();
    value["errors"].as_object_mut().unwrap().remove("00008");
    let text = serde_json::to_string(&value).unwrap();
    assert!(matches!(
        decode_report(&text),
        Err(SchemaError::DroppedFailure(id)) if id == "00008"
    ));
}

#[test]
fn unsupported_schema_version_fails() {
    let mut value: serde_json::Value = serde_json::from_str(&valid_report_json()).unwrap();
    value["schema_version"] = serde_json::Value::from(3);
    let text = serde_json::to_string(&value).unwrap();
    assert!(matches!(
        decode_report(&text),
        Err(SchemaError::UnsupportedVersion(3))
    ));
}

#[test]
fn unknown_schema_name_fails() {
    let mut value: serde_json::Value = serde_json::from_str(&valid_report_json()).unwrap();
    value["schema"] = serde_json::Value::from("other-schema");
    let text = serde_json::to_string(&value).unwrap();
    assert!(matches!(
        decode_report(&text),
        Err(SchemaError::UnknownSchema(name)) if name == "other-schema"
    ));
}

#[test]
fn malformed_json_fails() {
    assert!(matches!(
        decode_report("{not json"),
        Err(SchemaError::DuplicateOrMalformed(_))
    ));
}

// F2 regression: the strict decoders must reject any trailing non-whitespace
// data after the JSON document (the historical consumer's json.loads does).

#[test]
fn v2_trailing_garbage_fails() {
    let text = format!("{}\nTRAILING-GARBAGE", valid_report_json());
    assert!(matches!(
        decode_report(&text),
        Err(SchemaError::DuplicateOrMalformed(_))
    ));
    assert!(matches!(
        detect_schema_kind(&text),
        Err(SchemaError::DuplicateOrMalformed(_))
    ));
}

#[test]
fn v2_second_document_fails() {
    let valid = valid_report_json();
    let text = format!("{valid}\n{valid}");
    assert!(matches!(
        decode_report(&text),
        Err(SchemaError::DuplicateOrMalformed(_))
    ));
}

#[test]
fn v2_trailing_whitespace_still_accepted() {
    let text = format!("{}\n  \n\t\n", valid_report_json());
    assert!(
        decode_report(&text).is_ok(),
        "trailing whitespace is allowed"
    );
}

#[test]
fn legacy_trailing_garbage_fails() {
    let text = format!("{}\nTRAILING-GARBAGE", legacy_json(r#"{"a": true}"#, "{}"));
    assert!(matches!(
        decode_report(&text),
        Err(SchemaError::DuplicateOrMalformed(_))
    ));
    assert!(matches!(
        detect_schema_kind(&text),
        Err(SchemaError::DuplicateOrMalformed(_))
    ));
}

#[test]
fn legacy_second_document_fails() {
    let valid = legacy_json(r#"{"a": true}"#, "{}");
    let text = format!("{valid}\n{valid}");
    assert!(matches!(
        decode_report(&text),
        Err(SchemaError::DuplicateOrMalformed(_))
    ));
}

#[test]
fn legacy_trailing_whitespace_still_accepted() {
    let text = format!("{}\n\n", legacy_json(r#"{"a": true}"#, "{}"));
    assert!(
        decode_report(&text).is_ok(),
        "trailing whitespace is allowed"
    );
}

/// F2 CLI-level fail-closed: `bench diff` must exit non-zero (not silently
/// accept) when a candidate report has trailing garbage after the document.
#[test]
fn cli_diff_rejects_trailing_garbage_fail_closed() {
    let dir = common::TestDir::new("cli-trailing");
    let base = dir.path().join("base.json");
    let candidate = dir.path().join("candidate.json");
    let valid = valid_report_json();
    std::fs::write(&base, &valid).unwrap();
    std::fs::write(&candidate, format!("{valid}\nTRAILING-GARBAGE")).unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_bench"))
        .arg("diff")
        .arg("--base")
        .arg(&base)
        .arg("--candidate")
        .arg(&candidate)
        .output()
        .expect("run bench binary");
    assert_eq!(
        output.status.code(),
        Some(1),
        "trailing garbage must fail closed at the CLI, got {:?}",
        output.status
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("bench error"),
        "expected a clean error message, got: {stderr}"
    );
}

// F3 regression: a tampered `summary` projection must fail closed at decode,
// because the derivable summary metrics are recomputed from the per-ID records.

#[test]
fn summary_tamper_rejected_at_decode() {
    let mut value: serde_json::Value = serde_json::from_str(&valid_report_json()).unwrap();
    // Records encode full_solve_acc = 0.5 and total_puzzles = 2; tamper both.
    value["summary"]["full_solve_acc"] = serde_json::Value::from(1.0);
    value["summary"]["total_puzzles"] = serde_json::Value::from(999);
    let text = serde_json::to_string(&value).unwrap();
    assert!(
        matches!(
            decode_report(&text),
            Err(SchemaError::SummaryMismatch { .. })
        ),
        "tampered summary must be rejected"
    );
}

#[test]
fn summary_tamper_avg_nps_rejected_at_decode() {
    let mut value: serde_json::Value = serde_json::from_str(&valid_report_json()).unwrap();
    value["summary"]["avg_nps"] = serde_json::Value::from(999_999_u64);
    let text = serde_json::to_string(&value).unwrap();
    assert!(matches!(
        decode_report(&text),
        Err(SchemaError::SummaryMismatch { field }) if field == "avg_nps"
    ));
}

#[test]
fn summary_tamper_first_move_acc_rejected_at_decode() {
    let mut value: serde_json::Value = serde_json::from_str(&valid_report_json()).unwrap();
    value["summary"]["first_move_acc"] = serde_json::Value::from(0.0);
    let text = serde_json::to_string(&value).unwrap();
    assert!(matches!(
        decode_report(&text),
        Err(SchemaError::SummaryMismatch { field }) if field == "first_move_acc"
    ));
}

#[test]
fn untampered_summary_still_accepted() {
    // Guard against false positives: an unmodified, internally-consistent
    // report must still pass the new summary validation.
    assert!(decode_report(&valid_report_json()).is_ok());
}

// Overflow regression (parent-verification-2): untrusted report counters must
// fail closed with a structured error, never panic/wrap/saturate/truncate.

/// Build a valid two-record v2 document with `field` set to `value` on both records.
fn doc_with_counter(field: &str, value: u64) -> String {
    let mut doc: serde_json::Value = serde_json::from_str(&valid_report_json()).unwrap();
    for id in ["00008", "00sHx"] {
        doc["puzzles"][id][field] = serde_json::Value::from(value);
    }
    serde_json::to_string(&doc).unwrap()
}

#[test]
fn overflow_tested_rejected_at_decode() {
    assert!(matches!(
        decode_report(&doc_with_counter("tested", u64::MAX)),
        Err(SchemaError::NumericOverflow { field }) if field == "tested"
    ));
}

#[test]
fn overflow_correct_rejected_at_decode() {
    // tested stays small (3+1) so the tested sum does not overflow first.
    assert!(matches!(
        decode_report(&doc_with_counter("correct", u64::MAX)),
        Err(SchemaError::NumericOverflow { field }) if field == "correct"
    ));
}

#[test]
fn overflow_nps_total_rejected_at_decode() {
    // tested/correct stay small so the move_acc sums do not overflow first.
    assert!(matches!(
        decode_report(&doc_with_counter("nps_total", u64::MAX)),
        Err(SchemaError::NumericOverflow { field }) if field == "nps_total"
    ));
}

#[test]
fn overflow_nps_count_rejected_at_decode() {
    assert!(matches!(
        decode_report(&doc_with_counter("nps_count", u64::MAX)),
        Err(SchemaError::NumericOverflow { field }) if field == "nps_count"
    ));
}

#[test]
fn overflow_multiple_records_at_u64_max_rejected() {
    // Parent's exact scenario: tested/correct/nps_count = u64::MAX on each of
    // two records. The first aggregate computed (tested) overflows.
    let mut doc: serde_json::Value = serde_json::from_str(&valid_report_json()).unwrap();
    for id in ["00008", "00sHx"] {
        for field in ["tested", "correct", "nps_count"] {
            doc["puzzles"][id][field] = serde_json::Value::from(u64::MAX);
        }
    }
    let text = serde_json::to_string(&doc).unwrap();
    assert!(matches!(
        decode_report(&text),
        Err(SchemaError::NumericOverflow { .. })
    ));
}

#[test]
fn large_valid_counters_accepted_no_false_positive() {
    // Large but non-overflowing counters with a consistent summary must pass.
    let outcomes = vec![
        large_outcome("big1", 1_000_000_000, 999_999_999, 5_000_000, 2),
        large_outcome("big2", 2_000_000_000, 1_999_999_999, 6_000_000, 3),
    ];
    let report = make_report(
        "smoke_100",
        "suite-sha",
        25_000,
        "engine-sha-a",
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        outcomes,
    );
    let text = serde_json::to_string(&report).unwrap();
    assert!(
        decode_report(&text).is_ok(),
        "large valid counters must not be rejected"
    );
}

/// A run-path outcome with explicit large counters (usize fields, as produced
/// by the runner). The counters are semantically valid per the run-path
/// invariants: `first_correct=true` with `full_solve=false` and
/// `0 < correct <= tested` (callers pass `correct = tested - 1`), so
/// `correct <= tested` and `first_correct` implies positive tested/correct
/// hold, and no `full_solve` invariant applies. The resulting `move_acc` is a
/// non-trivial ratio that drifts 1 ULP under serde_json's default parsing, so
/// this also acts as a canary that `float_roundtrip` keeps it bit-exact.
fn large_outcome(
    id: &str,
    tested: u64,
    correct: u64,
    nps_total: u64,
    nps_count: u64,
) -> bench::puzzle::PuzzleOutcome {
    bench::puzzle::PuzzleOutcome {
        id: id.to_owned(),
        rating: 1500,
        themes: vec!["fork".to_owned()],
        first_correct: true,
        full_solve: false,
        tested: tested as usize,
        correct: correct as usize,
        nps_total,
        nps_count: nps_count as usize,
        error: None,
        worker: Some(0),
        wall_ms: 1,
    }
}

/// CLI-level: the actual `bench diff` binary must exit 1 with a clean error
/// (no panic) on an overflowing report — the parent's reproduced blocker.
#[test]
fn cli_diff_overflow_exits_1_no_panic() {
    let dir = common::TestDir::new("cli-overflow");
    let base = dir.path().join("base.json");
    let candidate = dir.path().join("candidate.json");
    let overflow_doc = doc_with_counter("tested", u64::MAX);
    std::fs::write(&base, &overflow_doc).unwrap();
    std::fs::write(&candidate, &overflow_doc).unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_bench"))
        .arg("diff")
        .arg("--base")
        .arg(&base)
        .arg("--candidate")
        .arg(&candidate)
        .output()
        .expect("run bench binary");
    assert_eq!(
        output.status.code(),
        Some(1),
        "overflow must exit 1, got {:?}",
        output.status
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("numeric overflow"), "clean error: {stderr}");
    assert!(!stderr.contains("panicked"), "must not panic: {stderr}");
}

#[test]
fn read_json_detects_versioned_report_from_disk() {
    let dir = common::TestDir::new("schema");
    let path = dir.path().join("report.json");
    std::fs::write(&path, valid_report_json()).unwrap();
    let report = Report::read_json(&path).unwrap();
    assert_eq!(report.schema_version, 2);
    assert_eq!(report.puzzles.len(), 2);
}

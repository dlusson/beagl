//! Versioned report schema decoding.
//!
//! Two explicitly separated decode paths exist:
//!
//! * **Schema v2 (strict):** [`REPORT_SCHEMA`] with `schema_version == 2`.
//!   Decoding fails on duplicate JSON fields, unknown fields, duplicate/unknown
//!   PuzzleIds, missing outcome fields, trailing non-whitespace data, numeric
//!   overflow, run-path counter invariants (e.g. `correct <= tested`),
//!   out-of-range summary ratios, and inconsistency between the per-ID records
//!   and the cross-validated projections: `puzzle_results`, `errors`, and the
//!   derivable `summary` metrics (exact equality). (`by_bracket`, `by_theme`,
//!   `worker_count`, `summary.total_wall_ms` are not derivable from
//!   [`PuzzleRecord`] and are not cross-validated; see the [`Report`] doc.)
//! * **Legacy (separately identified):** documents with no `schema_version`.
//!   Read through [`LegacyReport`] and converted into the internal [`Report`]
//!   with `None` for outcome fields legacy never recorded, preserving exact
//!   per-PuzzleId `full_solve` parity with historical evidence.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::Deserialize;
use serde_json::Value;

use crate::aggregate::run_path_invariant_violation;
use crate::error::StructuredError;
use crate::identity::{
    EngineIdentity, HarnessIdentity, REPORT_SCHEMA, REPORT_SCHEMA_VERSION, SuiteIdentity,
    id_set_digest,
};
use crate::report::{Bucket, Budget, PuzzleRecord, Report, Summary};

mod json;
use json::{JsonNode, node_to_value};

#[derive(Debug)]
pub enum SchemaError {
    DuplicateOrMalformed(String),
    NotAnObject,
    BadSchemaVersion,
    UnknownSchema(String),
    UnsupportedVersion(u64),
    Decode(String),
    MissingOutcomeField(String),
    IdSetMismatch {
        missing: Vec<String>,
        extra: Vec<String>,
    },
    UnknownId(String),
    InconsistentProjection(String),
    DroppedFailure(String),
    SummaryMismatch {
        field: String,
    },
    NumericOverflow {
        field: String,
    },
    /// A per-record counter combination that the trusted run path
    /// (`puzzle::run_puzzle_inner`) proves can never occur.
    SemanticInvariant {
        id: String,
        invariant: &'static str,
    },
    /// A stored summary accuracy ratio that is not finite or lies outside
    /// `[0, 1]`.
    SummaryRatioOutOfRange {
        field: String,
    },
}

impl fmt::Display for SchemaError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicateOrMalformed(message) => {
                write!(
                    formatter,
                    "duplicate JSON field or malformed JSON: {message}"
                )
            }
            Self::NotAnObject => write!(formatter, "report root is not a JSON object"),
            Self::BadSchemaVersion => write!(formatter, "schema_version is not an integer"),
            Self::UnknownSchema(name) => write!(formatter, "unknown report schema `{name}`"),
            Self::UnsupportedVersion(version) => {
                write!(formatter, "unsupported schema_version {version}")
            }
            Self::Decode(message) => write!(formatter, "report decode failed: {message}"),
            Self::MissingOutcomeField(id) => {
                write!(
                    formatter,
                    "puzzle {id} is missing a required semantic outcome field"
                )
            }
            Self::IdSetMismatch { missing, extra } => write!(
                formatter,
                "PuzzleId sets differ (missing={missing:?}, extra={extra:?})"
            ),
            Self::UnknownId(id) => write!(formatter, "report references unknown PuzzleId {id}"),
            Self::InconsistentProjection(id) => write!(
                formatter,
                "legacy projection for puzzle {id} disagrees with its rich record"
            ),
            Self::DroppedFailure(id) => {
                write!(
                    formatter,
                    "puzzle {id} has a structured error missing from the errors map"
                )
            }
            Self::SummaryMismatch { field } => write!(
                formatter,
                "summary field `{field}` disagrees with the per-ID records"
            ),
            Self::NumericOverflow { field } => {
                write!(formatter, "numeric overflow in aggregate `{field}`")
            }
            Self::SemanticInvariant { id, invariant } => write!(
                formatter,
                "puzzle {id} violates run-path semantic invariant: {invariant}"
            ),
            Self::SummaryRatioOutOfRange { field } => write!(
                formatter,
                "summary ratio `{field}` is not finite or lies outside [0, 1]"
            ),
        }
    }
}

impl std::error::Error for SchemaError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SchemaKind {
    V2,
    Legacy,
}

/// The legacy (pre-versioning) report shape, matching all historical
/// `smoke_results.json` evidence exactly.
#[derive(Debug, Deserialize)]
struct LegacyReport {
    engine_name: String,
    git_sha: String,
    timestamp_utc: String,
    suite: String,
    budget: Budget,
    summary: Summary,
    by_bracket: BTreeMap<String, Bucket>,
    by_theme: BTreeMap<String, Bucket>,
    puzzle_results: BTreeMap<String, bool>,
    #[serde(default)]
    errors: BTreeMap<String, String>,
}

impl From<LegacyReport> for Report {
    fn from(legacy: LegacyReport) -> Self {
        let ids: BTreeSet<String> = legacy.puzzle_results.keys().cloned().collect();
        let mut puzzles = BTreeMap::new();
        let mut errors = BTreeMap::new();
        for (id, full_solve) in &legacy.puzzle_results {
            let error = legacy
                .errors
                .get(id)
                .map(|message| StructuredError::from_legacy(message.clone()));
            if let Some(error) = &error {
                errors.insert(id.clone(), error.message.clone());
            }
            puzzles.insert(
                id.clone(),
                PuzzleRecord {
                    first_correct: None,
                    full_solve: *full_solve,
                    tested: None,
                    correct: None,
                    nps_total: None,
                    nps_count: None,
                    worker: None,
                    wall_ms: None,
                    error,
                },
            );
        }
        let suite_identity = SuiteIdentity {
            name: legacy.suite.clone(),
            sha256: String::new(),
            size: 0,
            puzzle_count: ids.len() as u64,
            id_set_digest: id_set_digest(&ids),
            available: false,
            error: "legacy report predates suite content identity".to_owned(),
        };
        Report {
            schema: REPORT_SCHEMA.to_owned(),
            schema_version: 1,
            engine_name: legacy.engine_name.clone(),
            git_sha: legacy.git_sha,
            timestamp_utc: legacy.timestamp_utc,
            suite: legacy.suite,
            budget: legacy.budget,
            summary: legacy.summary,
            by_bracket: legacy.by_bracket,
            by_theme: legacy.by_theme,
            puzzle_results: legacy.puzzle_results,
            errors,
            engine_identity: EngineIdentity::unavailable(
                &legacy.engine_name,
                "legacy report predates engine identity",
            ),
            harness_identity: HarnessIdentity::legacy(),
            suite_identity,
            worker_count: 0,
            workers: Vec::new(),
            puzzles,
        }
    }
}

fn detect_schema(value: &Value) -> Result<SchemaKind, SchemaError> {
    let object = value.as_object().ok_or(SchemaError::NotAnObject)?;
    let Some(version_value) = object.get("schema_version") else {
        return Ok(SchemaKind::Legacy);
    };
    let version = version_value
        .as_u64()
        .ok_or(SchemaError::BadSchemaVersion)?;
    let name = object
        .get("schema")
        .and_then(|schema| schema.as_str())
        .unwrap_or("");
    if name != REPORT_SCHEMA {
        return Err(SchemaError::UnknownSchema(name.to_owned()));
    }
    if version != u64::from(REPORT_SCHEMA_VERSION) {
        return Err(SchemaError::UnsupportedVersion(version));
    }
    Ok(SchemaKind::V2)
}

/// Strict validation applied only to schema v2 documents after decoding.
fn validate_v2(report: &Report) -> Result<(), SchemaError> {
    if report.schema != REPORT_SCHEMA || report.schema_version != REPORT_SCHEMA_VERSION {
        return Err(SchemaError::UnsupportedVersion(u64::from(
            report.schema_version,
        )));
    }
    // Numeric overflow is the most fundamental danger (it panics in debug and
    // wraps in release), so recompute aggregates with checked arithmetic BEFORE
    // semantic validation. This also keeps each aggregate overflow independently
    // reachable: the `correct <= tested` invariant would otherwise subsume a
    // `correct`-sum overflow under the `tested`-sum one.
    let metrics = report
        .record_metrics()
        .map_err(|overflow| SchemaError::NumericOverflow {
            field: overflow.field.to_owned(),
        })?;
    for (id, record) in &report.puzzles {
        let (Some(first_correct), Some(tested), Some(correct)) =
            (record.first_correct, record.tested, record.correct)
        else {
            return Err(SchemaError::MissingOutcomeField(id.clone()));
        };
        // Reject counter combinations the trusted run path proves impossible.
        if let Some(invariant) =
            run_path_invariant_violation(first_correct, record.full_solve, tested, correct)
        {
            return Err(SchemaError::SemanticInvariant {
                id: id.clone(),
                invariant,
            });
        }
    }
    let puzzle_ids: BTreeSet<&String> = report.puzzles.keys().collect();
    let result_ids: BTreeSet<&String> = report.puzzle_results.keys().collect();
    if puzzle_ids != result_ids {
        let missing: Vec<String> = puzzle_ids
            .difference(&result_ids)
            .map(|id| (*id).clone())
            .collect();
        let extra: Vec<String> = result_ids
            .difference(&puzzle_ids)
            .map(|id| (*id).clone())
            .collect();
        return Err(SchemaError::IdSetMismatch { missing, extra });
    }
    for (id, record) in &report.puzzles {
        if report.puzzle_results.get(id) != Some(&record.full_solve) {
            return Err(SchemaError::InconsistentProjection(id.clone()));
        }
    }
    for (id, message) in &report.errors {
        match report.puzzles.get(id) {
            None => return Err(SchemaError::UnknownId(id.clone())),
            Some(record) => {
                let expected = record.error.as_ref().map(|error| &error.message);
                if expected != Some(message) {
                    return Err(SchemaError::InconsistentProjection(id.clone()));
                }
            }
        }
    }
    for (id, record) in &report.puzzles {
        if let Some(error) = &record.error
            && report.errors.get(id) != Some(&error.message)
        {
            return Err(SchemaError::DroppedFailure(id.clone()));
        }
    }
    // Fail closed on a tampered `summary`: recompute derivable metrics from the
    // records and reject any mismatch (`by_bracket`/`by_theme`/`worker_count`/
    // `total_wall_ms` are not derivable and not checked). Comparison is EXACT:
    // integers round-trip exactly, and f64 ratios use exact equality because
    // `float_roundtrip` makes parsing correctly rounded so valid ratios
    // round-trip bit-exactly (default parsing drifts ~11% by 1 ULP; see
    // impl-3 f64-drift-probe). Each stored ratio must be finite and in [0, 1].
    // `compute_diff` independently never reads `summary`; `metrics` was
    // recomputed above (overflow checked before invariants).
    if metrics.total_puzzles != report.summary.total_puzzles {
        return Err(SchemaError::SummaryMismatch {
            field: "total_puzzles".to_owned(),
        });
    }
    if metrics.avg_nps != report.summary.avg_nps {
        return Err(SchemaError::SummaryMismatch {
            field: "avg_nps".to_owned(),
        });
    }
    let ratio_checks: [(&str, f64, Option<f64>); 3] = [
        (
            "full_solve_acc",
            report.summary.full_solve_acc,
            Some(metrics.full_solve_acc),
        ),
        (
            "first_move_acc",
            report.summary.first_move_acc,
            metrics.first_move_acc,
        ),
        ("move_acc", report.summary.move_acc, metrics.move_acc),
    ];
    for (field, stored, recomputed) in ratio_checks {
        // Explicit finite [0, 1] range check on the stored ratio.
        if !stored.is_finite() || !(0.0..=1.0).contains(&stored) {
            return Err(SchemaError::SummaryRatioOutOfRange {
                field: field.to_owned(),
            });
        }
        // Exact equality (bit-exact round-trip via float_roundtrip). `None` is
        // unreachable for v2 (MissingOutcomeField guarantees `Some`); treat it
        // as a mismatch defensively.
        let matches = recomputed.is_some_and(|value| stored == value);
        if !matches {
            return Err(SchemaError::SummaryMismatch {
                field: field.to_owned(),
            });
        }
    }
    Ok(())
}

/// Decode a report, auto-detecting the strict v2 or legacy path.
///
/// Fails closed on any trailing non-whitespace data after the JSON document
/// (appended garbage or a second document), matching the historical consumer's
/// `json.loads` behavior; trailing whitespace is still accepted.
pub fn decode_report(text: &str) -> Result<Report, SchemaError> {
    let mut deserializer = serde_json::Deserializer::from_str(text);
    let node = JsonNode::deserialize(&mut deserializer)
        .map_err(|error| SchemaError::DuplicateOrMalformed(error.to_string()))?;
    deserializer
        .end()
        .map_err(|error| SchemaError::DuplicateOrMalformed(error.to_string()))?;
    let value = node_to_value(node);
    match detect_schema(&value)? {
        SchemaKind::V2 => {
            let report: Report = serde_json::from_value(value)
                .map_err(|error| SchemaError::Decode(error.to_string()))?;
            validate_v2(&report)?;
            Ok(report)
        }
        SchemaKind::Legacy => {
            let legacy: LegacyReport = serde_json::from_value(value)
                .map_err(|error| SchemaError::Decode(error.to_string()))?;
            Ok(Report::from(legacy))
        }
    }
}

/// Detect the schema kind of a report document without full decoding.
///
/// Like [`decode_report`], rejects any trailing non-whitespace data.
pub fn detect_schema_kind(text: &str) -> Result<SchemaKind, SchemaError> {
    let mut deserializer = serde_json::Deserializer::from_str(text);
    let node = JsonNode::deserialize(&mut deserializer)
        .map_err(|error| SchemaError::DuplicateOrMalformed(error.to_string()))?;
    deserializer
        .end()
        .map_err(|error| SchemaError::DuplicateOrMalformed(error.to_string()))?;
    detect_schema(&node_to_value(node))
}

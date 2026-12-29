//! Versioned puzzle report: internal representation, construction, and IO.
//!
//! The internal [`Report`] retains the legacy consumer-facing projection
//! fields (`engine_name`, `git_sha`, `suite`, `budget`, `summary`,
//! `by_bracket`, `by_theme`, `puzzle_results`, `errors`) alongside the new
//! versioned identity objects and the rich per-PuzzleId [`PuzzleRecord`] map.
//! Semantic outcome fields are cleanly separated from variable diagnostics
//! (worker assignment, wall time, NPS) so parity checks never compare noise.

use std::collections::BTreeMap;
use std::error::Error;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::aggregate::{RecordMetrics, checked_sum, ratio_u64, usize_to_u64};
use crate::atomic::{PublishOps, SystemOps};
// Re-exported to preserve the public `report::NumericOverflow` path used by
// diff consumers and tests after the move into `aggregate`.
pub use crate::aggregate::NumericOverflow;
use crate::error::StructuredError;
use crate::identity::{
    EngineIdentity, HarnessIdentity, REPORT_SCHEMA, REPORT_SCHEMA_VERSION, SuiteIdentity,
    WorkerIdentity, canonical_boolean_map_sha256,
};
use crate::puzzle::PuzzleOutcome;
use crate::schema;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Budget {
    #[serde(rename = "type")]
    pub kind: String,
    pub value: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bucket {
    pub solved: usize,
    pub total: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Summary {
    pub total_puzzles: usize,
    pub first_move_acc: f64,
    pub full_solve_acc: f64,
    pub move_acc: f64,
    pub avg_nps: u64,
    pub total_wall_ms: u64,
}

/// Semantic (parity-relevant) projection of a per-puzzle outcome.
///
/// Diagnostic fields (worker, wall time, NPS, error) are deliberately excluded
/// so that parity and diff comparisons never depend on scheduling or timing.
/// `None` marks a field the source report did not record (legacy reports only
/// recorded `full_solve`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SemanticOutcome {
    pub first_correct: Option<bool>,
    pub full_solve: bool,
    pub tested: Option<u64>,
    pub correct: Option<u64>,
}

/// Deterministic per-PuzzleId outcome record.
///
/// `first_correct`/`tested`/`correct` are semantic and required (present) in
/// schema v2; they are `None` only when the record was converted from a legacy
/// report that did not record them. `full_solve` is always recorded. The
/// remaining fields are diagnostics and never participate in parity checks.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PuzzleRecord {
    pub first_correct: Option<bool>,
    pub full_solve: bool,
    pub tested: Option<u64>,
    pub correct: Option<u64>,
    pub nps_total: Option<u64>,
    pub nps_count: Option<u64>,
    pub worker: Option<u32>,
    pub wall_ms: Option<u64>,
    pub error: Option<StructuredError>,
}

impl PuzzleRecord {
    pub fn semantic(&self) -> SemanticOutcome {
        SemanticOutcome {
            first_correct: self.first_correct,
            full_solve: self.full_solve,
            tested: self.tested,
            correct: self.correct,
        }
    }
}

/// Inputs needed to build a [`Report`] beyond the raw puzzle outcomes.
pub struct ReportContext {
    pub engine_name: String,
    pub engine_identity: EngineIdentity,
    pub harness_identity: HarnessIdentity,
    pub suite_identity: SuiteIdentity,
    pub suite: String,
    pub budget: Budget,
    pub worker_count: u32,
    pub workers: Vec<WorkerIdentity>,
    pub total_wall_ms: u64,
}

#[derive(Debug)]
pub enum ReportError {
    DuplicatePuzzleId(String),
    NumericOverflow(NumericOverflow),
}

impl std::fmt::Display for ReportError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::DuplicatePuzzleId(id) => {
                write!(formatter, "duplicate PuzzleId in outcomes: {id}")
            }
            Self::NumericOverflow(overflow) => write!(formatter, "{overflow}"),
        }
    }
}

impl Error for ReportError {}

impl From<NumericOverflow> for ReportError {
    fn from(overflow: NumericOverflow) -> Self {
        Self::NumericOverflow(overflow)
    }
}

/// A versioned puzzle report.
///
/// The legacy projection fields are derived from the same outcomes as the
/// rich `puzzles` map. On strict (v2) decode, exactly these are validated
/// against the records: the `puzzle_results` and `errors` projections, the
/// derivable `summary` metrics (`total_puzzles`, `first_move_acc`,
/// `full_solve_acc`, `move_acc`, `avg_nps`), and the run-path counter
/// invariants (e.g. `correct <= tested`). The summary metrics are recomputed
/// from the records via [`Report::record_metrics`] and compared with EXACT
/// equality — integers round-trip exactly, and the f64 ratios round-trip
/// bit-exactly because the bench crate enables serde_json's `float_roundtrip`
/// feature (default parsing can drift ~1 ULP); each stored ratio must also be
/// finite and within [0, 1].
///
/// `by_bracket`, `by_theme`, `worker_count`, and `summary.total_wall_ms` are
/// **not** derivable from [`PuzzleRecord`] (rating, themes, worker assignment,
/// and overall elapsed time are not stored there) and are **not**
/// cross-validated; identity fields are evidence assertions, not projections.
/// Diff headline metrics are computed from the per-ID records
/// ([`Report::record_metrics`]), never from the stored `summary` projection.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Report {
    pub schema: String,
    pub schema_version: u32,
    // Legacy consumer-facing projections (retained deliberately).
    pub engine_name: String,
    pub git_sha: String,
    pub timestamp_utc: String,
    pub suite: String,
    pub budget: Budget,
    pub summary: Summary,
    pub by_bracket: BTreeMap<String, Bucket>,
    pub by_theme: BTreeMap<String, Bucket>,
    pub puzzle_results: BTreeMap<String, bool>,
    pub errors: BTreeMap<String, String>,
    // Versioned identities and rich per-ID outcomes.
    pub engine_identity: EngineIdentity,
    pub harness_identity: HarnessIdentity,
    pub suite_identity: SuiteIdentity,
    pub worker_count: u32,
    pub workers: Vec<WorkerIdentity>,
    pub puzzles: BTreeMap<String, PuzzleRecord>,
}

impl Report {
    /// Build a report from raw outcomes, rejecting duplicate PuzzleIds instead
    /// of silently overwriting them.
    pub fn new(context: ReportContext, outcomes: Vec<PuzzleOutcome>) -> Result<Self, ReportError> {
        let mut outcomes = outcomes;
        outcomes.sort_by(|left, right| left.id.cmp(&right.id));
        for pair in outcomes.windows(2) {
            if pair[0].id == pair[1].id {
                return Err(ReportError::DuplicatePuzzleId(pair[0].id.clone()));
            }
        }

        let total_puzzles = outcomes.len();
        let total_u64 = total_puzzles as u64;
        let first_correct = outcomes.iter().filter(|o| o.first_correct).count() as u64;
        let full_solves = outcomes.iter().filter(|o| o.full_solve).count() as u64;
        // Checked aggregates: fail closed with a structured error on overflow
        // instead of panicking (debug), wrapping (release), or saturating.
        let tested = checked_sum("tested", outcomes.iter().map(|o| o.tested))?;
        let correct = checked_sum("correct", outcomes.iter().map(|o| o.correct))?;
        let nps_count = checked_sum("nps_count", outcomes.iter().map(|o| o.nps_count))?;
        let nps_total = checked_sum("nps_total", outcomes.iter().map(|o| o.nps_total))?;

        let mut by_bracket: BTreeMap<String, Bucket> = BTreeMap::new();
        let mut by_theme: BTreeMap<String, Bucket> = BTreeMap::new();
        let mut puzzle_results = BTreeMap::new();
        let mut errors = BTreeMap::new();
        let mut puzzles = BTreeMap::new();
        for outcome in &outcomes {
            let bracket = outcome_rated_bracket(outcome.rating);
            let bucket = by_bracket.entry(bracket).or_default();
            bucket.total += 1;
            if outcome.full_solve {
                bucket.solved += 1;
            }
            for theme in &outcome.themes {
                let bucket = by_theme.entry(theme.clone()).or_default();
                bucket.total += 1;
                if outcome.full_solve {
                    bucket.solved += 1;
                }
            }
            puzzle_results.insert(outcome.id.clone(), outcome.full_solve);
            if let Some(error) = &outcome.error {
                errors.insert(outcome.id.clone(), error.message.clone());
            }
            puzzles.insert(
                outcome.id.clone(),
                PuzzleRecord {
                    first_correct: Some(outcome.first_correct),
                    full_solve: outcome.full_solve,
                    tested: Some(usize_to_u64("tested", outcome.tested)?),
                    correct: Some(usize_to_u64("correct", outcome.correct)?),
                    nps_total: Some(outcome.nps_total),
                    nps_count: Some(usize_to_u64("nps_count", outcome.nps_count)?),
                    worker: outcome.worker,
                    wall_ms: Some(outcome.wall_ms),
                    error: outcome.error.clone(),
                },
            );
        }

        let git_sha = context.harness_identity.git.short_head.clone();
        let timestamp_utc = OffsetDateTime::now_utc()
            .format(&Rfc3339)
            .unwrap_or_else(|_| "unknown".to_owned());
        Ok(Self {
            schema: REPORT_SCHEMA.to_owned(),
            schema_version: REPORT_SCHEMA_VERSION,
            engine_name: context.engine_name,
            git_sha,
            timestamp_utc,
            suite: context.suite,
            budget: context.budget,
            summary: Summary {
                total_puzzles,
                first_move_acc: ratio_u64(first_correct, total_u64),
                full_solve_acc: ratio_u64(full_solves, total_u64),
                move_acc: ratio_u64(correct, tested),
                // For u64, `checked_div` is `None` iff the divisor is zero
                // (unsigned division cannot overflow), so `unwrap_or(0)`
                // exactly implements the original "no NPS samples -> 0" rule.
                avg_nps: nps_total.checked_div(nps_count).unwrap_or(0),
                total_wall_ms: context.total_wall_ms,
            },
            by_bracket,
            by_theme,
            puzzle_results,
            errors,
            engine_identity: context.engine_identity,
            harness_identity: context.harness_identity,
            suite_identity: context.suite_identity,
            worker_count: context.worker_count,
            workers: context.workers,
            puzzles,
        })
    }

    /// Canonical per-PuzzleId parity hash over the Boolean `full_solve` map,
    /// reproducing the historical `json.dumps(sort_keys=True,
    /// separators=(",", ":"))` SHA-256 used by CI parity checks.
    pub fn canonical_puzzle_results_sha256(&self) -> String {
        canonical_boolean_map_sha256(&self.puzzle_results)
    }

    /// Exact sorted PuzzleId set recorded by this report.
    pub fn puzzle_ids(&self) -> std::collections::BTreeSet<String> {
        self.puzzles.keys().cloned().collect()
    }

    /// Recompute aggregate metrics from the per-ID records. For reports built
    /// by [`Report::new`] this exactly reproduces `summary`; both the diff
    /// headline metrics and strict-decode validation rely on this instead of
    /// trusting the stored `summary` projection. Absent per-record diagnostic
    /// fields (e.g. NPS) contribute zero to the sums.
    ///
    /// All counter sums use checked arithmetic and return
    /// [`NumericOverflow`] on overflow, so untrusted records fail closed with a
    /// structured error instead of panicking, wrapping, saturating, or
    /// truncating. Legacy records (absent `tested`/`correct`) yield `None`
    /// for `move_acc` and skip those sums entirely.
    pub fn record_metrics(&self) -> Result<RecordMetrics, NumericOverflow> {
        let records: Vec<&PuzzleRecord> = self.puzzles.values().collect();
        let total = records.len();
        let total_u64 = total as u64;
        let full_solve_count = records.iter().filter(|r| r.full_solve).count() as u64;
        let first_move_acc = if records.iter().all(|r| r.first_correct.is_some()) {
            let count = records
                .iter()
                .filter(|r| r.first_correct == Some(true))
                .count() as u64;
            Some(ratio_u64(count, total_u64))
        } else {
            None
        };
        let move_acc = if records
            .iter()
            .all(|r| r.tested.is_some() && r.correct.is_some())
        {
            let tested = checked_sum("tested", records.iter().map(|r| r.tested.unwrap_or(0)))?;
            let correct = checked_sum("correct", records.iter().map(|r| r.correct.unwrap_or(0)))?;
            Some(ratio_u64(correct, tested))
        } else {
            None
        };
        let nps_total = checked_sum(
            "nps_total",
            records.iter().map(|r| r.nps_total.unwrap_or(0)),
        )?;
        let nps_count = checked_sum(
            "nps_count",
            records.iter().map(|r| r.nps_count.unwrap_or(0)),
        )?;
        Ok(RecordMetrics {
            total_puzzles: total,
            first_move_acc,
            full_solve_acc: ratio_u64(full_solve_count, total_u64),
            move_acc,
            // `checked_div` is `None` iff `nps_count == 0` (u64 division cannot
            // overflow); `unwrap_or(0)` preserves the original no-samples rule.
            avg_nps: nps_total.checked_div(nps_count).unwrap_or(0),
        })
    }

    pub fn write_json(&self, path: &Path) -> Result<(), Box<dyn Error>> {
        self.write_json_with_ops(path, &SystemOps)
    }

    /// Serialize and atomically publish via injectable operations.
    pub fn write_json_with_ops(
        &self,
        path: &Path,
        ops: &dyn PublishOps,
    ) -> Result<(), Box<dyn Error>> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        crate::atomic::publish_with(path, ops, || serde_json::to_vec_pretty(self))?;
        Ok(())
    }

    /// Read a report, auto-detecting the versioned (strict) or legacy path.
    pub fn read_json(path: &Path) -> Result<Self, Box<dyn Error>> {
        let text = fs::read_to_string(path)?;
        Ok(schema::decode_report(&text)?)
    }
}

pub(crate) fn outcome_rated_bracket(rating: u32) -> String {
    crate::puzzle::bracket_for_rating(rating).to_owned()
}

pub(crate) fn ratio(part: usize, total: usize) -> f64 {
    if total == 0 {
        0.0
    } else {
        part as f64 / total as f64
    }
}

pub(crate) fn percent(value: f64) -> f64 {
    value * 100.0
}

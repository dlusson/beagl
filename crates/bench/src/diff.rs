//! Exact per-PuzzleId report diffing.
//!
//! Diffing refuses to produce a misleading result: it requires a compatible
//! budget and suite identity and *exactly equal* PuzzleId sets. Missing or
//! extra IDs are reported as explicit error sets and are never defaulted to
//! `false`. Outcome transitions are computed only for IDs present on both
//! sides, and only for fields both reports actually recorded (legacy reports
//! recorded only `full_solve`). Base/candidate engine and harness identities
//! are included in the output.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use serde::Serialize;

use crate::identity::{EngineIdentity, HarnessIdentity, SuiteIdentity};
use crate::report::{Budget, Report, percent};

#[derive(Debug)]
pub enum DiffError {
    BudgetMismatch {
        base: Budget,
        candidate: Budget,
    },
    SuiteMismatch {
        base: String,
        candidate: String,
    },
    SuiteIdentityMismatch {
        field: String,
        base: String,
        candidate: String,
    },
    IdSetMismatch {
        missing_in_candidate: BTreeSet<String>,
        extra_in_candidate: BTreeSet<String>,
    },
    NumericOverflow {
        field: String,
    },
}

impl std::fmt::Display for DiffError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BudgetMismatch { base, candidate } => write!(
                formatter,
                "budget mismatch: base {}{} vs candidate {}{}",
                base.value, base.kind, candidate.value, candidate.kind
            ),
            Self::SuiteMismatch { base, candidate } => {
                write!(
                    formatter,
                    "suite mismatch: base `{base}` vs candidate `{candidate}`"
                )
            }
            Self::SuiteIdentityMismatch {
                field,
                base,
                candidate,
            } => write!(
                formatter,
                "suite identity `{field}` mismatch: base `{base}` vs candidate `{candidate}`"
            ),
            Self::IdSetMismatch {
                missing_in_candidate,
                extra_in_candidate,
            } => write!(
                formatter,
                "PuzzleId sets differ: {} missing in candidate, {} extra in candidate",
                missing_in_candidate.len(),
                extra_in_candidate.len()
            ),
            Self::NumericOverflow { field } => {
                write!(formatter, "numeric overflow in aggregate `{field}`")
            }
        }
    }
}

impl std::error::Error for DiffError {}

/// The exact, validated diff between two reports over their shared PuzzleIds.
#[derive(Clone, Debug)]
pub struct ReportDiff {
    pub base_engine: EngineIdentity,
    pub candidate_engine: EngineIdentity,
    pub base_harness: HarnessIdentity,
    pub candidate_harness: HarnessIdentity,
    pub base_suite: SuiteIdentity,
    pub candidate_suite: SuiteIdentity,
    pub budget: Budget,
    pub puzzle_count: usize,
    pub newly_solved: BTreeSet<String>,
    pub regressed: BTreeSet<String>,
    pub first_move_gained: BTreeSet<String>,
    pub first_move_lost: BTreeSet<String>,
    pub move_gained: BTreeSet<String>,
    pub move_lost: BTreeSet<String>,
    // Headline metrics recomputed from the per-ID records (never the stored
    // `summary` projection). Strict decode cross-validates the derivable
    // `summary` fields against these same records; diff recomputes from the
    // records directly so the result is correct even for reports that bypassed
    // decode. `None` = not derivable because a record lacks the field (legacy
    // records only recorded `full_solve`).
    pub base_first_move_acc: Option<f64>,
    pub candidate_first_move_acc: Option<f64>,
    pub base_full_solve_acc: f64,
    pub candidate_full_solve_acc: f64,
    pub base_move_acc: Option<f64>,
    pub candidate_move_acc: Option<f64>,
    pub first_move_delta_pp: Option<f64>,
    pub full_solve_delta_pp: f64,
    pub move_delta_pp: Option<f64>,
}

/// Compute an exact diff, or return a explicit [`DiffError`].
pub fn compute_diff(base: &Report, candidate: &Report) -> Result<ReportDiff, DiffError> {
    if base.budget != candidate.budget {
        return Err(DiffError::BudgetMismatch {
            base: base.budget.clone(),
            candidate: candidate.budget.clone(),
        });
    }
    if base.suite != candidate.suite {
        return Err(DiffError::SuiteMismatch {
            base: base.suite.clone(),
            candidate: candidate.suite.clone(),
        });
    }
    // Suite content identity: when both reports measured the suite file's
    // SHA-256, it must match. This is the strongest suite-identity gate (the
    // content hash determines the file, hence its PuzzleId set and count).
    // The suite `id_set_digest` is deliberately NOT gated on separately here:
    // it is derived from the same PuzzleId set that the exact outcome ID-set
    // check below compares, so gating on it would only mask the more specific
    // `IdSetMismatch` error with its explicit missing/extra sets.
    if !base.suite_identity.sha256.is_empty()
        && !candidate.suite_identity.sha256.is_empty()
        && base.suite_identity.sha256 != candidate.suite_identity.sha256
    {
        return Err(DiffError::SuiteIdentityMismatch {
            field: "sha256".to_owned(),
            base: base.suite_identity.sha256.clone(),
            candidate: candidate.suite_identity.sha256.clone(),
        });
    }

    let base_ids = base.puzzle_ids();
    let candidate_ids = candidate.puzzle_ids();
    if base_ids != candidate_ids {
        return Err(DiffError::IdSetMismatch {
            missing_in_candidate: base_ids.difference(&candidate_ids).cloned().collect(),
            extra_in_candidate: candidate_ids.difference(&base_ids).cloned().collect(),
        });
    }

    let mut newly_solved = BTreeSet::new();
    let mut regressed = BTreeSet::new();
    let mut first_move_gained = BTreeSet::new();
    let mut first_move_lost = BTreeSet::new();
    let mut move_gained = BTreeSet::new();
    let mut move_lost = BTreeSet::new();
    for id in &base_ids {
        let before = &base.puzzles[id];
        let after = &candidate.puzzles[id];
        match (before.full_solve, after.full_solve) {
            (false, true) => {
                newly_solved.insert(id.clone());
            }
            (true, false) => {
                regressed.insert(id.clone());
            }
            _ => {}
        }
        if let (Some(before_first), Some(after_first)) = (before.first_correct, after.first_correct)
        {
            match (before_first, after_first) {
                (false, true) => {
                    first_move_gained.insert(id.clone());
                }
                (true, false) => {
                    first_move_lost.insert(id.clone());
                }
                _ => {}
            }
        }
        if let (Some(before_correct), Some(after_correct)) = (before.correct, after.correct) {
            if after_correct > before_correct {
                move_gained.insert(id.clone());
            } else if after_correct < before_correct {
                move_lost.insert(id.clone());
            }
        }
    }

    // Headline metrics are recomputed from the per-ID records, NOT the stored
    // `summary` projection, so a tampered/corrupted summary cannot produce
    // misleading accepted deltas. (Strict decode already cross-validates the
    // derivable `summary` fields against the records; computing from records
    // here keeps diff correct even for in-memory reports that bypassed decode.)
    // Counter aggregates use checked arithmetic and fail closed with
    // `DiffError::NumericOverflow` on overflow. Where a side lacks the
    // per-record field (legacy), the metric is explicitly `None`.
    let base_metrics = base
        .record_metrics()
        .map_err(|overflow| DiffError::NumericOverflow {
            field: overflow.field.to_owned(),
        })?;
    let candidate_metrics =
        candidate
            .record_metrics()
            .map_err(|overflow| DiffError::NumericOverflow {
                field: overflow.field.to_owned(),
            })?;
    let first_move_delta_pp = match (
        base_metrics.first_move_acc,
        candidate_metrics.first_move_acc,
    ) {
        (Some(before), Some(after)) => Some((after - before) * 100.0),
        _ => None,
    };
    let move_delta_pp = match (base_metrics.move_acc, candidate_metrics.move_acc) {
        (Some(before), Some(after)) => Some((after - before) * 100.0),
        _ => None,
    };
    let full_solve_delta_pp =
        (candidate_metrics.full_solve_acc - base_metrics.full_solve_acc) * 100.0;

    Ok(ReportDiff {
        base_engine: base.engine_identity.clone(),
        candidate_engine: candidate.engine_identity.clone(),
        base_harness: base.harness_identity.clone(),
        candidate_harness: candidate.harness_identity.clone(),
        base_suite: base.suite_identity.clone(),
        candidate_suite: candidate.suite_identity.clone(),
        budget: base.budget.clone(),
        puzzle_count: base_ids.len(),
        newly_solved,
        regressed,
        first_move_gained,
        first_move_lost,
        move_gained,
        move_lost,
        base_first_move_acc: base_metrics.first_move_acc,
        candidate_first_move_acc: candidate_metrics.first_move_acc,
        base_full_solve_acc: base_metrics.full_solve_acc,
        candidate_full_solve_acc: candidate_metrics.full_solve_acc,
        base_move_acc: base_metrics.move_acc,
        candidate_move_acc: candidate_metrics.move_acc,
        first_move_delta_pp,
        full_solve_delta_pp,
        move_delta_pp,
    })
}

#[derive(Serialize)]
struct IdentityRef<'a> {
    name: &'a str,
    executable_sha256: &'a str,
    head: &'a str,
    tree: &'a str,
    dirty: bool,
    identity_available: bool,
}

fn identity_ref<'a>(engine: &'a EngineIdentity, harness: &'a HarnessIdentity) -> IdentityRef<'a> {
    IdentityRef {
        name: &engine.name,
        executable_sha256: &engine.executable_sha256,
        head: &harness.git.head,
        tree: &harness.git.tree,
        dirty: harness.git.dirty,
        identity_available: engine.available && harness.git.available,
    }
}

pub fn diff_json(base: &Report, candidate: &Report) -> Result<serde_json::Value, DiffError> {
    let diff = compute_diff(base, candidate)?;
    Ok(serde_json::json!({
        "schema": "beagl-puzzle-report-diff",
        "schema_version": 2,
        "base": identity_ref(&diff.base_engine, &diff.base_harness),
        "candidate": identity_ref(&diff.candidate_engine, &diff.candidate_harness),
        "budget": { "type": diff.budget.kind, "value": diff.budget.value },
        "puzzle_count": diff.puzzle_count,
        // Record-derived accuracies (null when a side lacks the per-record field).
        "base_first_move_acc": diff.base_first_move_acc,
        "candidate_first_move_acc": diff.candidate_first_move_acc,
        "base_full_solve_acc": diff.base_full_solve_acc,
        "candidate_full_solve_acc": diff.candidate_full_solve_acc,
        "base_move_acc": diff.base_move_acc,
        "candidate_move_acc": diff.candidate_move_acc,
        "first_move_delta_pp": diff.first_move_delta_pp,
        "full_solve_delta_pp": diff.full_solve_delta_pp,
        "move_delta_pp": diff.move_delta_pp,
        "newly_solved": diff.newly_solved,
        "regressed": diff.regressed,
        "first_move_gained": diff.first_move_gained,
        "first_move_lost": diff.first_move_lost,
        "move_gained": diff.move_gained,
        "move_lost": diff.move_lost,
    }))
}

pub fn diff_markdown(base: &Report, candidate: &Report) -> Result<String, DiffError> {
    let diff = compute_diff(base, candidate)?;
    let mut output = String::new();
    let _ = writeln!(output, "# Beagl puzzle benchmark diff");
    let _ = writeln!(output);
    let _ = writeln!(
        output,
        "- Base engine: `{}` (`{}`)",
        diff.base_engine.name, diff.base_engine.executable_sha256
    );
    let _ = writeln!(
        output,
        "- Candidate engine: `{}` (`{}`)",
        diff.candidate_engine.name, diff.candidate_engine.executable_sha256
    );
    let _ = writeln!(output, "- Base HEAD: `{}`", diff.base_harness.git.head);
    let _ = writeln!(
        output,
        "- Candidate HEAD: `{}`",
        diff.candidate_harness.git.head
    );
    let _ = writeln!(
        output,
        "- Budget: {} {}",
        diff.budget.value, diff.budget.kind
    );
    let _ = writeln!(output, "- Compared PuzzleIds: {}", diff.puzzle_count);
    let _ = writeln!(output);
    let _ = writeln!(output, "| Metric | Base | Candidate | Delta (pp) |");
    let _ = writeln!(output, "|---|---:|---:|---:|");
    // Record-derived accuracies; "n/a" where a side lacks the per-record field
    // (legacy). The stored `summary` projection is never read here.
    for (name, base_acc, candidate_acc, delta) in [
        (
            "First-move accuracy",
            diff.base_first_move_acc,
            diff.candidate_first_move_acc,
            diff.first_move_delta_pp,
        ),
        (
            "Full-solve accuracy",
            Some(diff.base_full_solve_acc),
            Some(diff.candidate_full_solve_acc),
            Some(diff.full_solve_delta_pp),
        ),
        (
            "Move accuracy",
            diff.base_move_acc,
            diff.candidate_move_acc,
            diff.move_delta_pp,
        ),
    ] {
        let _ = writeln!(
            output,
            "| {name} | {} | {} | {} |",
            fmt_accuracy(base_acc),
            fmt_accuracy(candidate_acc),
            fmt_delta(delta)
        );
    }
    write_id_set(&mut output, "Newly solved", &diff.newly_solved);
    write_id_set(&mut output, "Regressed", &diff.regressed);
    write_id_set(&mut output, "First-move gained", &diff.first_move_gained);
    write_id_set(&mut output, "First-move lost", &diff.first_move_lost);
    write_id_set(&mut output, "Move-correct gained", &diff.move_gained);
    write_id_set(&mut output, "Move-correct lost", &diff.move_lost);
    Ok(output)
}

fn fmt_accuracy(value: Option<f64>) -> String {
    value.map_or_else(|| "n/a".to_owned(), |v| format!("{:.2}%", percent(v)))
}

fn fmt_delta(value: Option<f64>) -> String {
    value.map_or_else(|| "n/a".to_owned(), |v| format!("{v:+.2}"))
}

fn write_id_set(output: &mut String, title: &str, ids: &BTreeSet<String>) {
    let _ = writeln!(output);
    let _ = writeln!(output, "## {title} ({})", ids.len());
    for id in ids {
        let _ = writeln!(output, "- `{id}`");
    }
}

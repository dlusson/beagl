//! Checked, fail-closed aggregation and integrity of untrusted per-PuzzleId
//! report counters.
//!
//! Every aggregate over per-PuzzleId counters (tested, correct, nps_count,
//! nps_total) and every `usize` -> `u64` conversion goes through these helpers
//! so that overflow returns a structured [`NumericOverflow`] error instead of
//! panicking (debug), wrapping (release), saturating, or truncating. This
//! keeps untrusted report input fail-closed on both strict decode and diff.
//! [`RecordMetrics`] is the resulting aggregate, recomputed from the
//! authoritative per-ID records rather than the stored `summary` projection.
//! [`run_path_invariant_violation`] rejects counter combinations the trusted
//! run path proves can never occur.

/// Structured error for overflow while aggregating untrusted report counters.
///
/// Returned instead of panicking (debug), wrapping (release), saturating, or
/// truncating, so untrusted input fails closed with a clean, structured error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NumericOverflow {
    pub field: &'static str,
}

impl std::fmt::Display for NumericOverflow {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "numeric overflow in aggregate `{}`", self.field)
    }
}

impl std::error::Error for NumericOverflow {}

/// Aggregate metrics recomputed from the per-ID `puzzles` records — the
/// validated, authoritative source — rather than the stored `summary`
/// projection. `first_move_acc`/`move_acc` are `None` when any record lacks
/// the required field (legacy records only recorded `full_solve`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RecordMetrics {
    pub total_puzzles: usize,
    pub first_move_acc: Option<f64>,
    pub full_solve_acc: f64,
    pub move_acc: Option<f64>,
    pub avg_nps: u64,
}

/// Checked sum of counters with a checked conversion into u64 and checked
/// addition. Works for both `u64` and `usize` inputs via `TryInto<u64>`; any
/// conversion failure or addition overflow returns `Err(NumericOverflow)`.
pub(crate) fn checked_sum<T>(
    field: &'static str,
    mut values: impl Iterator<Item = T>,
) -> Result<u64, NumericOverflow>
where
    T: TryInto<u64>,
{
    values.try_fold(0_u64, |acc, value| {
        let value = value.try_into().map_err(|_| NumericOverflow { field })?;
        acc.checked_add(value).ok_or(NumericOverflow { field })
    })
}

/// Checked `usize` -> `u64` conversion for record construction (widening on
/// all supported targets, but explicit and fail-closed rather than a bare cast).
pub(crate) fn usize_to_u64(field: &'static str, value: usize) -> Result<u64, NumericOverflow> {
    u64::try_from(value).map_err(|_| NumericOverflow { field })
}

/// f64 ratio from u64 counters, with a zero-total guard. On 64-bit, `usize`
/// and `u64` cast to `f64` identically for the same numeric value, so this is
/// bit-identical to the `usize` ratio helper for valid reports — valid-report
/// metrics are preserved exactly.
pub(crate) fn ratio_u64(part: u64, total: u64) -> f64 {
    if total == 0 {
        0.0
    } else {
        part as f64 / total as f64
    }
}

/// Return the first run-path semantic invariant violated by a v2 record's
/// counters, or `None` when every proven invariant holds.
///
/// Each invariant is proven from the trusted run path
/// (`puzzle::run_puzzle_inner`), which increments `tested` once per search
/// that returns a best move and `correct` at most once in that same iteration:
/// * `correct <= tested` always holds.
/// * `full_solve` is set only on an iteration that also incremented `correct`,
///   and reaching it requires the first engine move to have been played
///   correctly, so `full_solve` implies `first_correct`, `tested > 0`,
///   `correct > 0`, and `correct == tested`.
/// * `first_correct` is set only on an iteration that incremented both, so it
///   implies `tested > 0` and `correct > 0`.
///
/// No converse is imposed (e.g. `first_correct` does not imply `full_solve`),
/// and this is applied only to v2 records, whose counters are always present.
pub(crate) fn run_path_invariant_violation(
    first_correct: bool,
    full_solve: bool,
    tested: u64,
    correct: u64,
) -> Option<&'static str> {
    if correct > tested {
        return Some("correct <= tested");
    }
    if full_solve {
        if !first_correct {
            return Some("full_solve implies first_correct");
        }
        if tested == 0 {
            return Some("full_solve implies tested > 0");
        }
        if correct == 0 {
            return Some("full_solve implies correct > 0");
        }
        if correct != tested {
            return Some("full_solve implies correct == tested");
        }
    }
    if first_correct {
        if tested == 0 {
            return Some("first_correct implies tested > 0");
        }
        if correct == 0 {
            return Some("first_correct implies correct > 0");
        }
    }
    None
}

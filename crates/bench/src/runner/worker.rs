//! Worker loop and report-boundary coverage verification for the bounded
//! runner. The public run API lives in [`super`].

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use crate::puzzle::{Puzzle, PuzzleOutcome, run_puzzle_detailed};
use crate::uci::{ErrorKind, ErrorStage, UciEngine};

use super::{RunFailure, lock};

#[allow(clippy::too_many_arguments)]
pub(crate) fn worker_loop(
    engine: &mut UciEngine,
    worker: usize,
    next: &AtomicUsize,
    puzzles: &[Puzzle],
    outcomes: &[Mutex<Option<PuzzleOutcome>>],
    failures: &Mutex<Vec<RunFailure>>,
    nodes: u64,
    hash: u32,
    threads: u32,
) {
    loop {
        let index = next.fetch_add(1, Ordering::Relaxed);
        let Some(puzzle) = puzzles.get(index) else {
            break;
        };
        match run_puzzle_detailed(engine, puzzle, nodes, hash, threads) {
            Ok(outcome) => {
                *lock(&outcomes[index]) = Some(outcome);
            }
            Err(failure) => {
                // Partial outcome is retained for diagnosis.
                *lock(&outcomes[index]) = Some(failure.outcome);
                lock(failures).push(RunFailure {
                    puzzle_id: Some(puzzle.id.clone()),
                    index: Some(index),
                    worker: Some(worker),
                    stage: failure.stage,
                    kind: failure.kind,
                    message: failure.message,
                });
                // Quarantine: retire this worker without respawning and
                // without retrying the same PuzzleId. Surviving workers
                // continue; unclaimed work makes the run incomplete.
                break;
            }
        }
    }
}

/// Exact-ID coverage verification at the report boundary: every input
/// PuzzleId exactly once, no duplicate or unknown outcome IDs. (By
/// construction indices are claimed at most once and IDs are unique
/// upfront; this is the independent verification net.)
///
/// Correction 4, item 6: ZERO counts are failures too — a missing
/// expected PuzzleId (or an empty outcome collection) must produce a
/// structured failure, not silently pass. Together with the unknown-ID
/// check this implies the total outcome count matches exactly (every
/// expected ID exactly once and no unknown IDs). When the caller's
/// separate None-slot net already reported the same PuzzleId as
/// missing (same kind + PuzzleId), the missing puzzle is reported once
/// — this net still independently covers ID mutation (a stored outcome
/// carrying a wrong PuzzleId) and standalone/empty collections.
pub(crate) fn verify_id_coverage(
    puzzles: &[Puzzle],
    collected: &[PuzzleOutcome],
    failures: &mut Vec<RunFailure>,
) {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for outcome in collected {
        *counts.entry(outcome.id.as_str()).or_default() += 1;
    }
    for (index, puzzle) in puzzles.iter().enumerate() {
        let count = counts.get(puzzle.id.as_str()).copied().unwrap_or(0);
        if count != 1 {
            let already_reported = count == 0
                && failures.iter().any(|failure| {
                    failure.kind == ErrorKind::MissingOutcome
                        && failure.puzzle_id.as_deref() == Some(puzzle.id.as_str())
                });
            if already_reported {
                continue;
            }
            failures.push(RunFailure {
                puzzle_id: Some(puzzle.id.clone()),
                index: Some(index),
                worker: None,
                stage: ErrorStage::Worker,
                kind: ErrorKind::MissingOutcome,
                message: format!(
                    "puzzle {} appears {count} times in outcomes (expected exactly once)",
                    puzzle.id
                ),
            });
        }
    }
    for id in counts.keys() {
        if !puzzles.iter().any(|puzzle| puzzle.id == *id) {
            failures.push(RunFailure {
                puzzle_id: Some((*id).to_owned()),
                index: None,
                worker: None,
                stage: ErrorStage::Worker,
                kind: ErrorKind::InvalidSuite,
                message: format!("outcome references unknown PuzzleId {id:?}"),
            });
        }
    }
}

// ---------------------------------------------------------------------------
// Worker supervision and cleanup timing (kept here so `runner.rs` stays
// focused on run orchestration).

/// Per-run cleanup timing: the worker-sum and the real wall span are
/// recorded separately so neither is mistaken for the other.
#[derive(Default)]
pub(crate) struct CleanupLog {
    sum: Duration,
    first_start: Option<Instant>,
    last_end: Option<Instant>,
}

impl CleanupLog {
    pub(crate) fn record(&mut self, start: Instant, end: Instant) {
        self.sum += end.saturating_duration_since(start);
        self.first_start = Some(self.first_start.map_or(start, |first| first.min(start)));
        self.last_end = Some(self.last_end.map_or(end, |last| last.max(end)));
    }

    pub(crate) fn sum(&self) -> Duration {
        self.sum
    }

    pub(crate) fn wall(&self) -> Duration {
        match (self.first_start, self.last_end) {
            (Some(first), Some(last)) => last.saturating_duration_since(first),
            _ => Duration::ZERO,
        }
    }
}

/// Runs one worker body under debug-unwind panic containment, then performs
/// the explicit bounded shutdown on every path (including a caught panic)
/// and aggregates every cleanup error. Release `panic=abort` residual: the
/// `catch_unwind` here is debug unwind evidence only; under `panic=abort` a
/// worker panic kills the process and nothing below runs.
pub(crate) fn supervise_worker(
    engine: &mut UciEngine,
    worker: usize,
    failures: &Mutex<Vec<RunFailure>>,
    cleanup_log: &Mutex<CleanupLog>,
    body: impl FnOnce(&mut UciEngine),
) {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| body(engine)));
    let cleanup_started = Instant::now();
    let shutdown = engine.shutdown();
    let cleanup_ended = Instant::now();
    lock(cleanup_log).record(cleanup_started, cleanup_ended);
    if let Err(errors) = shutdown {
        for error in errors.errors {
            lock(failures).push(RunFailure {
                puzzle_id: None,
                index: None,
                worker: Some(worker),
                stage: error.stage,
                kind: error.kind,
                message: error.message,
            });
        }
    }
    if result.is_err() {
        lock(failures).push(RunFailure {
            puzzle_id: None,
            index: None,
            worker: Some(worker),
            stage: ErrorStage::Worker,
            kind: ErrorKind::WorkerPanic,
            message: "worker thread panicked (debug unwind evidence only; \
                      release panic=abort is not containable)"
                .to_owned(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::puzzle::Puzzle;
    use crate::runner::verify_id_coverage;

    fn puzzle(id: &str) -> Puzzle {
        Puzzle {
            id: id.to_owned(),
            fen: "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1".to_owned(),
            moves: vec!["e2e4".to_owned(), "e7e5".to_owned()],
            rating: 1000,
            rating_deviation: 0,
            popularity: 0,
            themes: Vec::new(),
            raw: csv::StringRecord::new(),
        }
    }

    fn outcome(id: &str) -> PuzzleOutcome {
        PuzzleOutcome {
            id: id.to_owned(),
            rating: 1000,
            themes: Vec::new(),
            first_correct: false,
            full_solve: false,
            tested: 0,
            correct: 0,
            nps_total: 0,
            nps_count: 0,
            error: None,
        }
    }

    #[test]
    fn coverage_verification_detects_duplicate_and_unknown_ids() {
        let puzzles = vec![puzzle("a"), puzzle("b")];
        let mut failures = Vec::new();
        // Duplicate outcome id.
        verify_id_coverage(&puzzles, &[outcome("a"), outcome("a")], &mut failures);
        assert!(
            failures
                .iter()
                .any(|f| f.message.contains("appears 2 times")),
            "{failures:?}"
        );
        // Unknown outcome id.
        let mut failures = Vec::new();
        verify_id_coverage(&puzzles, &[outcome("a"), outcome("zzz")], &mut failures);
        assert!(
            failures
                .iter()
                .any(|f| f.message.contains("unknown PuzzleId")),
            "{failures:?}"
        );
        // Exact coverage produces no failures.
        let mut failures = Vec::new();
        verify_id_coverage(&puzzles, &[outcome("a"), outcome("b")], &mut failures);
        assert!(failures.is_empty(), "{failures:?}");
    }

    #[test]
    fn coverage_verification_detects_missing_ids_and_empty_collections() {
        // Correction 4, item 6: zero counts are structured failures.
        let puzzles = vec![puzzle("a"), puzzle("b")];
        // Missing expected id (b has no outcome).
        let mut failures = Vec::new();
        verify_id_coverage(&puzzles, &[outcome("a")], &mut failures);
        assert_eq!(failures.len(), 1, "{failures:?}");
        assert_eq!(failures[0].kind, ErrorKind::MissingOutcome);
        assert_eq!(failures[0].puzzle_id.as_deref(), Some("b"));
        assert_eq!(failures[0].index, Some(1));
        assert!(
            failures[0].message.contains("appears 0 times"),
            "{failures:?}"
        );
        // Empty collection: every expected id is missing.
        let mut failures = Vec::new();
        verify_id_coverage(&puzzles, &[], &mut failures);
        assert_eq!(failures.len(), 2, "{failures:?}");
        assert!(
            failures
                .iter()
                .all(|f| f.kind == ErrorKind::MissingOutcome
                    && f.message.contains("appears 0 times")),
            "{failures:?}"
        );
    }

    #[test]
    fn coverage_verification_reports_an_already_reported_missing_id_once() {
        // Correction 4, item 6: when the caller's separate None-slot net
        // already reported the same PuzzleId as missing, the independent
        // net does not duplicate it — but it still reports other gaps.
        let puzzles = vec![puzzle("a"), puzzle("b"), puzzle("c")];
        let mut failures = vec![RunFailure {
            puzzle_id: Some("b".to_owned()),
            index: Some(1),
            worker: None,
            stage: ErrorStage::Worker,
            kind: ErrorKind::MissingOutcome,
            message: "puzzle b received no outcome (unclaimed after worker retirement)".to_owned(),
        }];
        verify_id_coverage(&puzzles, &[outcome("a")], &mut failures);
        let missing: Vec<&RunFailure> = failures
            .iter()
            .filter(|f| f.kind == ErrorKind::MissingOutcome)
            .collect();
        assert_eq!(
            missing.len(),
            2,
            "b reported once, c reported: {failures:?}"
        );
        assert_eq!(
            missing
                .iter()
                .filter(|f| f.puzzle_id.as_deref() == Some("b"))
                .count(),
            1,
            "b must not be duplicated: {failures:?}"
        );
        assert!(
            missing
                .iter()
                .any(|f| f.puzzle_id.as_deref() == Some("c")
                    && f.message.contains("appears 0 times")),
            "c must be reported by the independent net: {failures:?}"
        );
    }
}

//! Bounded benchmark runner: persistent engines, dynamic `AtomicUsize`
//! claims, outcomes stored by input index, quarantine without retry,
//! exact-ID completeness, explicit shutdown aggregation, structured
//! errors, and raw monotonic durations for the separate report work.
//!
//! Clean means: every input PuzzleId exactly once, no puzzle/worker
//! failure, every direct child reaped with a confirmed pipe drain, and no
//! I/O or cleanup uncertainty. Anything else is incomplete and returned as
//! structured failures — partial outcomes remain diagnostic only.
//!
//! Release `panic=abort` residual: `catch_unwind` in [`supervise_worker`]
//! is **debug unwind evidence only**. Under `panic=abort` a worker panic
//! kills the process; this design does not claim otherwise. Production
//! paths return `Result` and avoid panics.

use std::error::Error;
use std::fmt;
use std::path::Path;
use std::sync::atomic::AtomicUsize;
use std::sync::{Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use crate::puzzle::{PuzzleOutcome, check_puzzle_ids, read_suite};
use crate::report::Report;
use crate::uci::{ErrorKind, ErrorStage, TimeoutConfig, UciEngine};

/// One structured, attributed run failure.
#[derive(Clone, Debug)]
pub struct RunFailure {
    pub puzzle_id: Option<String>,
    pub index: Option<usize>,
    pub worker: Option<usize>,
    pub stage: ErrorStage,
    pub kind: ErrorKind,
    pub message: String,
}

/// Raw monotonic durations for the separate report branch. `run_ms`
/// preserves the base wall-time measurement boundary (after engine spawn
/// to after the worker scope joins).
#[derive(Clone, Copy, Debug, Default)]
pub struct RunDurations {
    pub startup_ms: u64,
    pub run_ms: u64,
    /// Wall interval from the first worker's cleanup start to the last
    /// worker's cleanup end — real elapsed time.
    pub cleanup_wall_ms: u64,
    /// Sum of per-worker cleanup durations. **Not** wall time: with
    /// concurrent workers this exceeds the wall interval. Never use it as
    /// wall-throughput evidence.
    pub cleanup_sum_ms: u64,
}

pub struct BoundedRun {
    pub report: Report,
    /// Partial outcomes in deterministic input-index order, retained for
    /// diagnosis and for the separate report branch. They never support a
    /// clean accuracy/throughput claim on their own.
    pub outcomes: Vec<PuzzleOutcome>,
    pub clean: bool,
    pub failures: Vec<RunFailure>,
    pub durations: RunDurations,
}

/// Error returned by the base-compatible wrapper when a run is not clean.
/// The report file is still written for diagnosis.
#[derive(Debug)]
pub struct RunIncomplete {
    pub failures: Vec<RunFailure>,
}

impl fmt::Display for RunIncomplete {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "run incomplete: {} failure(s)",
            self.failures.len()
        )?;
        for failure in &self.failures {
            write!(
                formatter,
                "; [worker {:?} puzzle {:?} index {:?}] {:?}/{:?}: {}",
                failure.worker,
                failure.puzzle_id,
                failure.index,
                failure.stage,
                failure.kind,
                failure.message
            )?;
        }
        Ok(())
    }
}

impl Error for RunIncomplete {}

/// Structured top-level run error: stage/kind are preserved from the
/// underlying engine or suite failure instead of being flattened into a
/// string, so the separate report branch can attribute them.
///
/// Secondary failures and partial outcomes are retained STRUCTURALLY
/// (parent correction 4, item 4): a constructor failure keeps every
/// cleanup error of the already-spawned engines as its own attributed
/// entry, and a report-write failure after puzzle/worker/cleanup
/// failures returns all prior structured failures plus the partial
/// outcomes instead of dropping them behind the new I/O error.
#[derive(Debug)]
pub struct RunError {
    pub stage: ErrorStage,
    pub kind: ErrorKind,
    pub message: String,
    /// Structured secondary failures (never flattened into `message`).
    pub secondary: Vec<RunFailure>,
    /// Partial outcomes retained for diagnosis when a late boundary
    /// (the report write) fails after puzzle work completed.
    pub outcomes: Vec<PuzzleOutcome>,
}

impl RunError {
    fn new(stage: ErrorStage, kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            stage,
            kind,
            message: message.into(),
            secondary: Vec::new(),
            outcomes: Vec::new(),
        }
    }
}

impl fmt::Display for RunError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{:?}/{:?}: {}",
            self.stage, self.kind, self.message
        )?;
        if !self.secondary.is_empty() || !self.outcomes.is_empty() {
            write!(
                formatter,
                " [{} secondary failure(s), {} partial outcome(s) retained]",
                self.secondary.len(),
                self.outcomes.len()
            )?;
        }
        Ok(())
    }
}

impl Error for RunError {}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn millis(duration: Duration) -> u64 {
    duration.as_millis().min(u128::from(u64::MAX)) as u64
}

/// Base-compatible entry point. Returns the report for a clean run; for an
/// incomplete run the report file is still written and a structured
/// `RunIncomplete` error is returned.
pub fn run_benchmark(
    engine_path: &Path,
    suite_path: &Path,
    nodes: u64,
    workers: usize,
    hash: u32,
    output: &Path,
) -> Result<Report, Box<dyn Error>> {
    let run = run_benchmark_bounded(
        engine_path,
        suite_path,
        nodes,
        workers,
        hash,
        output,
        &TimeoutConfig::default(),
    )?;
    if run.clean {
        Ok(run.report)
    } else {
        Err(Box::new(RunIncomplete {
            failures: run.failures,
        }))
    }
}

#[allow(clippy::too_many_arguments)]
pub fn run_benchmark_bounded(
    engine_path: &Path,
    suite_path: &Path,
    nodes: u64,
    workers: usize,
    hash: u32,
    output: &Path,
    timeouts: &TimeoutConfig,
) -> Result<BoundedRun, RunError> {
    timeouts
        .validate()
        .map_err(|message| RunError::new(ErrorStage::Suite, ErrorKind::InvalidConfig, message))?;
    let puzzles = read_suite(suite_path).map_err(|error| {
        RunError::new(
            ErrorStage::Suite,
            ErrorKind::InvalidSuite,
            format!("failed to read suite {}: {error}", suite_path.display()),
        )
    })?;
    if puzzles.is_empty() {
        return Err(RunError::new(
            ErrorStage::Suite,
            ErrorKind::InvalidSuite,
            "suite contains no puzzles",
        ));
    }
    check_puzzle_ids(&puzzles)
        .map_err(|message| RunError::new(ErrorStage::Suite, ErrorKind::InvalidSuite, message))?;

    let worker_count = workers.max(1);
    let startup_started = Instant::now();
    let mut engines: Vec<UciEngine> = Vec::with_capacity(worker_count);
    for worker in 0..worker_count {
        match UciEngine::new(engine_path, timeouts) {
            Ok(engine) => engines.push(engine),
            Err(error) => {
                // Constructor failure: explicitly clean up every engine
                // already spawned and retain every secondary error
                // STRUCTURALLY (correction 4, item 4) — the constructor's
                // own secondaries plus each already-spawned engine's
                // cleanup errors become their own worker-attributed
                // entries, never flattened into the message text.
                let mut secondary: Vec<RunFailure> = error
                    .secondaries
                    .iter()
                    .map(|secondary_error| RunFailure {
                        puzzle_id: None,
                        index: None,
                        worker: Some(worker),
                        stage: secondary_error.stage,
                        kind: secondary_error.kind,
                        message: secondary_error.message.clone(),
                    })
                    .collect();
                for (index, mut engine) in engines.drain(..).enumerate() {
                    if let Err(cleanup) = engine.shutdown() {
                        for cleanup_error in cleanup.errors {
                            secondary.push(RunFailure {
                                puzzle_id: None,
                                index: None,
                                worker: Some(index),
                                stage: cleanup_error.stage,
                                kind: cleanup_error.kind,
                                message: cleanup_error.message,
                            });
                        }
                    }
                }
                return Err(RunError {
                    stage: error.stage,
                    kind: error.kind,
                    message: format!("worker {worker} engine construction failed: {error}"),
                    secondary,
                    outcomes: Vec::new(),
                });
            }
        }
    }
    let startup_ms = millis(startup_started.elapsed());
    let engine_name = engines
        .first()
        .map(|engine| engine.name.clone())
        .unwrap_or_else(|| "unknown".to_owned());

    // Base wall-time boundary: measured from after engine spawn.
    let run_started = Instant::now();
    let next = AtomicUsize::new(0);
    let outcomes: Vec<Mutex<Option<PuzzleOutcome>>> =
        (0..puzzles.len()).map(|_| Mutex::new(None)).collect();
    let failures: Mutex<Vec<RunFailure>> = Mutex::new(Vec::new());
    let cleanup_log: Mutex<CleanupLog> = Mutex::new(CleanupLog::default());
    // Engines are persistent per worker; the engine Threads option stays 1
    // exactly as in the accepted base (workers are harness threads).
    let engine_threads = 1;

    thread::scope(|scope| {
        for (worker, engine) in engines.into_iter().enumerate() {
            let next = &next;
            let outcomes = &outcomes;
            let failures = &failures;
            let cleanup_log = &cleanup_log;
            let puzzles = &puzzles;
            scope.spawn(move || {
                let mut engine = engine;
                supervise_worker(&mut engine, worker, failures, cleanup_log, |engine| {
                    worker_loop(
                        engine,
                        worker,
                        next,
                        puzzles,
                        outcomes,
                        failures,
                        nodes,
                        hash,
                        engine_threads,
                    );
                });
            });
        }
    });

    // Correction 4, item 5: `run_ms` is measured at the exact
    // worker-scope join boundary — before outcome collection,
    // missing-outcome insertion, ID verification, and failure sorting.
    let run_ms = millis(run_started.elapsed());

    // Outcomes are stored by input index: deterministic collection order.
    let mut collected: Vec<PuzzleOutcome> = Vec::with_capacity(puzzles.len());
    let mut failures = failures.into_inner().unwrap_or_else(|p| p.into_inner());
    for (index, slot) in outcomes.into_iter().enumerate() {
        match slot.into_inner().unwrap_or_else(|p| p.into_inner()) {
            Some(outcome) => collected.push(outcome),
            None => failures.push(RunFailure {
                puzzle_id: Some(puzzles[index].id.clone()),
                index: Some(index),
                worker: None,
                stage: ErrorStage::Worker,
                kind: ErrorKind::MissingOutcome,
                message: format!(
                    "puzzle {} received no outcome (unclaimed after worker retirement)",
                    puzzles[index].id
                ),
            }),
        }
    }
    worker::verify_id_coverage(&puzzles, &collected, &mut failures);
    // Deterministic failure ordering for the report boundary.
    failures.sort_by(|left, right| {
        (
            left.index,
            left.worker,
            left.stage,
            left.kind,
            &left.message,
        )
            .cmp(&(
                right.index,
                right.worker,
                right.stage,
                right.kind,
                &right.message,
            ))
    });

    let cleanup_log = lock(&cleanup_log);
    let suite = suite_path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("suite")
        .to_owned();
    let clean = failures.is_empty();
    let report = Report::new(engine_name, suite, nodes, collected.clone(), run_ms);
    if let Err(error) = report.write_json(output) {
        // Correction 4, item 4: a report-write failure after
        // puzzle/worker/cleanup failures must return ALL prior
        // structured failures and the partial-outcome diagnostics —
        // never drop them behind the new I/O error.
        return Err(RunError {
            stage: ErrorStage::Suite,
            kind: ErrorKind::Io,
            message: format!("failed to write report {}: {error}", output.display()),
            secondary: failures,
            outcomes: collected,
        });
    }
    Ok(BoundedRun {
        report,
        outcomes: collected,
        clean,
        failures,
        durations: RunDurations {
            startup_ms,
            run_ms,
            cleanup_wall_ms: millis(cleanup_log.wall()),
            cleanup_sum_ms: millis(cleanup_log.sum()),
        },
    })
}

mod worker;

#[cfg(test)]
use worker::verify_id_coverage;
use worker::{CleanupLog, supervise_worker, worker_loop};

#[cfg(all(test, debug_assertions, target_os = "linux"))]
mod tests;

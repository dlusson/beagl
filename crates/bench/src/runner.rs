use std::collections::BTreeSet;
use std::error::Error;
use std::io;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Instant;

use crate::identity::{EngineIdentity, HarnessIdentity, SuiteIdentity, WorkerIdentity};
use crate::puzzle::{read_suite, run_puzzle};
use crate::report::{Budget, Report, ReportContext};
use crate::uci::UciEngine;

pub fn run_benchmark(
    engine_path: &Path,
    suite_path: &Path,
    nodes: u64,
    workers: usize,
    hash: u32,
    output: &Path,
) -> Result<Report, Box<dyn Error>> {
    let puzzles = read_suite(suite_path)?;
    if puzzles.is_empty() {
        return Err(Box::new(io::Error::other("suite contains no puzzles")));
    }
    // Reject duplicate PuzzleIds so the suite identity digest is exact.
    let mut ids = BTreeSet::new();
    for puzzle in &puzzles {
        if !ids.insert(puzzle.id.clone()) {
            return Err(Box::new(io::Error::other(format!(
                "duplicate PuzzleId in suite: {}",
                puzzle.id
            ))));
        }
    }

    let worker_count = workers.max(1);
    let mut engines = Vec::with_capacity(worker_count);
    for _ in 0..worker_count {
        engines.push(UciEngine::new(engine_path)?);
    }
    let engine_name = engines
        .first()
        .map(|engine| engine.name.clone())
        .unwrap_or_else(|| "unknown".to_owned());

    // Engine and suite identities are mandatory for a trustworthy v2 report:
    // fail closed rather than publish a report with ambiguous identity.
    let engine_identity = EngineIdentity::measure(&engine_name, engine_path)?;
    let suite_name = suite_path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("suite")
        .to_owned();
    let suite_identity = SuiteIdentity::measure(&suite_name, suite_path, &ids)?;
    // Harness (git) identity is best-effort evidence; unavailability is
    // recorded honestly instead of fabricating an ambiguous short SHA.
    let harness_identity = HarnessIdentity::inspect();
    let worker_identities: Vec<WorkerIdentity> = (0..worker_count)
        .map(|index| WorkerIdentity {
            index: index as u32,
            engine_name: engine_name.clone(),
        })
        .collect();

    let started = Instant::now();
    let next = AtomicUsize::new(0);
    let outcomes = Mutex::new(Vec::with_capacity(puzzles.len()));

    thread::scope(|scope| {
        for (worker_index, mut engine) in engines.into_iter().enumerate() {
            let next = &next;
            let outcomes = &outcomes;
            let puzzles = &puzzles;
            scope.spawn(move || {
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some(puzzle) = puzzles.get(index) else {
                        break;
                    };
                    let puzzle_started = Instant::now();
                    let mut outcome = run_puzzle(&mut engine, puzzle, nodes, hash, 1);
                    // Diagnostic metadata only; never affects semantic outcome.
                    outcome.wall_ms = puzzle_started
                        .elapsed()
                        .as_millis()
                        .min(u128::from(u64::MAX)) as u64;
                    outcome.worker = Some(worker_index as u32);
                    if let Some(error) = outcome.error.take() {
                        outcome.error = Some(error.with_worker(worker_index as u32));
                    }
                    outcomes
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .push(outcome);
                }
            });
        }
    });

    let elapsed_ms = started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
    let outcomes = outcomes
        .into_inner()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let context = ReportContext {
        engine_name,
        engine_identity,
        harness_identity,
        suite_identity,
        suite: suite_name,
        budget: Budget {
            kind: "nodes".to_owned(),
            value: nodes,
        },
        worker_count: worker_count as u32,
        workers: worker_identities,
        total_wall_ms: elapsed_ms,
    };
    let report = Report::new(context, outcomes)?;
    report.write_json(output)?;
    Ok(report)
}

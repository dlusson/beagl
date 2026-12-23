use std::error::Error;
use std::io;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Instant;

use crate::puzzle::{read_suite, run_puzzle};
use crate::report::Report;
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
    let worker_count = workers.max(1);
    let mut engines = Vec::with_capacity(worker_count);
    for _ in 0..worker_count {
        engines.push(UciEngine::new(engine_path)?);
    }
    let engine_name = engines
        .first()
        .map(|engine| engine.name.clone())
        .unwrap_or_else(|| "unknown".to_owned());
    let started = Instant::now();
    let next = AtomicUsize::new(0);
    let outcomes = Mutex::new(Vec::with_capacity(puzzles.len()));

    thread::scope(|scope| {
        for mut engine in engines {
            let next = &next;
            let outcomes = &outcomes;
            let puzzles = &puzzles;
            scope.spawn(move || {
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some(puzzle) = puzzles.get(index) else {
                        break;
                    };
                    let outcome = run_puzzle(&mut engine, puzzle, nodes, hash, 1);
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
    let suite = suite_path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("suite")
        .to_owned();
    let report = Report::new(engine_name, suite, nodes, outcomes, elapsed_ms);
    report.write_json(output)?;
    Ok(report)
}

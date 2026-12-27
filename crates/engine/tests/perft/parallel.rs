//! Test-only dynamic root-subtree Perft. Production search and CLI are unchanged.

use engine::board::Board;
use engine::board::movegen::{GenMode, legal_moves, perft};
use engine::types::Move;
use std::env;
use std::ffi::OsString;
use std::io;
use std::num::NonZeroUsize;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, mpsc};
use std::thread::{self, available_parallelism};

pub const WORKER_OVERRIDE: &str = "BEAGL_PERFT_WORKERS";

// Cargo may run tests concurrently. Serialize top-level pools inside each test
// process so nested tests cannot each create a full-machine worker pool. Separate
// processes have independent gates; a subprocess launcher holds its local gate
// while the child runs a pool. Poison is explicitly recovered so one failed test
// cannot disable later fail-closed checks.
pub(crate) static POOL_GATE: Mutex<()> = Mutex::new(());

/// Optional test instrumentation. The no-op observer is statically dispatched
/// out of ordinary deep runs; observed runs exercise the same worker/channel path.
pub trait PoolObserver: Sync {
    fn pool_waiting(&self) {}
    fn pool_started(&self) {}
    fn pool_finished(&self) {}
    fn worker_started(&self, _worker: usize) {}
    fn worker_finished(&self, _worker: usize) {}
    fn task_started(&self, _worker: usize, _root_index: usize) {}
    fn result_sent(&self, _worker: usize, _task_index: usize, _emitted_index: usize) {}
}

struct NoopObserver;
impl PoolObserver for NoopObserver {}

struct PoolPermit<'a, O: PoolObserver + ?Sized> {
    _gate: MutexGuard<'a, ()>,
    observer: &'a O,
}

impl<O: PoolObserver + ?Sized> Drop for PoolPermit<'_, O> {
    fn drop(&mut self) {
        self.observer.pool_finished();
    }
}

struct WorkerPermit<'a, O: PoolObserver + ?Sized> {
    observer: &'a O,
    worker: usize,
}

impl<O: PoolObserver + ?Sized> Drop for WorkerPermit<'_, O> {
    fn drop(&mut self) {
        self.observer.worker_finished(self.worker);
    }
}

#[derive(Clone, Copy, Debug)]
pub struct RootTask {
    pub root_index: usize,
    pub mv: Move,
    pub board: Board,
    pub remaining_depth: u32,
}

#[derive(Debug, PartialEq, Eq)]
pub enum PerftError {
    InvalidWorkerCount,
    InvalidWorkerOverride,
    ParallelismUnavailable,
    WorkerPanic,
    InvalidRootIndex(usize),
    DuplicateRoot(usize),
    MissingRoot(usize),
    CountOverflow(usize),
    CountMismatch { expected: u64, actual: u64 },
}

/// Build every legal root subtree in the same stable order as move generation.
/// Board is Copy, so every worker owns its child position without shared mutation.
pub fn root_tasks(board: &Board, depth: u32) -> Vec<RootTask> {
    if depth == 0 {
        return Vec::new();
    }
    legal_moves(board, GenMode::All)
        .iter()
        .enumerate()
        .map(|(root_index, mv)| RootTask {
            root_index,
            mv: *mv,
            board: board.make_move(*mv),
            remaining_depth: depth - 1,
        })
        .collect()
}

pub fn parse_worker_count(value: &str) -> Result<usize, PerftError> {
    match value.parse::<usize>() {
        Ok(workers) if workers > 0 => Ok(workers),
        _ => Err(PerftError::InvalidWorkerOverride),
    }
}

/// Injectable platform boundary for configuration tests. An explicit override
/// does not query platform parallelism; a present override always wins, including
/// at depth zero, so invalid configuration cannot be silently ignored.
pub fn configured_workers_using<F>(
    override_value: Option<OsString>,
    available: F,
) -> Result<usize, PerftError>
where
    F: FnOnce() -> io::Result<NonZeroUsize>,
{
    match override_value {
        Some(value) => value
            .into_string()
            .map_err(|_| PerftError::InvalidWorkerOverride)
            .and_then(|value| parse_worker_count(&value)),
        None => available()
            .map(|workers| workers.get())
            .map_err(|_| PerftError::ParallelismUnavailable),
    }
}

/// `available_parallelism` accounts for platform affinity/quota information.
/// An explicit positive BEAGL_PERFT_WORKERS value overrides that default.
pub fn configured_workers() -> Result<usize, PerftError> {
    configured_workers_using(env::var_os(WORKER_OVERRIDE), available_parallelism)
}

pub fn perft_auto(board: &Board, depth: u32) -> Result<u64, PerftError> {
    perft_auto_observed(board, depth, &NoopObserver)
}

pub fn perft_auto_observed<O: PoolObserver>(
    board: &Board,
    depth: u32,
    observer: &O,
) -> Result<u64, PerftError> {
    perft_parallel_using_observed(board, depth, configured_workers()?, observer, |task| {
        perft(&task.board, task.remaining_depth)
    })
}

pub fn perft_auto_expected(board: &Board, depth: u32, expected: u64) -> Result<u64, PerftError> {
    let actual = perft_auto(board, depth)?;
    if actual == expected {
        Ok(actual)
    } else {
        Err(PerftError::CountMismatch { expected, actual })
    }
}

pub fn perft_parallel_with_workers(
    board: &Board,
    depth: u32,
    workers: usize,
) -> Result<u64, PerftError> {
    perft_parallel_using(board, depth, workers, |task| {
        perft(&task.board, task.remaining_depth)
    })
}

/// Injectable computation keeps worker-failure testing independent of production.
pub fn perft_parallel_using<F>(
    board: &Board,
    depth: u32,
    workers: usize,
    compute: F,
) -> Result<u64, PerftError>
where
    F: Fn(&RootTask) -> u64 + Sync,
{
    perft_parallel_impl(
        board,
        depth,
        workers,
        move |task| Some((task.root_index, compute(task))),
        &NoopObserver,
    )
}

pub fn perft_parallel_using_observed<F, O>(
    board: &Board,
    depth: u32,
    workers: usize,
    observer: &O,
    compute: F,
) -> Result<u64, PerftError>
where
    F: Fn(&RootTask) -> u64 + Sync,
    O: PoolObserver,
{
    perft_parallel_impl(
        board,
        depth,
        workers,
        move |task| Some((task.root_index, compute(task))),
        observer,
    )
}

/// Inject complete channel messages, including a missing message via `None`.
/// Ordinary callers use the wrappers above, which always emit their own root index.
pub fn perft_parallel_emit_using<F>(
    board: &Board,
    depth: u32,
    workers: usize,
    emit: F,
) -> Result<u64, PerftError>
where
    F: Fn(&RootTask) -> Option<(usize, u64)> + Sync,
{
    perft_parallel_impl(board, depth, workers, emit, &NoopObserver)
}

pub fn perft_parallel_emit_using_observed<F, O>(
    board: &Board,
    depth: u32,
    workers: usize,
    observer: &O,
    emit: F,
) -> Result<u64, PerftError>
where
    F: Fn(&RootTask) -> Option<(usize, u64)> + Sync,
    O: PoolObserver,
{
    perft_parallel_impl(board, depth, workers, emit, observer)
}

fn perft_parallel_impl<F, O>(
    board: &Board,
    depth: u32,
    workers: usize,
    emit: F,
    observer: &O,
) -> Result<u64, PerftError>
where
    F: Fn(&RootTask) -> Option<(usize, u64)> + Sync,
    O: PoolObserver,
{
    observer.pool_waiting();
    let gate = POOL_GATE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let _permit = PoolPermit {
        _gate: gate,
        observer,
    };
    observer.pool_started();

    // Configuration validation deliberately precedes the depth-zero fast path.
    if workers == 0 {
        return Err(PerftError::InvalidWorkerCount);
    }
    if depth == 0 {
        return Ok(1);
    }
    let tasks = root_tasks(board, depth);
    run_root_tasks(&tasks, workers, &emit, observer)
}

fn run_root_tasks<F, O>(
    tasks: &[RootTask],
    workers: usize,
    emit: &F,
    observer: &O,
) -> Result<u64, PerftError>
where
    F: Fn(&RootTask) -> Option<(usize, u64)> + Sync,
    O: PoolObserver,
{
    if tasks.is_empty() {
        return reduce_root_results(0, Vec::new());
    }

    // Extra workers are harmless, but never spawn more workers than root tasks.
    let worker_count = workers.min(tasks.len());
    let next_ticket = AtomicUsize::new(0);
    let (sender, receiver) = mpsc::channel::<(usize, u64)>();

    // Scoped threads propagate worker panics to this catch boundary. All queue
    // allocations are outside the unchanged recursive perft hot path.
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        thread::scope(|scope| {
            for worker in 0..worker_count {
                let sender = sender.clone();
                let next_ticket = &next_ticket;
                scope.spawn(move || {
                    observer.worker_started(worker);
                    let _worker_permit = WorkerPermit { observer, worker };
                    loop {
                        let ticket = next_ticket.fetch_add(1, Ordering::Relaxed);
                        if ticket >= tasks.len() {
                            break;
                        }
                        let task = &tasks[ticket];
                        debug_assert_eq!(task.root_index, ticket);
                        observer.task_started(worker, task.root_index);
                        if let Some((root_index, count)) = emit(task) {
                            sender
                                .send((root_index, count))
                                .expect("root-result receiver disappeared");
                            observer.result_sent(worker, task.root_index, root_index);
                        }
                    }
                });
            }
        });
    }));
    drop(sender);

    if outcome.is_err() {
        return Err(PerftError::WorkerPanic);
    }
    reduce_root_results(tasks.len(), receiver)
}

/// Channel arrival order is nondeterministic; reduction is always root order.
/// Every root must appear exactly once, and every addition is checked.
pub fn reduce_root_results<I>(task_count: usize, results: I) -> Result<u64, PerftError>
where
    I: IntoIterator<Item = (usize, u64)>,
{
    let mut slots = vec![None; task_count];
    for (root_index, count) in results {
        let slot = slots
            .get_mut(root_index)
            .ok_or(PerftError::InvalidRootIndex(root_index))?;
        if slot.is_some() {
            return Err(PerftError::DuplicateRoot(root_index));
        }
        *slot = Some(count);
    }

    let mut total = 0_u64;
    for (root_index, slot) in slots.into_iter().enumerate() {
        let count = slot.ok_or(PerftError::MissingRoot(root_index))?;
        total = total
            .checked_add(count)
            .ok_or(PerftError::CountOverflow(root_index))?;
    }
    Ok(total)
}

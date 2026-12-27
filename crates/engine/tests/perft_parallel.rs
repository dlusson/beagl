use engine::board::Board;
use engine::board::movegen::{GenMode, legal_moves, perft};
use std::env;
use std::ffi::OsString;
use std::io;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Barrier, Condvar, Mutex};
use std::thread::{self, available_parallelism};
use std::time::Duration;

#[cfg(unix)]
use std::os::unix::ffi::OsStringExt;

#[path = "perft/fixtures.rs"]
mod fixtures;
#[path = "perft/parallel.rs"]
pub mod parallel;

use fixtures::{SPECIAL, STANDARD};
use parallel::{
    PerftError, PoolObserver, RootTask, WORKER_OVERRIDE, configured_workers,
    configured_workers_using, parse_worker_count, perft_auto, perft_auto_expected,
    perft_auto_observed, perft_parallel_emit_using, perft_parallel_emit_using_observed,
    perft_parallel_using, perft_parallel_using_observed, perft_parallel_with_workers,
    reduce_root_results, root_tasks,
};

const EXPECT_WORKERS: &str = "BEAGL_PERFT_TEST_EXPECT_WORKERS";
const PROBE_MODE: &str = "BEAGL_PERFT_TEST_PROBE";

#[derive(Default)]
struct Observation {
    started: Vec<(usize, usize)>,
    sent: Vec<(usize, usize, usize)>,
}

#[derive(Default)]
struct RecordingObserver {
    spawned: AtomicUsize,
    active: AtomicUsize,
    max_active: AtomicUsize,
    observation: Mutex<Observation>,
}

impl RecordingObserver {
    fn spawned(&self) -> usize {
        self.spawned.load(Ordering::Relaxed)
    }

    fn active(&self) -> usize {
        self.active.load(Ordering::Relaxed)
    }

    fn max_active(&self) -> usize {
        self.max_active.load(Ordering::Relaxed)
    }

    fn started(&self) -> Vec<(usize, usize)> {
        self.observation.lock().unwrap().started.clone()
    }

    fn sent(&self) -> Vec<(usize, usize, usize)> {
        self.observation.lock().unwrap().sent.clone()
    }
}

impl PoolObserver for RecordingObserver {
    fn worker_started(&self, _worker: usize) {
        self.spawned.fetch_add(1, Ordering::Relaxed);
        let active = self.active.fetch_add(1, Ordering::Relaxed) + 1;
        self.max_active.fetch_max(active, Ordering::Relaxed);
    }

    fn worker_finished(&self, _worker: usize) {
        self.active.fetch_sub(1, Ordering::Relaxed);
    }

    fn task_started(&self, worker: usize, root_index: usize) {
        self.observation
            .lock()
            .unwrap()
            .started
            .push((worker, root_index));
    }

    fn result_sent(&self, worker: usize, task_index: usize, emitted_index: usize) {
        self.observation
            .lock()
            .unwrap()
            .sent
            .push((worker, task_index, emitted_index));
    }
}

fn board(fen: &str) -> Board {
    Board::from_fen(fen).unwrap()
}

fn two_root_board() -> Board {
    let case = SPECIAL
        .iter()
        .find(|case| case.name == "align-horizontal")
        .unwrap();
    assert_eq!(case.counts[0], 2);
    board(case.fen)
}

fn assert_parallel_eq(fen: &str, depth: u32, workers: usize) {
    let board = board(fen);
    let sequential = perft(&board, depth);
    let parallel = perft_parallel_with_workers(&board, depth, workers).unwrap();
    assert_eq!(
        parallel, sequential,
        "workers={workers} depth={depth} fen={fen}"
    );
}

fn assert_roots_once(observer: &RecordingObserver, task_count: usize) {
    let expected = (0..task_count).collect::<Vec<_>>();
    let mut started = observer
        .started()
        .into_iter()
        .map(|(_, root)| root)
        .collect::<Vec<_>>();
    started.sort_unstable();
    assert_eq!(started, expected);

    let sent = observer.sent();
    assert_eq!(sent.len(), task_count);
    let mut sent_roots = Vec::with_capacity(task_count);
    for (_, task_index, emitted_index) in sent {
        assert_eq!(task_index, emitted_index);
        sent_roots.push(task_index);
    }
    sent_roots.sort_unstable();
    assert_eq!(sent_roots, expected);
}

#[test]
fn one_worker_matches_sequential_at_multiple_depths() {
    for case in STANDARD {
        for depth in 1..=4 {
            assert_parallel_eq(case.fen, depth, 1);
        }
    }
}

#[test]
fn multiple_workers_match_sequential_and_repeated_runs() {
    for case in STANDARD {
        for depth in 2..=4 {
            for workers in [2, 4] {
                assert_parallel_eq(case.fen, depth, workers);
            }
        }
    }
    for _ in 0..3 {
        for workers in [1, 2, 3, 4] {
            assert_parallel_eq(STANDARD[1].fen, 3, workers);
        }
    }
}

#[test]
fn more_workers_than_tasks_and_terminal_positions_are_exact() {
    assert_parallel_eq(STANDARD[0].fen, 1, 64);
    assert_parallel_eq(STANDARD[1].fen, 1, 64);

    // Stalemate and checkmate have no legal root tasks and must reduce to zero.
    for fen in [
        "7k/5Q2/6K1/8/8/8/8/8 b - - 0 1",
        "7k/6Q1/6K1/8/8/8/8/8 b - - 0 1",
    ] {
        let board = board(fen);
        assert!(legal_moves(&board, GenMode::All).is_empty());
        assert_eq!(perft(&board, 1), 0);
        assert_eq!(perft_parallel_with_workers(&board, 1, 8), Ok(0));
        assert_eq!(perft_parallel_with_workers(&board, 3, 8), Ok(0));
    }

    assert_eq!(
        perft_parallel_with_workers(&Board::startpos(), 2, 0),
        Err(PerftError::InvalidWorkerCount)
    );
}

#[test]
fn depth_zero_configuration_precedence_is_explicit() {
    let terminal = board("7k/5Q2/6K1/8/8/8/8/8 b - - 0 1");
    for board in [Board::startpos(), terminal] {
        for workers in [1, 64] {
            assert_eq!(perft_parallel_with_workers(&board, 0, workers), Ok(1));
        }
        assert_eq!(
            perft_parallel_with_workers(&board, 0, 0),
            Err(PerftError::InvalidWorkerCount)
        );
        assert_eq!(
            perft_parallel_with_workers(&board, 1, 0),
            Err(PerftError::InvalidWorkerCount)
        );
    }
    // Invalid present overrides also win over depth zero in the subprocess matrix.
}

#[test]
fn every_special_move_case_matches_sequential() {
    for case in SPECIAL {
        for (index, expected) in case.counts.iter().enumerate() {
            let depth = index as u32 + 1;
            let board = board(case.fen);
            assert_eq!(perft(&board, depth), *expected, "fen={}", case.fen);
            for workers in [1, 3] {
                assert_eq!(
                    perft_parallel_with_workers(&board, depth, workers),
                    Ok(*expected),
                    "workers={workers} depth={depth} fen={}",
                    case.fen
                );
            }
        }
    }
}

#[test]
fn root_coverage_is_complete_for_every_standard_fen() {
    for case in STANDARD {
        let board = board(case.fen);
        let moves = legal_moves(&board, GenMode::All);
        let tasks = root_tasks(&board, 3);
        assert_eq!(tasks.len(), moves.len(), "fen={}", case.fen);
        for (index, (task, mv)) in tasks.iter().zip(moves.iter()).enumerate() {
            assert_eq!(task.root_index, index);
            assert_eq!(task.mv, *mv);
            assert_eq!(task.board, board.make_move(*mv));
            assert_eq!(task.remaining_depth, 2);
        }
        assert_eq!(
            perft_parallel_with_workers(&board, 3, 3),
            Ok(perft(&board, 3)),
            "fen={}",
            case.fen
        );
    }
}

#[test]
fn reduction_is_deterministic_and_fail_closed() {
    assert_eq!(reduce_root_results(3, [(2, 30), (0, 10), (1, 20)]), Ok(60));
    assert_eq!(reduce_root_results(0, []), Ok(0));
    assert_eq!(
        reduce_root_results(2, [(0, 10)]),
        Err(PerftError::MissingRoot(1))
    );
    assert_eq!(
        reduce_root_results(2, [(0, 10), (0, 20)]),
        Err(PerftError::DuplicateRoot(0))
    );
    assert_eq!(
        reduce_root_results(2, [(2, 10)]),
        Err(PerftError::InvalidRootIndex(2))
    );
    assert_eq!(
        reduce_root_results(2, [(0, u64::MAX), (1, 1)]),
        Err(PerftError::CountOverflow(1))
    );
}

#[test]
fn runner_channel_faults_are_fail_closed() {
    let board = two_root_board();
    assert_eq!(
        perft_parallel_emit_using(&board, 1, 2, |task| {
            (task.root_index != 0).then_some((task.root_index, 1))
        }),
        Err(PerftError::MissingRoot(0))
    );
    assert_eq!(
        perft_parallel_emit_using(&board, 1, 2, |task| {
            let emitted = if task.root_index == 0 {
                1
            } else {
                task.root_index
            };
            Some((emitted, 1))
        }),
        Err(PerftError::DuplicateRoot(1))
    );
    assert_eq!(
        perft_parallel_emit_using(&board, 1, 2, |task| {
            let emitted = if task.root_index == 0 {
                2
            } else {
                task.root_index
            };
            Some((emitted, 1))
        }),
        Err(PerftError::InvalidRootIndex(2))
    );
    assert_eq!(
        perft_parallel_using(&board, 1, 2, |_| u64::MAX),
        Err(PerftError::CountOverflow(1))
    );
}

#[derive(Default)]
struct SendOrderState {
    sent: Vec<usize>,
    root_one_sent: bool,
}

struct SendOrderObserver {
    state: Arc<(Mutex<SendOrderState>, Condvar)>,
}

impl PoolObserver for SendOrderObserver {
    fn result_sent(&self, _worker: usize, _task_index: usize, emitted_index: usize) {
        let (lock, changed) = &*self.state;
        let mut state = lock.lock().unwrap();
        state.sent.push(emitted_index);
        if emitted_index == 1 {
            state.root_one_sent = true;
            changed.notify_all();
        }
    }
}

#[test]
fn runner_reduction_uses_root_order_after_out_of_order_delivery() {
    let board = two_root_board();
    let state = Arc::new((Mutex::new(SendOrderState::default()), Condvar::new()));
    let observer = SendOrderObserver {
        state: Arc::clone(&state),
    };
    let compute_state = Arc::clone(&state);
    let result = perft_parallel_emit_using_observed(&board, 1, 2, &observer, move |task| {
        if task.root_index == 0 {
            let (lock, changed) = &*compute_state;
            let mut state = lock.lock().unwrap();
            while !state.root_one_sent {
                let (next, timeout) = changed
                    .wait_timeout(state, Duration::from_secs(10))
                    .unwrap();
                state = next;
                assert!(!timeout.timed_out(), "root 1 was not delivered");
            }
            Some((0, 1))
        } else {
            Some((1, u64::MAX))
        }
    });
    // Root 1 arrives first, but root-order addition reports overflow at root 1:
    // root 0's count of 1 is added before root 1's u64::MAX.
    assert_eq!(result, Err(PerftError::CountOverflow(1)));
    let (lock, _) = &*state;
    assert_eq!(lock.lock().unwrap().sent, vec![1, 0]);
}

#[test]
fn mismatch_is_an_error() {
    assert_eq!(
        perft_auto_expected(&Board::startpos(), 2, 401),
        Err(PerftError::CountMismatch {
            expected: 401,
            actual: 400
        })
    );
}

#[test]
fn worker_override_parser_rejects_invalid_values() {
    for value in ["", "0", "-1", "abc", "1.5", " 2"] {
        assert_eq!(
            parse_worker_count(value),
            Err(PerftError::InvalidWorkerOverride),
            "value={value:?}"
        );
    }
    assert_eq!(parse_worker_count("1"), Ok(1));
    assert_eq!(parse_worker_count("6"), Ok(6));
}

#[test]
fn parallelism_failure_and_override_precedence_are_injected() {
    assert_eq!(
        configured_workers_using(None, || {
            Err(io::Error::other("injected parallelism failure"))
        }),
        Err(PerftError::ParallelismUnavailable)
    );
    assert_eq!(
        configured_workers_using(Some(OsString::from("3")), || {
            panic!("an explicit override must not query available_parallelism")
        }),
        Ok(3)
    );
}

#[test]
fn worker_override_probe() {
    let Ok(mode) = env::var(PROBE_MODE) else {
        return;
    };
    match mode.as_str() {
        "override" | "default" => {
            let expected = env::var(EXPECT_WORKERS).unwrap().parse::<usize>().unwrap();
            let configured = configured_workers().unwrap();
            assert_eq!(configured, expected);
            let observer = RecordingObserver::default();
            let nodes = perft_auto_observed(&Board::startpos(), 2, &observer).unwrap();
            assert_eq!(nodes, 400);
            let spawned = observer.spawned();
            assert_eq!(spawned, expected.min(20));
            let max_active = observer.max_active();
            assert!(max_active > 0 && max_active <= spawned);
            assert_eq!(observer.active(), 0);
            println!(
                "mode={mode} configured={configured} spawned={spawned} max_active={max_active} nodes={nodes}"
            );
        }
        "invalid-zero" | "invalid-text" | "non-unicode" => {
            assert_eq!(
                perft_auto(&Board::startpos(), 0),
                Err(PerftError::InvalidWorkerOverride)
            );
            println!("mode={mode} depth0_error=InvalidWorkerOverride");
        }
        _ => panic!("unknown probe mode {mode}"),
    }
}

#[test]
fn available_parallelism_and_override_are_honored_in_subprocesses() {
    if env::var_os(PROBE_MODE).is_some() {
        return;
    }
    let available = available_parallelism().unwrap().get();
    let override_workers = if available == 1 { 2 } else { 1 };
    assert_ne!(override_workers, available);
    let executable = env::current_exe().unwrap();

    // The child has an independent gate. Holding the parent gate prevents its
    // other tests from overlapping this child's real worker pool.
    let _gate = parallel::POOL_GATE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    for mode in [
        "override",
        "default",
        "invalid-zero",
        "invalid-text",
        "non-unicode",
    ] {
        if mode == "non-unicode" && !cfg!(unix) {
            continue;
        }
        let mut command = Command::new(&executable);
        command
            .arg("worker_override_probe")
            .arg("--exact")
            .arg("--nocapture")
            .env(PROBE_MODE, mode)
            .env_remove(WORKER_OVERRIDE)
            .env_remove(EXPECT_WORKERS);
        match mode {
            "override" => {
                command
                    .env(WORKER_OVERRIDE, override_workers.to_string())
                    .env(EXPECT_WORKERS, override_workers.to_string());
            }
            "default" => {
                command.env(EXPECT_WORKERS, available.to_string());
            }
            "invalid-zero" => {
                command.env(WORKER_OVERRIDE, "0");
            }
            "invalid-text" => {
                command.env(WORKER_OVERRIDE, "abc");
            }
            "non-unicode" => {
                #[cfg(unix)]
                command.env(WORKER_OVERRIDE, OsString::from_vec(vec![b'x', 0x80]));
            }
            _ => unreachable!(),
        }
        let output = command.output().unwrap();
        assert!(
            output.status.success(),
            "mode={mode} stdout={} stderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        if mode == "override" || mode == "default" {
            let expected = if mode == "override" {
                override_workers
            } else {
                available
            };
            let spawned = expected.min(20);
            let prefix = format!("mode={mode} configured={expected} spawned={spawned} max_active=");
            assert!(stdout.contains(&prefix), "mode={mode} stdout={stdout}");
            assert!(stdout.contains("nodes=400"), "mode={mode} stdout={stdout}");
        } else {
            let expected = format!("mode={mode} depth0_error=InvalidWorkerOverride");
            assert!(stdout.contains(&expected), "mode={mode} stdout={stdout}");
        }
    }
}

#[test]
fn worker_cap_max_active_and_one_worker_are_observed() {
    let board = Board::startpos();
    let task_count = root_tasks(&board, 1).len();
    assert_eq!(task_count, 20);
    let barrier = Barrier::new(task_count);
    let observer = RecordingObserver::default();
    assert_eq!(
        perft_parallel_using_observed(&board, 1, 64, &observer, |_| {
            let _ = barrier.wait();
            1
        }),
        Ok(20)
    );
    assert_eq!(observer.spawned(), task_count);
    assert_eq!(observer.max_active(), task_count);
    assert_eq!(observer.active(), 0);
    assert_roots_once(&observer, task_count);

    let observer = RecordingObserver::default();
    assert_eq!(
        perft_parallel_using_observed(&board, 2, 1, &observer, |task| {
            perft(&task.board, task.remaining_depth)
        }),
        Ok(400)
    );
    assert_eq!(observer.spawned(), 1);
    assert_eq!(observer.max_active(), 1);
    assert_eq!(observer.active(), 0);
    assert_roots_once(&observer, task_count);
}

#[derive(Default)]
struct DynamicState {
    root_zero_started: bool,
    later_finished: usize,
}

#[test]
fn dynamic_tickets_allow_one_worker_to_pass_a_blocked_root() {
    let board = Board::startpos();
    let task_count = root_tasks(&board, 1).len();
    let state = Arc::new((Mutex::new(DynamicState::default()), Condvar::new()));
    let compute_state = Arc::clone(&state);
    let observer = RecordingObserver::default();
    let result = perft_parallel_using_observed(&board, 1, 2, &observer, move |task| {
        let (lock, changed) = &*compute_state;
        let mut state = lock.lock().unwrap();
        if task.root_index == 0 {
            state.root_zero_started = true;
            changed.notify_all();
            while state.later_finished + 1 < task_count {
                let (next, timeout) = changed
                    .wait_timeout(state, Duration::from_secs(10))
                    .unwrap();
                state = next;
                assert!(!timeout.timed_out(), "later roots made no progress");
            }
        } else {
            while !state.root_zero_started {
                let (next, timeout) = changed
                    .wait_timeout(state, Duration::from_secs(10))
                    .unwrap();
                state = next;
                assert!(!timeout.timed_out(), "root 0 did not start");
            }
            state.later_finished += 1;
            changed.notify_all();
        }
        1
    });
    assert_eq!(result, Ok(20));
    assert_eq!(observer.spawned(), 2);
    assert_eq!(observer.max_active(), 2);
    assert_roots_once(&observer, task_count);

    // Root 0 remains blocked until every other root finishes, so its worker
    // cannot also have executed any other root. Static contiguous or striped
    // partitions would block instead of allowing all later roots to finish.
    let started = observer.started();
    let root_zero_worker = started.iter().find(|(_, root)| *root == 0).unwrap().0;
    assert!(
        started
            .iter()
            .filter(|(_, root)| *root != 0)
            .all(|(worker, _)| *worker != root_zero_worker)
    );
}

#[derive(Default)]
struct GateState {
    waiting: usize,
    active: usize,
    max_active: usize,
    started: usize,
    finished: usize,
}

struct GateObserver {
    state: Arc<(Mutex<GateState>, Condvar)>,
}

impl PoolObserver for GateObserver {
    fn pool_waiting(&self) {
        let (lock, changed) = &*self.state;
        let mut state = lock.lock().unwrap();
        state.waiting += 1;
        changed.notify_all();
    }

    fn pool_started(&self) {
        let (lock, _) = &*self.state;
        let mut state = lock.lock().unwrap();
        state.active += 1;
        state.started += 1;
        state.max_active = state.max_active.max(state.active);
    }

    fn pool_finished(&self) {
        let (lock, _) = &*self.state;
        let mut state = lock.lock().unwrap();
        state.active -= 1;
        state.finished += 1;
    }
}

#[test]
fn pool_gate_excludes_overlapping_top_level_pools() {
    let board = Board::startpos();
    let state = Arc::new((Mutex::new(GateState::default()), Condvar::new()));
    let observer = GateObserver {
        state: Arc::clone(&state),
    };
    let compute_state = Arc::clone(&state);
    let compute = |_task: &RootTask| {
        let (lock, changed) = &*compute_state;
        let mut state = lock.lock().unwrap();
        while state.waiting < 2 {
            let (next, timeout) = changed
                .wait_timeout(state, Duration::from_secs(10))
                .unwrap();
            state = next;
            assert!(!timeout.timed_out(), "second pool did not wait");
        }
        1
    };

    thread::scope(|scope| {
        for _ in 0..2 {
            let board = &board;
            let observer = &observer;
            let compute = &compute;
            scope.spawn(move || {
                assert_eq!(
                    perft_parallel_using_observed(board, 1, 1, observer, compute),
                    Ok(20)
                );
            });
        }
    });

    let (lock, _) = &*state;
    let state = lock.lock().unwrap();
    assert_eq!(state.waiting, 2);
    assert_eq!(state.started, 2);
    assert_eq!(state.finished, 2);
    assert_eq!(state.active, 0);
    assert_eq!(state.max_active, 1);
}

#[test]
fn pool_gate_poison_is_reported_and_recovered() {
    let poisoned = std::panic::catch_unwind(|| {
        let _guard = parallel::POOL_GATE.lock().unwrap();
        panic!("intentional pool-gate poison");
    });
    assert!(poisoned.is_err());
    assert!(parallel::POOL_GATE.lock().is_err());
    assert_eq!(
        perft_parallel_with_workers(&Board::startpos(), 2, 2),
        Ok(400)
    );
}

#[test]
fn injected_worker_panic_is_propagated_and_next_pool_succeeds() {
    let result = perft_parallel_using(&Board::startpos(), 2, 2, |task| {
        if task.root_index == 2 {
            panic!("injected root worker failure");
        }
        perft(&task.board, task.remaining_depth)
    });
    assert_eq!(result, Err(PerftError::WorkerPanic));
    assert_eq!(
        perft_parallel_with_workers(&Board::startpos(), 2, 2),
        Ok(400)
    );
}

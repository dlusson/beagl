#![allow(dead_code)]
//
//! Shared helpers for the bounded-UCI integration tests. Each integration
//! test binary compiles this module separately, so helpers used only by
//! other binaries would otherwise trip dead_code.
//!
//! Note on `write_executable`: the root filesystem is overlayfs (Docker),
//! whose copy-up race intermittently returns ETXTBSY when a just-written
//! file is exec'd under parallel test load. Helpers therefore read the
//! file back after writing, and engine construction / bounded runs retry
//! ONLY the transient "Text file busy" error (test infrastructure, not a
//! relaxed assertion).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub mod mocks;

use bench::runner::{BoundedRun, run_benchmark_bounded};
use bench::uci::{EngineError, TimeoutConfig, UciEngine};

pub const SUITE_HEADER: &str = "PuzzleId,FEN,Moves,Rating,RatingDeviation,Popularity,NbPlays,Themes,GameUrl,OpeningTags,DailyDate\n";

pub const LICHESS_FEN: &str = "r6k/pp2r2p/4Rp1Q/3p4/8/1N1P2R1/PqP2bPP/7K b - - 0 24";
/// Back-rank mate puzzle: after Moves[0] g8h8, both a1a8 and b1b8 mate.
pub const MATE_FEN: &str = "6k1/5ppp/8/8/8/8/8/RR4K1 b - - 0 1";
/// Promotion puzzle: after h1h2, e7e8q is the solution.
pub const PROMO_FEN: &str = "8/4P3/8/8/8/8/8/K6k b - - 0 1";
/// En-passant puzzle: after d7d5, e5d6 is the solution.
pub const EP_FEN: &str = "8/3p4/8/4P3/8/8/8/K6k b - - 0 1";
/// Castling puzzle: after a8a7, e1g1 castles.
pub const CASTLE_FEN: &str = "r3k2r/8/8/8/8/8/8/R3K2R b KQkq - 0 1";
/// Mirrored back-rank mate: after Moves[0] b8a8, both h1h8 and g1g8 mate.
pub const MATE_FEN_MIRRORED: &str = "1k6/ppp5/8/8/8/8/8/1K4RR b - - 0 1";

static COUNTER: AtomicUsize = AtomicUsize::new(0);

pub struct TestDir(PathBuf);

impl TestDir {
    pub fn new() -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let count = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "beagl-bounded-it-{}-{nonce}-{count}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn write_executable(path: &Path, contents: &str) -> PathBuf {
    std::fs::write(path, contents).unwrap();
    // Read back once: forces the overlayfs copy-up to complete before exec.
    let _ = std::fs::read(path).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = std::fs::metadata(path).unwrap().permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(path, permissions).unwrap();
    }
    path.to_path_buf()
}

pub fn fast_timeouts() -> TimeoutConfig {
    TimeoutConfig {
        spawn: Duration::from_secs(5),
        handshake: Duration::from_millis(600),
        write: Duration::from_millis(300),
        ready: Duration::from_millis(600),
        search: Duration::from_millis(600),
        quit: Duration::from_millis(100),
        kill: Duration::from_secs(2),
        cleanup: Duration::from_millis(400),
    }
}

fn is_etxtbsy(message: &str) -> bool {
    message.contains("Text file busy")
}

/// Constructs an engine, retrying only the transient overlayfs ETXTBSY.
pub fn new_engine(path: &Path, timeouts: &TimeoutConfig) -> UciEngine {
    let start = Instant::now();
    loop {
        match UciEngine::new(path, timeouts) {
            Ok(engine) => return engine,
            Err(error) if is_etxtbsy(&error.message) => {
                assert!(
                    start.elapsed() < Duration::from_secs(30),
                    "ETXTBSY retry storm"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => panic!("engine construction failed: {error}"),
        }
    }
}

/// Runs a bounded benchmark, retrying only the transient overlayfs ETXTBSY
/// raised while spawning a just-written mock engine.
#[allow(clippy::too_many_arguments)]
pub fn run_bounded(
    engine: &Path,
    suite: &Path,
    nodes: u64,
    workers: usize,
    hash: u32,
    output: &Path,
    timeouts: &TimeoutConfig,
) -> BoundedRun {
    let start = Instant::now();
    loop {
        match run_benchmark_bounded(engine, suite, nodes, workers, hash, output, timeouts) {
            Ok(run) => return run,
            Err(error) if is_etxtbsy(&error.to_string()) => {
                assert!(
                    start.elapsed() < Duration::from_secs(60),
                    "ETXTBSY retry storm"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => panic!("bounded run failed: {error}"),
        }
    }
}

/// Runs a bounded benchmark expecting a structured `RunError`, retrying
/// only the transient overlayfs ETXTBSY raised while spawning a
/// just-written mock engine.
#[allow(clippy::too_many_arguments)]
pub fn run_bounded_err(
    engine: &Path,
    suite: &Path,
    nodes: u64,
    workers: usize,
    hash: u32,
    output: &Path,
    timeouts: &TimeoutConfig,
) -> bench::runner::RunError {
    let start = Instant::now();
    loop {
        match run_benchmark_bounded(engine, suite, nodes, workers, hash, output, timeouts) {
            Ok(run) => panic!("expected a run error, got clean={} ", run.clean),
            Err(error) if is_etxtbsy(&error.to_string()) => {
                assert!(
                    start.elapsed() < Duration::from_secs(60),
                    "ETXTBSY retry storm"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => return error,
        }
    }
}

pub fn render(template: &str, replacements: &[(&str, &str)]) -> String {
    let mut out = template.to_owned();
    for (key, value) in replacements {
        out = out.replace(key, value);
    }
    out
}

/// Renders a python dict literal from (key, value) string pairs.
pub fn py_dict(entries: &[(&str, &str)]) -> String {
    let inner: Vec<String> = entries
        .iter()
        .map(|(key, value)| format!("{key:?}: {value:?}"))
        .collect();
    format!("{{{}}}", inner.join(", "))
}

pub fn suite_row(id: &str, fen: &str, moves: &str) -> String {
    // 11 fields matching SUITE_HEADER (OpeningTags and DailyDate empty).
    format!("{id},{fen},{moves},1500,50,50,100,mate,https://example.invalid,,\n")
}

pub fn write_suite(dir: &Path, name: &str, rows: &[String]) -> PathBuf {
    let path = dir.join(name);
    let mut contents = String::from(SUITE_HEADER);
    for row in rows {
        contents.push_str(row);
    }
    std::fs::write(&path, contents).unwrap();
    path
}

pub fn read_pids(dir: &Path, stem: &str) -> Vec<u32> {
    let mut pids = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let name = entry.unwrap().file_name().to_string_lossy().into_owned();
        if let Some(rest) = name.strip_prefix(&format!("{stem}."))
            && let Ok(pid) = rest.parse::<u32>()
        {
            pids.push(pid);
        }
    }
    pids.sort_unstable();
    pids
}

pub fn pid_alive(pid: u32) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
}

pub fn wait_gone(pid: u32, timeout: Duration, what: &str) {
    let start = Instant::now();
    while pid_alive(pid) {
        assert!(start.elapsed() < timeout, "{what}: pid {pid} still alive");
        std::thread::sleep(Duration::from_millis(10));
    }
}

pub fn read_log(path: &Path) -> Vec<String> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

/// Fallible engine construction with the same ETXTBSY-only retry.
pub fn try_new_engine(path: &Path, timeouts: &TimeoutConfig) -> Result<UciEngine, EngineError> {
    let start = Instant::now();
    loop {
        match UciEngine::new(path, timeouts) {
            Ok(engine) => return Ok(engine),
            Err(error) if is_etxtbsy(&error.message) => {
                assert!(
                    start.elapsed() < Duration::from_secs(30),
                    "ETXTBSY retry storm"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => return Err(error),
        }
    }
}

/// Renders the parameterized mock engine into `dir` and returns its path.
pub fn mock_engine(
    dir: &TestDir,
    responses: &[(&str, &str)],
    behaviors: &[(&str, &str)],
) -> PathBuf {
    let script = render(
        crate::common::mocks::MOCK_ENGINE,
        &[
            (
                "__PIDFILE__",
                dir.path().join("engine.pid").to_str().unwrap(),
            ),
            (
                "__LOGFILE__",
                dir.path().join("engine.log").to_str().unwrap(),
            ),
            ("__RESPONSES__", &py_dict(responses)),
            ("__BEHAVIORS__", &py_dict(behaviors)),
        ],
    );
    write_executable(&dir.path().join("mock_engine.py"), &script)
}

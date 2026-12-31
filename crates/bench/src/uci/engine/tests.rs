//! Unit tests for the bounded engine: late spawn, errno injection
//! (EACCES/EPERM/ESRCH), the cleanup state machine, held pipes, and the
//! Drop backstop. All mocks are tiny shell scripts in unique temp files;
//! every case ends reaped or explicitly incomplete and no test signals an
//! unrelated process.

use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

mod constructor;
mod escalation;
mod failed_quit;
mod more;
mod observation_boundary;
mod terminal;

use super::super::config::TimeoutConfig;
use super::super::deadline::Deadline;
use super::super::engine::{CleanupOps, UciEngine};
use super::super::error::{EngineError, EngineErrors, ErrorKind, ErrorStage};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

pub(super) fn temp_script(body: &str) -> PathBuf {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let count = COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "beagl-bounded-uci-test-{}-{nonce}-{count}.sh",
        std::process::id()
    ));
    std::fs::write(&path, body).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = std::fs::metadata(&path).unwrap().permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&path, permissions).unwrap();
    }
    path
}

pub(super) fn fast_timeouts() -> TimeoutConfig {
    TimeoutConfig {
        spawn: Duration::from_millis(200),
        handshake: Duration::from_secs(2),
        write: Duration::from_millis(500),
        ready: Duration::from_secs(2),
        search: Duration::from_secs(2),
        quit: Duration::from_millis(100),
        kill: Duration::from_secs(2),
        cleanup: Duration::from_millis(400),
    }
}

/// A minimal UCI mock: handshake + readyok; behavior on `quit` is
/// substituted via `__QUIT__`.
pub(super) fn mock_engine(quit_body: &str) -> PathBuf {
    temp_script(&format!(
        "#!/bin/sh\nwhile read line; do\n  case \"$line\" in\n    uci) echo 'id name T'; echo uciok;;\n    isready) echo readyok;;\n    quit) {quit_body};;\n  esac\ndone\n"
    ))
}

pub(super) fn pid_alive(pid: u32) -> bool {
    std::path::Path::new(&format!("/proc/{pid}")).exists()
}

pub(super) fn wait_gone(pid: u32, timeout: Duration, what: &str) {
    let start = Instant::now();
    while pid_alive(pid) {
        assert!(start.elapsed() < timeout, "{what}: pid {pid} still alive");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Fake cleanup ops with injectable results; `try_wait` delegates to the
/// real child unless overridden.
pub(super) struct FakeOps {
    pub(super) kill_error: Option<i32>,
    pub(super) try_wait_error: Option<i32>,
    pub(super) try_wait_never_exits: bool,
}

impl CleanupOps for FakeOps {
    fn kill(&self, child: &mut Child) -> io::Result<()> {
        match self.kill_error {
            Some(errno) => Err(io::Error::from_raw_os_error(errno)),
            None => child.kill(),
        }
    }

    fn try_wait(&self, child: &mut Child) -> io::Result<Option<ExitStatus>> {
        if let Some(errno) = self.try_wait_error {
            return Err(io::Error::from_raw_os_error(errno));
        }
        if self.try_wait_never_exits {
            return Ok(None);
        }
        child.try_wait()
    }
}

pub(super) fn real_ops() -> Box<dyn CleanupOps> {
    Box::new(super::super::engine::RealOps)
}

/// Spawns a mock script through `/bin/sh <path>` instead of exec'ing the
/// just-written file directly: the root filesystem is overlayfs (Docker),
/// whose copy-up race intermittently returns ETXTBSY when a just-written
/// file is exec'd under parallel test load. Exec'ing /bin/sh (a stable
/// system binary) and passing the script as an argument eliminates that
/// test-infrastructure flake; production `UciEngine::new` still execs the
/// engine path directly and is covered by the integration tests.
pub(super) fn sh_spawn(path: &Path) -> io::Result<Child> {
    Command::new("/bin/sh")
        .arg(path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
}

fn sh_spawn_capturing(pid_slot: Arc<Mutex<Option<u32>>>) -> impl Fn(&Path) -> io::Result<Child> {
    move |path| {
        let child = sh_spawn(path)?;
        *pid_slot.lock().unwrap() = Some(child.id());
        Ok(child)
    }
}

/// A deadline that is deterministically already expired.
pub(super) fn expired_deadline() -> Deadline {
    let deadline = Deadline::after(Duration::ZERO);
    std::thread::sleep(Duration::from_millis(10));
    assert!(deadline.expired(), "pre-expired deadline must be expired");
    deadline
}

/// Reaps the child through std (which caches the status), so a later
/// ops `try_wait` observes the cached status deterministically.
pub(super) fn reap_via_std(child: &mut Child) -> ExitStatus {
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status,
            Ok(None) => {
                assert!(
                    start.elapsed() < Duration::from_secs(5),
                    "child did not exit"
                );
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(error) => panic!("try_wait failed: {error}"),
        }
    }
}

pub(super) const EPERM: i32 = 1;
pub(super) const EACCES: i32 = 13;
pub(super) const ESRCH: i32 = 3;

/// Shared call counters (the ops sit behind a trait object, so the
/// counters are shared through an `Arc`).
#[derive(Default)]
pub(super) struct Counters {
    pub(super) kills: AtomicUsize,
    pub(super) waits: AtomicUsize,
}

/// Cleanup ops that count kill/try_wait calls and inject errors.
pub(super) struct CountingOps {
    counters: Arc<Counters>,
    kill_error: Option<i32>,
    try_wait_error: Option<i32>,
}

impl CountingOps {
    pub(super) fn new(
        counters: Arc<Counters>,
        kill_error: Option<i32>,
        try_wait_error: Option<i32>,
    ) -> Self {
        Self {
            counters,
            kill_error,
            try_wait_error,
        }
    }
}

impl CleanupOps for CountingOps {
    fn kill(&self, child: &mut Child) -> io::Result<()> {
        self.counters.kills.fetch_add(1, Ordering::SeqCst);
        match self.kill_error {
            Some(errno) => Err(io::Error::from_raw_os_error(errno)),
            None => child.kill(),
        }
    }

    fn try_wait(&self, child: &mut Child) -> io::Result<Option<ExitStatus>> {
        self.counters.waits.fetch_add(1, Ordering::SeqCst);
        match self.try_wait_error {
            Some(errno) => Err(io::Error::from_raw_os_error(errno)),
            None => child.try_wait(),
        }
    }
}

/// Test-only COMPLETE recursive signature of one structured error
/// (terminal-error evidence assignment 1): every `EngineError` field in
/// declaration order — `stage`, `kind`, `message`, `partial_nps`, and the
/// recursive `secondaries` with their own complete fields and ordering.
/// Comparison traits are derived for this test representation ONLY; the
/// production `EngineError`/`EngineErrors` types deliberately gain no
/// `PartialEq` derive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ErrorSignature {
    stage: ErrorStage,
    kind: ErrorKind,
    message: String,
    partial_nps: Option<u64>,
    secondaries: Vec<ErrorSignature>,
}

/// Builds the complete recursive signature of one error, preserving the
/// secondary ordering at every level.
pub(super) fn error_signature(error: &EngineError) -> ErrorSignature {
    ErrorSignature {
        stage: error.stage,
        kind: error.kind,
        message: error.message.clone(),
        partial_nps: error.partial_nps,
        secondaries: error.secondaries.iter().map(error_signature).collect(),
    }
}

/// Complete recursive signature of an error collection, preserving the
/// original ordering. Shared by failed_quit.rs, terminal.rs, and
/// observation_boundary.rs; replaces their three truncated
/// stage/kind/message-only local helpers.
pub(super) fn signature(errors: &EngineErrors) -> Vec<ErrorSignature> {
    errors.errors.iter().map(error_signature).collect()
}

#[test]
fn late_spawn_is_detected_and_the_child_is_cleaned_up() {
    let script = mock_engine("exit 0");
    let pid_slot = Arc::new(Mutex::new(None));
    let slot = Arc::clone(&pid_slot);
    let mut timeouts = fast_timeouts();
    timeouts.spawn = Duration::from_millis(50);
    let spawn = move |path: &Path| {
        std::thread::sleep(Duration::from_millis(300));
        sh_spawn_capturing(Arc::clone(&slot))(path)
    };
    let started = Instant::now();
    let result = UciEngine::new_with(&script, &timeouts, real_ops(), &spawn);
    assert!(started.elapsed() < Duration::from_secs(5), "bounded");
    let error = result.expect_err("late spawn must fail");
    assert_eq!(error.stage, ErrorStage::Spawn);
    assert_eq!(error.kind, ErrorKind::Timeout);
    assert!(error.message.contains("spawn budget"), "{error}");
    let pid = pid_slot.lock().unwrap().expect("spawn captured pid");
    wait_gone(pid, Duration::from_secs(3), "late spawn cleanup");
    let _ = std::fs::remove_file(&script);
}

#[test]
fn constructor_failure_cleans_up_the_child() {
    // Spawn succeeds but the child exits immediately: the handshake fails
    // and the constructor must reap the child.
    let pid_slot = Arc::new(Mutex::new(None));
    let slot = Arc::clone(&pid_slot);
    let spawn = move |_path: &Path| {
        let child = Command::new("/bin/true")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        *slot.lock().unwrap() = Some(child.id());
        Ok(child)
    };
    let script = temp_script("#!/bin/sh\nexit 0\n");
    let result = UciEngine::new_with(&script, &fast_timeouts(), real_ops(), &spawn);
    let error = result.expect_err("EOF handshake must fail construction");
    assert!(
        error.kind == ErrorKind::Eof || error.message.contains("cleanup"),
        "{error}"
    );
    let pid = pid_slot.lock().unwrap().expect("spawn captured pid");
    wait_gone(pid, Duration::from_secs(3), "constructor failure cleanup");
    let _ = std::fs::remove_file(&script);
}

#[test]
fn drop_backstop_kills_a_running_child() {
    let script = mock_engine(": # ignore quit");
    let spawn = |path: &Path| sh_spawn(path);
    let engine = UciEngine::new_with(&script, &fast_timeouts(), real_ops(), &spawn)
        .expect("handshake succeeds");
    let pid = engine.child_id();
    assert!(pid_alive(pid));
    drop(engine);
    wait_gone(pid, Duration::from_secs(3), "drop backstop");
    let _ = std::fs::remove_file(&script);
}

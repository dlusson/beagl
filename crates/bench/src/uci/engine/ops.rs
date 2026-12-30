//! Injectable cleanup primitives, the real spawn helper, and the spawn
//! guard covering the window between `Command::spawn` returning and
//! engine ownership. The constructor and constructor-failure cleanup
//! live in [`super::construct`]; the shutdown state machine lives in
//! [`super::cleanup`].

use std::io;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::Duration;

use super::super::deadline::Deadline;
use super::super::pipe::sleep_slice;

/// POSIX `ESRCH` (3) — used to distinguish "already gone" kill results.
pub(crate) const ESRCH: i32 = 3;

/// Injectable cleanup primitives so tests can inject `EACCES`/`EPERM`/
/// `ESRCH` deterministically. Production uses [`RealOps`].
pub(crate) trait CleanupOps: Send {
    fn kill(&self, child: &mut Child) -> io::Result<()>;
    fn try_wait(&self, child: &mut Child) -> io::Result<Option<ExitStatus>>;
}

pub(crate) struct RealOps;

impl CleanupOps for RealOps {
    fn kill(&self, child: &mut Child) -> io::Result<()> {
        child.kill()
    }

    fn try_wait(&self, child: &mut Child) -> io::Result<Option<ExitStatus>> {
        child.try_wait()
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn real_spawn(path: &Path) -> io::Result<Child> {
    Command::new(path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
}

/// Best-effort guard covering every step between `spawn()` returning and
/// ownership transfer into `UciEngine`. Explicit error paths disarm it
/// only after their own bounded cleanup; the `Drop` here is the backstop
/// for unwinds and cannot report errors (every explicit constructor path
/// disarms and joins its own errors instead — see [`super::construct`]).
pub(crate) struct SpawnGuard<'a> {
    pub(crate) child: Option<Child>,
    pub(crate) ops: &'a dyn CleanupOps,
}

impl SpawnGuard<'_> {
    pub(crate) fn disarm(&mut self) -> Child {
        self.child.take().expect("guard holds the child")
    }
}

impl Drop for SpawnGuard<'_> {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = self.ops.kill(&mut child);
            let deadline = Deadline::after(Duration::from_millis(500));
            while !deadline.expired() {
                match self.ops.try_wait(&mut child) {
                    Ok(Some(_)) => break,
                    Ok(None) => sleep_slice(),
                    Err(_) => break,
                }
            }
        }
    }
}

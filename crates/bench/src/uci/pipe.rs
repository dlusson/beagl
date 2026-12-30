//! Bounded nonblocking pipe I/O (Linux `poll`-based, no pump threads).
//!
//! Both directions set `O_NONBLOCK` on the child's pipe fds and wait with
//! `poll(2)` inside one absolute deadline per operation. Partial writes,
//! `EAGAIN`, trickled bytes, and fragmented lines are handled inside the
//! deadline; nothing extends it. Line and buffer caps turn floods into
//! structured protocol errors. EOF with a partial line buffered is an
//! error — a partial line never passes.
//!
//! Non-Linux targets refuse construction with `Unsupported` rather than
//! degrading to unbounded blocking I/O.
//!
//! Submodules: [`writer`] (bounded command writes) and [`reader`]
//! (bounded line reads and the post-reap drain).

use std::io;
use std::time::Duration;

use super::deadline::Deadline;
use super::error::{EngineError, ErrorKind, ErrorStage};

pub mod reader;
pub mod writer;

pub use reader::LineReader;
pub use writer::PipeWriter;

/// Maximum raw bytes preceding the LF delimiter of one line, including
/// any CR of a CRLF pair (the CR is stripped only after the cap check).
/// The same bound applies to outgoing command lines.
pub const LINE_CAP: usize = 8 * 1024;
/// Maximum bytes buffered ahead across reads.
pub const BUFFER_CAP: usize = 64 * 1024;
/// Maximum bytes discarded by the post-reap drain before it is an error.
pub const DRAIN_CAP: u64 = 1024 * 1024;

#[cfg(target_os = "linux")]
pub(crate) fn set_nonblocking(fd: std::os::unix::io::RawFd) -> io::Result<()> {
    debug_assert!(fd >= 0, "fd must be valid before fcntl");
    // SAFETY: `fcntl` on a fd this process owns, with plain integer
    // arguments; no pointers are dereferenced.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: same as above; `O_NONBLOCK` is a plain flag value.
    let result = unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) };
    if result < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(target_os = "linux")]
pub(crate) fn poll_fd(
    fd: std::os::unix::io::RawFd,
    events: libc::c_short,
    deadline: Deadline,
    stage: ErrorStage,
    what: &str,
) -> Result<(), EngineError> {
    debug_assert!(fd >= 0, "poll fd must be valid");
    debug_assert!(
        events & (libc::POLLIN | libc::POLLOUT) != 0,
        "poll events must request readability or writability"
    );
    loop {
        let Some(remaining) = deadline.remaining() else {
            return Err(EngineError::new(
                stage,
                ErrorKind::Timeout,
                format!("timed out waiting to {what}"),
            ));
        };
        let millis = remaining.as_millis().min(i32::MAX as u128) as i32;
        debug_assert!(millis >= 0, "poll timeout must not be negative");
        let mut descriptor = libc::pollfd {
            fd,
            events,
            revents: 0,
        };
        // SAFETY: `poll` on a fd this process owns with a valid pollfd
        // struct; no pointers beyond the struct are dereferenced. The
        // debug assertions above pin fd, events, and timeout invariants.
        let result = unsafe { libc::poll(&mut descriptor, 1, millis) };
        if result < 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(EngineError::new(
                stage,
                ErrorKind::Io,
                format!("poll failed while waiting to {what}: {error}"),
            ));
        }
        if result == 0 {
            // Slice elapsed: loop re-checks the absolute deadline.
            continue;
        }
        // Readable/writable/HUP/ERR: let the actual read/write discover
        // EOF (read 0) or EPIPE instead of guessing from poll flags.
        return Ok(());
    }
}

/// Small sleep helper shared by bounded wait loops.
pub fn sleep_slice() {
    std::thread::sleep(Duration::from_millis(1));
}

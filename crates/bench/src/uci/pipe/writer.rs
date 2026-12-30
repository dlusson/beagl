//! Bounded nonblocking writer for the engine's stdin.
//!
//! Every command line is bounded and validated **before** any allocation
//! or I/O: at most [`LINE_CAP`] bytes, and no embedded CR, LF, or NUL
//! (command-injection defense). Writes then handle partial progress and
//! `EAGAIN` via `poll` inside one absolute deadline.

#[cfg(target_os = "linux")]
use std::io::{self, Write};
use std::process::ChildStdin;

use super::super::deadline::Deadline;
use super::super::error::{EngineError, ErrorKind, ErrorStage};
use super::LINE_CAP;
#[cfg(target_os = "linux")]
use super::{poll_fd, set_nonblocking};

/// Bounded nonblocking writer for the engine's stdin.
pub struct PipeWriter {
    inner: ChildStdin,
}

impl PipeWriter {
    #[cfg(target_os = "linux")]
    pub fn new(inner: ChildStdin) -> Result<Self, EngineError> {
        use std::os::unix::io::AsRawFd;
        set_nonblocking(inner.as_raw_fd()).map_err(|error| {
            EngineError::new(
                ErrorStage::Spawn,
                ErrorKind::Io,
                format!("cannot set engine stdin nonblocking: {error}"),
            )
        })?;
        Ok(Self { inner })
    }

    #[cfg(not(target_os = "linux"))]
    pub fn new(_inner: ChildStdin) -> Result<Self, EngineError> {
        Err(EngineError::unsupported(
            ErrorStage::Spawn,
            "bounded pipe I/O is only supported on Linux",
        ))
    }

    /// Validates one outgoing command line before any allocation or I/O.
    fn check_line(line: &str, stage: ErrorStage) -> Result<(), EngineError> {
        if line.len() > LINE_CAP {
            return Err(EngineError::new(
                stage,
                ErrorKind::Protocol,
                format!("command exceeds the {LINE_CAP}-byte write cap"),
            ));
        }
        if line.bytes().any(|byte| matches!(byte, b'\n' | b'\r' | 0)) {
            return Err(EngineError::new(
                stage,
                ErrorKind::Protocol,
                "command contains an embedded CR, LF, or NUL byte",
            ));
        }
        Ok(())
    }

    /// Writes one command line (LF-terminated) inside the deadline,
    /// handling partial writes and `EAGAIN` via `poll`.
    #[cfg(target_os = "linux")]
    pub fn write_line(
        &mut self,
        line: &str,
        deadline: Deadline,
        stage: ErrorStage,
    ) -> Result<(), EngineError> {
        use std::os::unix::io::AsRawFd;
        Self::check_line(line, stage)?;
        let mut bytes = line.as_bytes().to_vec();
        bytes.push(b'\n');
        let mut written = 0usize;
        while written < bytes.len() {
            if deadline.expired() {
                return Err(EngineError::new(
                    stage,
                    ErrorKind::Timeout,
                    format!("timed out writing command {line:?}"),
                ));
            }
            match self.inner.write(&bytes[written..]) {
                Ok(0) => {
                    return Err(EngineError::new(
                        stage,
                        ErrorKind::Io,
                        format!("zero-progress write of command {line:?}"),
                    ));
                }
                Ok(count) => written += count,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    poll_fd(
                        self.inner.as_raw_fd(),
                        libc::POLLOUT,
                        deadline,
                        stage,
                        "write to engine stdin",
                    )?;
                }
                Err(error) if error.kind() == io::ErrorKind::BrokenPipe => {
                    return Err(EngineError::new(
                        stage,
                        ErrorKind::Eof,
                        format!("engine closed stdin while writing {line:?}: {error}"),
                    ));
                }
                Err(error) => {
                    return Err(EngineError::new(
                        stage,
                        ErrorKind::Io,
                        format!("failed to write command {line:?}: {error}"),
                    ));
                }
            }
        }
        Ok(())
    }

    #[cfg(not(target_os = "linux"))]
    pub fn write_line(
        &mut self,
        _line: &str,
        _deadline: Deadline,
        _stage: ErrorStage,
    ) -> Result<(), EngineError> {
        Err(EngineError::unsupported(
            ErrorStage::Spawn,
            "bounded pipe I/O is only supported on Linux",
        ))
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests;

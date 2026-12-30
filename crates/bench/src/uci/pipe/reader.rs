//! Bounded nonblocking line reader for the engine's stdout, plus the
//! post-reap drain.
//!
//! The absolute deadline is checked **before** every buffered return: an
//! expired deadline never yields a line, even one already buffered.
//! [`LINE_CAP`] bounds the raw bytes preceding the LF delimiter,
//! including any CR of a CRLF pair (the CR is stripped only after the
//! cap check), so the CRLF boundary is unambiguous.

use std::io::{self, Read};
use std::process::ChildStdout;

use super::super::deadline::Deadline;
use super::super::error::{EngineError, ErrorKind, ErrorStage};
use super::{BUFFER_CAP, DRAIN_CAP, LINE_CAP};
#[cfg(target_os = "linux")]
use super::{poll_fd, set_nonblocking};

/// Bounded nonblocking line reader for the engine's stdout.
pub struct LineReader {
    inner: ChildStdout,
    buffer: Vec<u8>,
}

impl LineReader {
    #[cfg(target_os = "linux")]
    pub fn new(inner: ChildStdout) -> Result<Self, EngineError> {
        use std::os::unix::io::AsRawFd;
        set_nonblocking(inner.as_raw_fd()).map_err(|error| {
            EngineError::new(
                ErrorStage::Spawn,
                ErrorKind::Io,
                format!("cannot set engine stdout nonblocking: {error}"),
            )
        })?;
        Ok(Self {
            inner,
            buffer: Vec::new(),
        })
    }

    #[cfg(not(target_os = "linux"))]
    pub fn new(_inner: ChildStdout) -> Result<Self, EngineError> {
        Err(EngineError::unsupported(
            ErrorStage::Spawn,
            "bounded pipe I/O is only supported on Linux",
        ))
    }

    /// Reads one LF-terminated line inside the absolute deadline. The
    /// deadline is checked before every return, including buffered
    /// lines. A trailing CR before the LF is stripped (CRLF tolerated);
    /// any other CR stays in the line and fails exact matching. EOF with
    /// a partial line buffered is an error; overlong lines and floods
    /// are protocol errors.
    #[cfg(target_os = "linux")]
    pub fn read_line(
        &mut self,
        deadline: Deadline,
        stage: ErrorStage,
    ) -> Result<String, EngineError> {
        use std::os::unix::io::AsRawFd;
        loop {
            // Absolute expiry is checked BEFORE any buffered return.
            if deadline.expired() {
                return Err(EngineError::new(
                    stage,
                    ErrorKind::Timeout,
                    "timed out waiting to read from engine stdout",
                ));
            }
            if let Some(position) = self.buffer.iter().position(|byte| *byte == b'\n') {
                if position > LINE_CAP {
                    return Err(EngineError::new(
                        stage,
                        ErrorKind::Protocol,
                        format!("engine output line exceeds the {LINE_CAP}-byte cap"),
                    ));
                }
                let mut line: Vec<u8> = self.buffer.drain(..=position).collect();
                line.pop(); // LF
                if line.last() == Some(&b'\r') {
                    line.pop(); // CRLF
                }
                return String::from_utf8(line).map_err(|error| {
                    EngineError::new(
                        stage,
                        ErrorKind::Protocol,
                        format!("engine output line is not UTF-8: {error}"),
                    )
                });
            }
            if self.buffer.len() > LINE_CAP {
                return Err(EngineError::new(
                    stage,
                    ErrorKind::Protocol,
                    format!("engine output line exceeds the {LINE_CAP}-byte cap"),
                ));
            }
            poll_fd(
                self.inner.as_raw_fd(),
                libc::POLLIN,
                deadline,
                stage,
                "read from engine stdout",
            )?;
            let mut chunk = [0u8; 4096];
            match self.inner.read(&mut chunk) {
                Ok(0) => {
                    return Err(EngineError::new(
                        stage,
                        ErrorKind::Eof,
                        if self.buffer.is_empty() {
                            "engine closed stdout".to_owned()
                        } else {
                            "engine closed stdout with a partial line buffered".to_owned()
                        },
                    ));
                }
                Ok(count) => {
                    self.buffer.extend_from_slice(&chunk[..count]);
                    if self.buffer.len() > BUFFER_CAP {
                        return Err(EngineError::new(
                            stage,
                            ErrorKind::Protocol,
                            format!("engine output exceeds the {BUFFER_CAP}-byte buffer cap"),
                        ));
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => continue,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => {
                    return Err(EngineError::new(
                        stage,
                        ErrorKind::Io,
                        format!("failed to read engine stdout: {error}"),
                    ));
                }
            }
        }
    }

    #[cfg(not(target_os = "linux"))]
    pub fn read_line(
        &mut self,
        _deadline: Deadline,
        _stage: ErrorStage,
    ) -> Result<String, EngineError> {
        Err(EngineError::unsupported(
            ErrorStage::Spawn,
            "bounded pipe I/O is only supported on Linux",
        ))
    }

    /// Drains stdout to EOF inside the deadline after the leader is
    /// confirmed reaped. EOF proves every write end is closed; a timeout
    /// means some process still holds the pipe — an explicit
    /// `CleanupIncomplete` error. This is only an I/O observation: it
    /// never proves ancestry and never authorizes signaling anyone.
    ///
    /// Bytes already buffered by `read_line` count toward [`DRAIN_CAP`]
    /// together with every subsequent fd byte (parent correction 4,
    /// item 7): buffered bytes are accounted first, then discarded into
    /// the drain — never outside the accounting.
    #[cfg(target_os = "linux")]
    pub fn drain_to_eof(
        &mut self,
        deadline: Deadline,
        stage: ErrorStage,
    ) -> Result<(), EngineError> {
        let mut drained: u64 = self.buffer.len() as u64;
        self.buffer.clear();
        if drained > DRAIN_CAP {
            return Err(EngineError::new(
                stage,
                ErrorKind::Protocol,
                format!(
                    "post-reap drain exceeded the {DRAIN_CAP}-byte cap (buffered bytes included)"
                ),
            ));
        }
        loop {
            if deadline.expired() {
                return Err(EngineError::new(
                    stage,
                    ErrorKind::CleanupIncomplete,
                    "pipe remains held after leader reap (drain deadline expired); \
                     not signaling any process",
                ));
            }
            let mut chunk = [0u8; 4096];
            match self.inner.read(&mut chunk) {
                Ok(0) => return Ok(()),
                Ok(count) => {
                    drained += count as u64;
                    if drained > DRAIN_CAP {
                        return Err(EngineError::new(
                            stage,
                            ErrorKind::Protocol,
                            format!("post-reap drain exceeded the {DRAIN_CAP}-byte cap"),
                        ));
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    match poll_fd(
                        std::os::unix::io::AsRawFd::as_raw_fd(&self.inner),
                        libc::POLLIN,
                        deadline,
                        stage,
                        "drain engine stdout",
                    ) {
                        Ok(()) => {}
                        Err(error) if error.kind == ErrorKind::Timeout => {
                            return Err(EngineError::new(
                                stage,
                                ErrorKind::CleanupIncomplete,
                                "pipe remains held after leader reap (drain deadline \
                                 expired); not signaling any process",
                            ));
                        }
                        Err(error) => return Err(error),
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => {
                    return Err(EngineError::new(
                        stage,
                        ErrorKind::Io,
                        format!("failed to drain engine stdout: {error}"),
                    ));
                }
            }
        }
    }

    #[cfg(not(target_os = "linux"))]
    pub fn drain_to_eof(
        &mut self,
        _deadline: Deadline,
        _stage: ErrorStage,
    ) -> Result<(), EngineError> {
        Err(EngineError::unsupported(
            ErrorStage::Cleanup,
            "bounded pipe I/O is only supported on Linux",
        ))
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests;

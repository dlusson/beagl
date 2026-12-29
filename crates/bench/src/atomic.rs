//! Atomic report publication.
//!
//! Reports are published by writing a uniquely-named temporary file in the
//! destination's parent directory (created with `create_new`/O_EXCL), then
//! `write_all` + checked `flush` + file `fsync`, then an atomic `rename`, then
//! a parent-directory `fsync` on Unix. Every pre-rename failure leaves any
//! previous destination byte-for-byte intact and removes the temporary file.
//! A destination that is a symlink is refused rather than followed.
//!
//! All filesystem effects go through the injectable [`PublishOps`] trait so
//! failure paths are tested with explicit fake operations, never global hooks.
//! Concurrent publishers each use a unique temporary file and an atomic
//! rename, so the destination always holds one complete report (last rename
//! wins) and never a torn mix.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Injectible filesystem operations used by [`write_atomic`].
pub trait PublishOps {
    fn symlink_metadata(&self, path: &Path) -> io::Result<fs::Metadata>;
    fn create_new(&self, path: &Path) -> io::Result<File>;
    fn write_all(&self, file: &mut File, buffer: &[u8]) -> io::Result<()>;
    fn flush(&self, file: &mut File) -> io::Result<()>;
    fn sync_file(&self, file: &File) -> io::Result<()>;
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()>;
    fn sync_dir(&self, dir: &Path) -> io::Result<()>;
    fn remove_file(&self, path: &Path) -> io::Result<()>;
}

/// Real filesystem implementation of [`PublishOps`].
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemOps;

impl PublishOps for SystemOps {
    fn symlink_metadata(&self, path: &Path) -> io::Result<fs::Metadata> {
        fs::symlink_metadata(path)
    }

    fn create_new(&self, path: &Path) -> io::Result<File> {
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
    }

    fn write_all(&self, file: &mut File, buffer: &[u8]) -> io::Result<()> {
        file.write_all(buffer)
    }

    fn flush(&self, file: &mut File) -> io::Result<()> {
        file.flush()
    }

    fn sync_file(&self, file: &File) -> io::Result<()> {
        file.sync_all()
    }

    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        fs::rename(from, to)
    }

    fn sync_dir(&self, dir: &Path) -> io::Result<()> {
        #[cfg(unix)]
        {
            File::open(dir)?.sync_all()
        }
        #[cfg(not(unix))]
        {
            let _ = dir;
            Ok(())
        }
    }

    fn remove_file(&self, path: &Path) -> io::Result<()> {
        fs::remove_file(path)
    }
}

#[derive(Debug)]
pub enum PublishError {
    NoParent,
    NoFileName,
    DestinationSymlink,
    DestinationNotRegular,
    StatDestination(io::Error),
    CreateTemp(io::Error),
    TempNameExhausted,
    Serialize(String),
    Write(io::Error),
    Flush(io::Error),
    FileSync(io::Error),
    Rename(io::Error),
    DirSync(io::Error),
}

impl std::fmt::Display for PublishError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoParent => write!(formatter, "destination has no parent directory"),
            Self::NoFileName => write!(formatter, "destination has no file name"),
            Self::DestinationSymlink => {
                write!(formatter, "refusing to publish over a destination symlink")
            }
            Self::DestinationNotRegular => {
                write!(formatter, "destination exists and is not a regular file")
            }
            Self::StatDestination(error) => write!(formatter, "cannot stat destination: {error}"),
            Self::CreateTemp(error) => write!(formatter, "cannot create temporary file: {error}"),
            Self::TempNameExhausted => write!(formatter, "could not allocate a unique temp name"),
            Self::Serialize(message) => write!(formatter, "serialization failed: {message}"),
            Self::Write(error) => write!(formatter, "write failed: {error}"),
            Self::Flush(error) => write!(formatter, "flush failed: {error}"),
            Self::FileSync(error) => write!(formatter, "file fsync failed: {error}"),
            Self::Rename(error) => write!(formatter, "atomic rename failed: {error}"),
            Self::DirSync(error) => {
                write!(
                    formatter,
                    "parent directory fsync failed after rename: {error}"
                )
            }
        }
    }
}

impl std::error::Error for PublishError {}

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);
const MAX_TEMP_ATTEMPTS: usize = 128;
const MAX_TEMP_NAME: usize = 200;

fn next_temp_name(file_name: &str) -> String {
    let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos() as u64);
    // Bound the file-name portion so the temporary name stays bounded, cutting
    // only at a UTF-8 char boundary. Slicing at a non-boundary (e.g. byte 136
    // inside a multibyte codepoint) would panic, so walk back to the nearest
    // boundary; index 0 is always a boundary, so this always terminates.
    let keep = file_name.len().min(MAX_TEMP_NAME.saturating_sub(64));
    let mut boundary = keep;
    while !file_name.is_char_boundary(boundary) {
        boundary -= 1;
    }
    let truncated = &file_name[..boundary];
    format!(".{truncated}.tmp.{}.{nanos}.{counter}", std::process::id())
}

fn create_temp(
    parent: &Path,
    file_name: &str,
    ops: &dyn PublishOps,
) -> Result<(PathBuf, File), PublishError> {
    for _ in 0..MAX_TEMP_ATTEMPTS {
        let temp_path = parent.join(next_temp_name(file_name));
        match ops.create_new(&temp_path) {
            Ok(file) => return Ok((temp_path, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(PublishError::CreateTemp(error)),
        }
    }
    Err(PublishError::TempNameExhausted)
}

/// Serialize with `serialize`, then atomically publish the bytes to `path`.
///
/// A serialization failure happens before any filesystem effect, so any
/// previous destination is preserved and no temporary file is created.
pub fn publish_with<E: std::fmt::Display>(
    path: &Path,
    ops: &dyn PublishOps,
    serialize: impl FnOnce() -> Result<Vec<u8>, E>,
) -> Result<(), PublishError> {
    let bytes = serialize().map_err(|error| PublishError::Serialize(error.to_string()))?;
    write_atomic(path, &bytes, ops)
}

/// Atomically publish `contents` to `path` via the injectable `ops`.
pub fn write_atomic(
    path: &Path,
    contents: &[u8],
    ops: &dyn PublishOps,
) -> Result<(), PublishError> {
    let parent = path.parent().ok_or(PublishError::NoParent)?;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or(PublishError::NoFileName)?;

    // Refuse to follow a destination symlink; require a regular file or absent.
    match ops.symlink_metadata(path) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() {
                return Err(PublishError::DestinationSymlink);
            }
            if !metadata.is_file() {
                return Err(PublishError::DestinationNotRegular);
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(PublishError::StatDestination(error)),
    }

    let (temp_path, mut file) = create_temp(parent, file_name, ops)?;

    // Complete serialization is already in `contents`; now write + flush +
    // fsync. Any failure here is pre-rename: clean up and preserve destination.
    let write_result = ops
        .write_all(&mut file, contents)
        .map_err(PublishError::Write)
        .and_then(|()| ops.flush(&mut file).map_err(PublishError::Flush))
        .and_then(|()| ops.sync_file(&file).map_err(PublishError::FileSync));
    if let Err(error) = write_result {
        drop(file);
        let _ = ops.remove_file(&temp_path);
        return Err(error);
    }
    drop(file);

    // Atomic rename within the same parent directory.
    if let Err(error) = ops.rename(&temp_path, path) {
        let _ = ops.remove_file(&temp_path);
        return Err(PublishError::Rename(error));
    }

    // Persist the rename with a parent-directory fsync on Unix. This is a
    // post-rename failure: the new file is already in place.
    #[cfg(unix)]
    if let Err(error) = ops.sync_dir(parent) {
        return Err(PublishError::DirSync(error));
    }
    Ok(())
}

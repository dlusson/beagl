#![cfg(unix)]

mod common;

use std::cell::RefCell;
use std::fs::{self, File};
use std::io;
use std::path::Path;

use bench::atomic::{PublishError, PublishOps, SystemOps, publish_with, write_atomic};
use common::TestDir;

/// Explicit injectable operations: each method can be failed independently and
/// records the call order. No shared global hooks are used.
struct FakeOps {
    fail_create: bool,
    fail_write: bool,
    fail_flush: bool,
    fail_sync_file: bool,
    fail_rename: bool,
    fail_sync_dir: bool,
    calls: RefCell<Vec<&'static str>>,
}

impl FakeOps {
    fn new() -> Self {
        Self {
            fail_create: false,
            fail_write: false,
            fail_flush: false,
            fail_sync_file: false,
            fail_rename: false,
            fail_sync_dir: false,
            calls: RefCell::new(Vec::new()),
        }
    }

    fn calls(&self) -> Vec<&'static str> {
        self.calls.borrow().clone()
    }
}

fn injected(message: &str) -> io::Error {
    io::Error::other(message.to_owned())
}

impl PublishOps for FakeOps {
    fn symlink_metadata(&self, path: &Path) -> io::Result<fs::Metadata> {
        SystemOps.symlink_metadata(path)
    }

    fn create_new(&self, path: &Path) -> io::Result<File> {
        self.calls.borrow_mut().push("create_new");
        if self.fail_create {
            return Err(injected("injected create_new failure"));
        }
        SystemOps.create_new(path)
    }

    fn write_all(&self, file: &mut File, buffer: &[u8]) -> io::Result<()> {
        self.calls.borrow_mut().push("write_all");
        if self.fail_write {
            return Err(injected("injected write_all failure"));
        }
        SystemOps.write_all(file, buffer)
    }

    fn flush(&self, file: &mut File) -> io::Result<()> {
        self.calls.borrow_mut().push("flush");
        if self.fail_flush {
            return Err(injected("injected flush failure"));
        }
        SystemOps.flush(file)
    }

    fn sync_file(&self, file: &File) -> io::Result<()> {
        self.calls.borrow_mut().push("sync_file");
        if self.fail_sync_file {
            return Err(injected("injected sync_file failure"));
        }
        SystemOps.sync_file(file)
    }

    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        self.calls.borrow_mut().push("rename");
        if self.fail_rename {
            return Err(injected("injected rename failure"));
        }
        SystemOps.rename(from, to)
    }

    fn sync_dir(&self, dir: &Path) -> io::Result<()> {
        self.calls.borrow_mut().push("sync_dir");
        if self.fail_sync_dir {
            return Err(injected("injected sync_dir failure"));
        }
        SystemOps.sync_dir(dir)
    }

    fn remove_file(&self, path: &Path) -> io::Result<()> {
        self.calls.borrow_mut().push("remove_file");
        SystemOps.remove_file(path)
    }
}

fn temp_files(dir: &Path) -> Vec<String> {
    fs::read_dir(dir)
        .unwrap()
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains(".tmp."))
        .collect()
}

#[test]
fn happy_path_publishes_complete_file_in_order() {
    let dir = TestDir::new("atomic-happy");
    let dest = dir.path().join("report.json");
    let ops = FakeOps::new();
    write_atomic(&dest, b"hello", &ops).unwrap();
    assert_eq!(fs::read(&dest).unwrap(), b"hello");
    assert_eq!(
        ops.calls(),
        vec![
            "create_new",
            "write_all",
            "flush",
            "sync_file",
            "rename",
            "sync_dir"
        ]
    );
    assert!(temp_files(dir.path()).is_empty(), "no temp files remain");
}

#[test]
fn success_replaces_previous_destination() {
    let dir = TestDir::new("atomic-replace");
    let dest = dir.path().join("report.json");
    fs::write(&dest, b"OLD").unwrap();
    write_atomic(&dest, b"NEW-CONTENT", &SystemOps).unwrap();
    assert_eq!(fs::read(&dest).unwrap(), b"NEW-CONTENT");
}

#[test]
fn write_failure_preserves_destination_and_cleans_temp() {
    let dir = TestDir::new("atomic-write");
    let dest = dir.path().join("report.json");
    fs::write(&dest, b"OLD-BYTES").unwrap();
    let mut ops = FakeOps::new();
    ops.fail_write = true;
    assert!(matches!(
        write_atomic(&dest, b"NEW", &ops),
        Err(PublishError::Write(_))
    ));
    assert_eq!(
        fs::read(&dest).unwrap(),
        b"OLD-BYTES",
        "destination preserved"
    );
    assert!(temp_files(dir.path()).is_empty(), "temp cleaned up");
    assert!(ops.calls().contains(&"remove_file"));
}

#[test]
fn flush_failure_preserves_destination_and_cleans_temp() {
    let dir = TestDir::new("atomic-flush");
    let dest = dir.path().join("report.json");
    fs::write(&dest, b"OLD").unwrap();
    let mut ops = FakeOps::new();
    ops.fail_flush = true;
    assert!(matches!(
        write_atomic(&dest, b"NEW", &ops),
        Err(PublishError::Flush(_))
    ));
    assert_eq!(fs::read(&dest).unwrap(), b"OLD");
    assert!(temp_files(dir.path()).is_empty());
}

#[test]
fn fsync_failure_preserves_destination_and_cleans_temp() {
    let dir = TestDir::new("atomic-fsync");
    let dest = dir.path().join("report.json");
    fs::write(&dest, b"OLD").unwrap();
    let mut ops = FakeOps::new();
    ops.fail_sync_file = true;
    assert!(matches!(
        write_atomic(&dest, b"NEW", &ops),
        Err(PublishError::FileSync(_))
    ));
    assert_eq!(fs::read(&dest).unwrap(), b"OLD");
    assert!(temp_files(dir.path()).is_empty());
}

#[test]
fn rename_failure_preserves_destination_and_cleans_temp() {
    let dir = TestDir::new("atomic-rename");
    let dest = dir.path().join("report.json");
    fs::write(&dest, b"OLD").unwrap();
    let mut ops = FakeOps::new();
    ops.fail_rename = true;
    assert!(matches!(
        write_atomic(&dest, b"NEW", &ops),
        Err(PublishError::Rename(_))
    ));
    assert_eq!(
        fs::read(&dest).unwrap(),
        b"OLD",
        "rename failure preserves destination"
    );
    assert!(
        temp_files(dir.path()).is_empty(),
        "temp cleaned after rename failure"
    );
}

#[test]
fn create_failure_preserves_destination() {
    let dir = TestDir::new("atomic-create");
    let dest = dir.path().join("report.json");
    fs::write(&dest, b"OLD").unwrap();
    let mut ops = FakeOps::new();
    ops.fail_create = true;
    assert!(matches!(
        write_atomic(&dest, b"NEW", &ops),
        Err(PublishError::CreateTemp(_))
    ));
    assert_eq!(fs::read(&dest).unwrap(), b"OLD");
}

#[test]
fn dir_fsync_failure_is_reported_after_rename() {
    let dir = TestDir::new("atomic-dirsync");
    let dest = dir.path().join("report.json");
    let mut ops = FakeOps::new();
    ops.fail_sync_dir = true;
    // The rename already happened, so the new content is in place but the
    // durability error is still surfaced.
    assert!(matches!(
        write_atomic(&dest, b"NEW", &ops),
        Err(PublishError::DirSync(_))
    ));
    assert_eq!(fs::read(&dest).unwrap(), b"NEW");
}

#[test]
fn serialization_failure_preserves_destination_and_touches_no_files() {
    let dir = TestDir::new("atomic-serde");
    let dest = dir.path().join("report.json");
    fs::write(&dest, b"OLD").unwrap();
    let ops = FakeOps::new();
    let result = publish_with(&dest, &ops, || -> Result<Vec<u8>, String> {
        Err("injected serialization failure".to_owned())
    });
    assert!(matches!(result, Err(PublishError::Serialize(_))));
    assert_eq!(fs::read(&dest).unwrap(), b"OLD");
    // Serialization failed before any filesystem operation.
    assert!(
        ops.calls().is_empty(),
        "no filesystem ops on serialize failure"
    );
    assert!(temp_files(dir.path()).is_empty());
}

#[test]
fn symlink_destination_is_refused_and_target_untouched() {
    let dir = TestDir::new("atomic-symlink");
    let target = dir.path().join("target.txt");
    fs::write(&target, b"SENTINEL").unwrap();
    let dest = dir.path().join("report.json");
    std::os::unix::fs::symlink(&target, &dest).unwrap();
    let result = write_atomic(&dest, b"NEW", &SystemOps);
    assert!(matches!(result, Err(PublishError::DestinationSymlink)));
    // The symlink itself and its target are both untouched.
    assert_eq!(fs::read(&target).unwrap(), b"SENTINEL");
    assert!(
        fs::symlink_metadata(&dest)
            .unwrap()
            .file_type()
            .is_symlink(),
        "symlink not replaced"
    );
}

/// F1 regression: the reviewer's construction — a 157-byte destination name of
/// 135×`a` + `é` (2 UTF-8 bytes at offsets 135..137) + 20×`b`. The old
/// truncation point (byte 136) falls inside `é` and panicked. The fix must
/// yield a clean publish or a clean `Err`, never a panic, with no temp leak and
/// no destination damage. A same-length pure-ASCII control publishes fine.
#[test]
fn utf8_straddling_temp_name_never_panics() {
    let dir = TestDir::new("atomic-utf8");
    let name = format!("{}é{}", "a".repeat(135), "b".repeat(20));
    assert_eq!(name.len(), 157, "reviewer construction is 157 bytes");
    assert!(
        !name.is_char_boundary(136),
        "byte 136 must straddle the multibyte char for this regression"
    );
    let dest = dir.path().join(&name);
    fs::write(&dest, b"SENTINEL").unwrap();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        write_atomic(&dest, b"payload", &SystemOps)
    }));
    let publish = result.expect("F1: must never panic on a straddling UTF-8 name");
    match publish {
        Ok(()) => assert_eq!(
            fs::read(&dest).unwrap(),
            b"payload",
            "clean publish replaces the destination"
        ),
        Err(_) => assert_eq!(
            fs::read(&dest).unwrap(),
            b"SENTINEL",
            "clean Err preserves the destination"
        ),
    }
    assert!(temp_files(dir.path()).is_empty(), "no temp file leak");

    // Pure-ASCII control of the same byte length publishes without panic.
    let ascii_name = "a".repeat(157);
    let ascii_dest = dir.path().join(&ascii_name);
    let ascii_result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        write_atomic(&ascii_dest, b"payload", &SystemOps)
    }));
    assert!(ascii_result.is_ok(), "ASCII control must not panic");
    assert!(temp_files(dir.path()).is_empty(), "no temp file leak");
}

#[test]
fn concurrent_publishers_yield_one_complete_file() {
    let dir = TestDir::new("atomic-concurrent");
    let dest = dir.path().join("report.json");
    let contents_a = vec![b'A'; 4096];
    let contents_b = vec![b'B'; 4096];
    thread_scope_publish(&dest, &contents_a, &contents_b);
    let final_contents = fs::read(&dest).unwrap();
    assert!(
        final_contents == contents_a || final_contents == contents_b,
        "destination must be one complete payload, never a torn mix"
    );
    assert!(temp_files(dir.path()).is_empty(), "no temp files remain");
}

fn thread_scope_publish(dest: &Path, a: &[u8], b: &[u8]) {
    std::thread::scope(|scope| {
        scope.spawn(|| write_atomic(dest, a, &SystemOps).unwrap());
        scope.spawn(|| write_atomic(dest, b, &SystemOps).unwrap());
    });
}

#[test]
fn repeated_concurrent_publishers_never_corrupt() {
    let dir = TestDir::new("atomic-concurrent-many");
    let dest = dir.path().join("report.json");
    for round in 0..8_u8 {
        let a = vec![b'a' + round; 2048];
        let b = vec![b'z' - round; 2048];
        thread_scope_publish(&dest, &a, &b);
        let final_contents = fs::read(&dest).unwrap();
        assert!(final_contents == a || final_contents == b);
        assert!(temp_files(dir.path()).is_empty());
    }
}

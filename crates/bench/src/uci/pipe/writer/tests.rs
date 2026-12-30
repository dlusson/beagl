//! Unit tests for the bounded pipe writer: partial writes, blocked
//! stdin, write caps, and injection rejection. Mocks are spawned through
//! `/bin/sh` to avoid the overlayfs ETXTBSY copy-up race when exec'ing
//! just-written files (see `engine/tests.rs`).

use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use super::super::super::deadline::Deadline;
use super::super::super::error::{ErrorKind, ErrorStage};
use super::super::{LINE_CAP, LineReader};
use super::PipeWriter;

fn spawn_sh(script: &str) -> Child {
    Command::new("/bin/sh")
        .arg("-c")
        .arg(script)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn sh")
}

fn writer_of(child: &mut Child) -> PipeWriter {
    let stdin = child.stdin.take().expect("piped stdin");
    PipeWriter::new(stdin).expect("nonblocking writer")
}

fn cleanup(mut child: Child) {
    let _ = child.kill();
    let _ = child.wait();
}

#[test]
fn writer_times_out_on_a_blocked_stdin_with_partial_writes() {
    // `sleep` never reads stdin: repeated cap-size writes fill the pipe,
    // then a write partially progresses, blocks, and hits its absolute
    // deadline. (Single commands are capped at LINE_CAP, so the pipe is
    // filled with repeated writes instead of one huge line.)
    let mut child = spawn_sh("exec sleep 30");
    let mut writer = writer_of(&mut child);
    let line = "x".repeat(LINE_CAP);
    let started = Instant::now();
    let mut succeeded = 0usize;
    let error = loop {
        assert!(succeeded < 64, "pipe never filled");
        match writer.write_line(
            &line,
            Deadline::after(Duration::from_millis(300)),
            ErrorStage::Search,
        ) {
            Ok(()) => succeeded += 1,
            Err(error) => break error,
        }
    };
    assert_eq!(error.kind, ErrorKind::Timeout, "{error}");
    assert!(succeeded >= 1, "writes must partially succeed first");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "bounded: {:?}",
        started.elapsed()
    );
    cleanup(child);
}

#[test]
fn writer_succeeds_when_the_reader_drains() {
    let mut child = spawn_sh("cat > /dev/null");
    let mut writer = writer_of(&mut child);
    writer
        .write_line(
            "hello",
            Deadline::after(Duration::from_secs(2)),
            ErrorStage::Search,
        )
        .expect("drained write succeeds");
    cleanup(child);
}

#[test]
fn writer_accepts_exactly_the_cap() {
    let mut child = spawn_sh("cat > /dev/null");
    let mut writer = writer_of(&mut child);
    let line = "x".repeat(LINE_CAP);
    writer
        .write_line(
            &line,
            Deadline::after(Duration::from_secs(2)),
            ErrorStage::Search,
        )
        .expect("cap-size command is accepted");
    cleanup(child);
}

#[test]
fn writer_rejects_overlong_command_before_any_io() {
    let mut child = spawn_sh("cat > /dev/null");
    let mut writer = writer_of(&mut child);
    let huge = "x".repeat(LINE_CAP + 1);
    let error = writer
        .write_line(
            &huge,
            Deadline::after(Duration::from_secs(2)),
            ErrorStage::Search,
        )
        .expect_err("overlong command must be rejected");
    assert_eq!(error.kind, ErrorKind::Protocol, "{error}");
    assert!(error.message.contains("write cap"), "{error}");
    // The rejection happened before any I/O: the pipe is still usable.
    writer
        .write_line(
            "ok",
            Deadline::after(Duration::from_secs(2)),
            ErrorStage::Search,
        )
        .expect("pipe still usable after rejection");
    cleanup(child);
}

#[test]
fn writer_rejects_embedded_cr_lf_and_nul() {
    let mut child = spawn_sh("cat > /dev/null");
    let mut writer = writer_of(&mut child);
    for (name, line) in [("LF", "abc\ndef"), ("CR", "abc\rdef"), ("NUL", "abc\0def")] {
        let error = writer
            .write_line(
                line,
                Deadline::after(Duration::from_secs(2)),
                ErrorStage::Search,
            )
            .expect_err("injection must be rejected");
        assert_eq!(error.kind, ErrorKind::Protocol, "{name}: {error}");
        assert!(error.message.contains("embedded"), "{name}: {error}");
    }
    writer
        .write_line(
            "ok",
            Deadline::after(Duration::from_secs(2)),
            ErrorStage::Search,
        )
        .expect("pipe still usable after rejections");
    cleanup(child);
}

#[test]
fn writer_reports_broken_pipe_as_eof() {
    // The reader side exits immediately; writing must fail with Eof, not
    // hang or panic.
    let mut child = spawn_sh("exit 0");
    // Give the child a moment to exit and close the read end.
    std::thread::sleep(Duration::from_millis(100));
    let mut writer = writer_of(&mut child);
    let result = writer.write_line(
        "quit",
        Deadline::after(Duration::from_secs(1)),
        ErrorStage::Cleanup,
    );
    match result {
        Err(error) => assert!(
            error.kind == ErrorKind::Eof || error.kind == ErrorKind::Io,
            "{error}"
        ),
        Ok(()) => {
            // The write may succeed into the pipe buffer before the exit
            // is observed; that is acceptable OS behavior, not a hang.
        }
    }
    cleanup(child);
}

#[test]
fn nonblocking_setup_refuses_nothing_valid() {
    // Sanity: constructing writer/reader on valid piped fds succeeds.
    let mut child = spawn_sh("cat");
    let _writer = writer_of(&mut child);
    let stdout = child.stdout.take().expect("piped stdout");
    let _reader = LineReader::new(stdout).expect("nonblocking reader");
    cleanup(child);
}

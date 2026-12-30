//! Unit tests for the bounded pipe reader: fragmentation, CRLF, exact
//! LINE_CAP boundaries, EOF semantics, absolute deadlines (including
//! expiry before buffered returns), and the post-reap drain. Mocks are
//! spawned through `/bin/sh` to avoid the overlayfs ETXTBSY race.

use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use super::super::super::deadline::Deadline;
use super::super::super::error::{ErrorKind, ErrorStage};
use super::super::{BUFFER_CAP, DRAIN_CAP, LINE_CAP};
use super::LineReader;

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

fn reader_of(child: &mut Child) -> LineReader {
    let stdout = child.stdout.take().expect("piped stdout");
    LineReader::new(stdout).expect("nonblocking reader")
}

fn cleanup(mut child: Child) {
    let _ = child.kill();
    let _ = child.wait();
}

fn read(
    reader: &mut LineReader,
    millis: u64,
) -> Result<String, super::super::super::error::EngineError> {
    reader.read_line(
        Deadline::after(Duration::from_millis(millis)),
        ErrorStage::Search,
    )
}

#[test]
fn reader_handles_fragmentation_and_crlf() {
    // Bytes arrive in separate writes with delays; the line is only
    // complete at the LF, and the CR before it is stripped.
    let mut child = spawn_sh("printf 'ab'; sleep 0.05; printf 'c\\r'; sleep 0.05; printf '\\n'");
    let mut reader = reader_of(&mut child);
    let line = reader
        .read_line(
            Deadline::after(Duration::from_secs(2)),
            ErrorStage::Handshake,
        )
        .expect("fragmented CRLF line");
    assert_eq!(line, "abc");
    cleanup(child);
}

#[test]
fn reader_rejects_overlong_lines() {
    let mut child = spawn_sh("python3 -c \"print('x' * 9000)\"");
    let mut reader = reader_of(&mut child);
    let error = read(&mut reader, 5000).expect_err("overlong line must be a protocol error");
    assert_eq!(error.kind, ErrorKind::Protocol, "{error}");
    assert!(error.message.contains("cap"), "{error}");
    const { assert!(LINE_CAP < 9000 && BUFFER_CAP > LINE_CAP) };
    cleanup(child);
}

#[test]
fn line_cap_boundary_is_exact_for_lf_and_crlf() {
    // Definition: LINE_CAP bounds the raw bytes preceding the LF,
    // INCLUDING any CR of a CRLF pair (stripped only after the check).
    // (content, terminator, expected outcome)
    let cases: [(usize, &str, bool); 4] = [
        (LINE_CAP, "\\n", true),        // exactly cap + LF: accepted
        (LINE_CAP + 1, "\\n", false),   // cap+1 + LF: rejected
        (LINE_CAP - 1, "\\r\\n", true), // cap-1 + CRLF (raw = cap): accepted
        (LINE_CAP, "\\r\\n", false),    // cap + CRLF (raw = cap+1): rejected
    ];
    for (content, terminator, accepted) in cases {
        let script = format!(
            "python3 -c \"import sys; sys.stdout.write('x' * {content} + '{terminator}')\""
        );
        let mut child = spawn_sh(&script);
        let mut reader = reader_of(&mut child);
        let result = read(&mut reader, 5000);
        match (accepted, result) {
            (true, Ok(line)) => {
                // The returned line is exactly the content: the CR (when
                // present) belongs to the terminator and is stripped.
                assert_eq!(line.len(), content, "content {content} {terminator}");
                assert!(line.bytes().all(|byte| byte == b'x'));
            }
            (false, Err(error)) => {
                assert_eq!(
                    error.kind,
                    ErrorKind::Protocol,
                    "content {content} {terminator}: {error}"
                );
                assert!(error.message.contains("cap"), "{error}");
            }
            (accepted, result) => panic!(
                "content {content} terminator {terminator}: expected accepted={accepted}, got {result:?}"
            ),
        }
        cleanup(child);
    }
}

#[test]
fn expired_deadline_never_returns_a_buffered_line() {
    // Both lines arrive in one chunk; the first read leaves the second
    // line buffered. An already-expired deadline must time out instead of
    // returning the buffered line, and must not consume it.
    let mut child = spawn_sh("printf 'l1\\nl2\\n'; sleep 0.5");
    let mut reader = reader_of(&mut child);
    let first = read(&mut reader, 2000).expect("first line");
    assert_eq!(first, "l1");
    let expired = Deadline::after(Duration::from_millis(0));
    std::thread::sleep(Duration::from_millis(10));
    let error = reader
        .read_line(expired, ErrorStage::Search)
        .expect_err("expired deadline must not return a buffered line");
    assert_eq!(error.kind, ErrorKind::Timeout, "{error}");
    // The buffered line was not consumed by the failed read.
    let second = read(&mut reader, 2000).expect("buffered line survives");
    assert_eq!(second, "l2");
    cleanup(child);
}

#[test]
fn reader_eof_with_partial_line_is_an_error() {
    let mut child = spawn_sh("printf 'partial'; exit 0");
    let mut reader = reader_of(&mut child);
    let error = reader
        .read_line(
            Deadline::after(Duration::from_secs(2)),
            ErrorStage::Handshake,
        )
        .expect_err("partial line at EOF must not pass");
    assert_eq!(error.kind, ErrorKind::Eof, "{error}");
    assert!(error.message.contains("partial line"), "{error}");
    cleanup(child);
}

#[test]
fn reader_clean_eof_is_an_eof_error() {
    let mut child = spawn_sh("exit 0");
    let mut reader = reader_of(&mut child);
    let error = reader
        .read_line(
            Deadline::after(Duration::from_secs(2)),
            ErrorStage::Handshake,
        )
        .expect_err("clean EOF must be an Eof error");
    assert_eq!(error.kind, ErrorKind::Eof, "{error}");
    cleanup(child);
}

#[test]
fn trickled_bytes_do_not_extend_the_absolute_deadline() {
    // An endless byte trickle with no LF: every poll returns readable, but
    // the one absolute deadline must still fire on time.
    let mut child = spawn_sh("while true; do printf x; sleep 0.02; done");
    let mut reader = reader_of(&mut child);
    let started = Instant::now();
    let error = read(&mut reader, 300).expect_err("trickle without LF must time out");
    assert_eq!(error.kind, ErrorKind::Timeout, "{error}");
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_secs(2),
        "deadline must not be extended per byte: {elapsed:?}"
    );
    assert!(
        elapsed >= Duration::from_millis(250),
        "fired too early: {elapsed:?}"
    );
    cleanup(child);
}

#[test]
fn drain_to_eof_succeeds_when_all_writers_closed() {
    let mut child = spawn_sh("printf 'data'; exit 0");
    let mut reader = reader_of(&mut child);
    reader
        .drain_to_eof(Deadline::after(Duration::from_secs(2)), ErrorStage::Cleanup)
        .expect("closed pipe drains to EOF");
    cleanup(child);
}

#[test]
fn drain_to_eof_reports_a_held_pipe_as_cleanup_incomplete() {
    // A background child inherits stdout and holds the write end open.
    let mut child = spawn_sh("sleep 2 & exit 0");
    let mut reader = reader_of(&mut child);
    let started = Instant::now();
    let error = reader
        .drain_to_eof(
            Deadline::after(Duration::from_millis(300)),
            ErrorStage::Cleanup,
        )
        .expect_err("held pipe must be CleanupIncomplete");
    assert_eq!(error.kind, ErrorKind::CleanupIncomplete, "{error}");
    assert!(error.message.contains("pipe remains held"), "{error}");
    assert!(started.elapsed() < Duration::from_secs(2), "bounded");
    cleanup(child);
}

#[test]
fn drain_counts_buffered_bytes_toward_the_cap_exactly() {
    // Correction 4, item 7: bytes already buffered by read_line count
    // toward DRAIN_CAP together with every subsequent fd byte — buffered
    // bytes are accounted first, then discarded into the drain, never
    // outside the accounting. Exactly the cap (buffered + fd) drains
    // cleanly; cap+1 is a protocol error. The buffered amount is one
    // read chunk (4096 bytes), a realistic read_line leftover; it is
    // stuffed directly because this unit test targets the accounting
    // rule, not chunk-boundary timing.
    const BUFFERED: usize = 4096;
    let fd_bytes_exact = (DRAIN_CAP as usize) - BUFFERED;
    // Exactly the cap: buffered + fd == DRAIN_CAP -> clean EOF drain.
    let mut child = spawn_sh(&format!(
        "python3 -c \"import sys; sys.stdout.write('y' * {fd_bytes_exact})\""
    ));
    let mut reader = reader_of(&mut child);
    reader.buffer.resize(BUFFERED, b'x');
    reader
        .drain_to_eof(
            Deadline::after(Duration::from_secs(10)),
            ErrorStage::Cleanup,
        )
        .expect("exactly the cap must drain cleanly");
    assert!(
        reader.buffer.is_empty(),
        "buffered bytes were accounted, then discarded into the drain"
    );
    cleanup(child);
    // Cap + 1: one byte over the cap -> protocol error.
    let fd_bytes_over = fd_bytes_exact + 1;
    let mut child = spawn_sh(&format!(
        "python3 -c \"import sys; sys.stdout.write('y' * {fd_bytes_over})\""
    ));
    let mut reader = reader_of(&mut child);
    reader.buffer.resize(BUFFERED, b'x');
    let error = reader
        .drain_to_eof(
            Deadline::after(Duration::from_secs(10)),
            ErrorStage::Cleanup,
        )
        .expect_err("cap+1 must be a protocol error");
    assert_eq!(error.kind, ErrorKind::Protocol, "{error}");
    assert!(error.message.contains("cap"), "{error}");
    cleanup(child);
}

#![cfg(target_os = "linux")]

//! Integration tests for the bounded UCI client protocol and I/O:
//! handshake/ready/search hangs, EOF, fragmentation, trickle, partial
//! lines, whitespace and near-miss grammar, overlong output, CRLF,
//! blocked stdin, null bestmove, and exact command transcripts.
//! Every failure case is bounded and ends with the child reaped.

mod common;

use std::time::{Duration, Instant};

use bench::uci::ErrorStage;

use common::*;

fn expect_timeout(error: &bench::uci::EngineError, what: &str) {
    assert_eq!(
        error.kind,
        bench::uci::ErrorKind::Timeout,
        "{what}: {error}"
    );
}

#[test]
fn handshake_hang_times_out_bounded_and_reaps() {
    let dir = TestDir::new();
    let engine_path = mock_engine(&dir, &[], &[("uci", "hang")]);
    let started = Instant::now();
    let error = try_new_engine(&engine_path, &fast_timeouts()).expect_err("hang must fail");
    expect_timeout(&error, "handshake hang");
    assert_eq!(error.stage, ErrorStage::Handshake);
    assert!(started.elapsed() < Duration::from_secs(5), "bounded");
    for pid in read_pids(dir.path(), "engine.pid") {
        wait_gone(pid, Duration::from_secs(3), "handshake hang reap");
    }
}

#[test]
fn handshake_eof_is_a_structured_error_and_reaps() {
    let dir = TestDir::new();
    let engine_path = mock_engine(&dir, &[], &[("uci", "eof")]);
    let error = try_new_engine(&engine_path, &fast_timeouts()).expect_err("eof must fail");
    assert_eq!(error.kind, bench::uci::ErrorKind::Eof, "{error}");
    for pid in read_pids(dir.path(), "engine.pid") {
        wait_gone(pid, Duration::from_secs(3), "handshake eof reap");
    }
}

#[test]
fn handshake_partial_uciok_never_passes() {
    let dir = TestDir::new();
    let engine_path = mock_engine(&dir, &[], &[("uci", "partial")]);
    let error = try_new_engine(&engine_path, &fast_timeouts()).expect_err("partial must fail");
    expect_timeout(&error, "partial uciok");
    for pid in read_pids(dir.path(), "engine.pid") {
        wait_gone(pid, Duration::from_secs(3), "partial handshake reap");
    }
}

#[test]
fn handshake_overlong_line_is_a_protocol_error() {
    let dir = TestDir::new();
    let engine_path = mock_engine(&dir, &[], &[("uci", "overlong")]);
    let error = try_new_engine(&engine_path, &fast_timeouts()).expect_err("overlong must fail");
    assert_eq!(error.kind, bench::uci::ErrorKind::Protocol, "{error}");
    for pid in read_pids(dir.path(), "engine.pid") {
        wait_gone(pid, Duration::from_secs(3), "overlong reap");
    }
}

#[test]
fn ready_hang_times_out_bounded() {
    let dir = TestDir::new();
    let engine_path = mock_engine(&dir, &[], &[("isready", "hang")]);
    let mut engine = new_engine(&engine_path, &fast_timeouts());
    let started = Instant::now();
    let error = engine.new_game(16, 1).expect_err("ready hang must fail");
    expect_timeout(&error, "ready hang");
    assert_eq!(error.stage, ErrorStage::Ready);
    assert!(started.elapsed() < Duration::from_secs(5), "bounded");
    // The mock sleeps through quit: shutdown records the quit-deadline
    // Timeout (never erased by the successful kill escalation).
    let cleanup = engine
        .shutdown()
        .expect_err("ignored quit must be incomplete, never clean");
    assert!(cleanup.to_string().contains("quit budget"), "{cleanup}");
    for pid in read_pids(dir.path(), "engine.pid") {
        wait_gone(pid, Duration::from_secs(3), "ready hang reap");
    }
}

#[test]
fn ready_partial_line_never_passes() {
    let dir = TestDir::new();
    let engine_path = mock_engine(&dir, &[], &[("isready", "partial")]);
    let mut engine = new_engine(&engine_path, &fast_timeouts());
    let error = engine
        .new_game(16, 1)
        .expect_err("partial readyok must fail");
    expect_timeout(&error, "partial readyok");
    // The mock printed a partial line and then sleeps: shutdown records
    // the quit-deadline Timeout before kill escalation reaps it.
    let cleanup = engine
        .shutdown()
        .expect_err("ignored quit must be incomplete, never clean");
    assert!(cleanup.to_string().contains("quit budget"), "{cleanup}");
    for pid in read_pids(dir.path(), "engine.pid") {
        wait_gone(pid, Duration::from_secs(3), "partial ready reap");
    }
}

#[test]
fn ready_whitespace_variant_is_rejected_by_exact_grammar() {
    let dir = TestDir::new();
    let engine_path = mock_engine(&dir, &[], &[("isready", "whitespace")]);
    let mut engine = new_engine(&engine_path, &fast_timeouts());
    let error = engine
        .new_game(16, 1)
        .expect_err("'readyok ' must not pass exact matching");
    expect_timeout(&error, "whitespace readyok");
    engine.shutdown().expect("cleanup after whitespace");
}

#[test]
fn readyokay_near_miss_is_rejected() {
    let dir = TestDir::new();
    let engine_path = mock_engine(&dir, &[], &[("isready", "near-miss")]);
    let mut engine = new_engine(&engine_path, &fast_timeouts());
    let error = engine
        .new_game(16, 1)
        .expect_err("'readyokay' must not pass exact matching");
    expect_timeout(&error, "readyokay near-miss");
    engine.shutdown().expect("cleanup after near-miss");
}

#[test]
fn crlf_readyok_is_accepted_explicitly() {
    let dir = TestDir::new();
    let engine_path = mock_engine(&dir, &[], &[("isready", "crlf")]);
    let mut engine = new_engine(&engine_path, &fast_timeouts());
    engine.new_game(16, 1).expect("CRLF readyok accepted");
    engine.shutdown().expect("clean shutdown after CRLF");
}

#[test]
fn search_hang_times_out_bounded() {
    let dir = TestDir::new();
    let engine_path = mock_engine(&dir, &[("*", "HANG")], &[]);
    let mut engine = new_engine(&engine_path, &fast_timeouts());
    engine.new_game(16, 1).expect("new_game");
    let started = Instant::now();
    let error = engine.go_nodes(1000).expect_err("search hang must fail");
    expect_timeout(&error, "search hang");
    assert_eq!(error.stage, ErrorStage::Search);
    assert!(started.elapsed() < Duration::from_secs(5), "bounded");
    // The mock keeps sleeping through quit: the quit-deadline expiry is a
    // primary Cleanup/Timeout that the successful kill escalation never
    // erases (parent early review 2, blocker A), and the observed SIGKILL
    // status is recorded too.
    let cleanup = engine
        .shutdown()
        .expect_err("ignored quit must be incomplete, never clean");
    let text = cleanup.to_string();
    assert!(text.contains("quit budget"), "{text}");
    assert!(text.contains("non-success status"), "{text}");
    for pid in read_pids(dir.path(), "engine.pid") {
        wait_gone(pid, Duration::from_secs(3), "search hang reap");
    }
}

#[test]
fn search_eof_is_a_structured_error() {
    let dir = TestDir::new();
    let engine_path = mock_engine(&dir, &[("*", "EOF")], &[]);
    let mut engine = new_engine(&engine_path, &fast_timeouts());
    engine.new_game(16, 1).expect("new_game");
    let error = engine.go_nodes(1000).expect_err("search eof must fail");
    assert_eq!(error.kind, bench::uci::ErrorKind::Eof, "{error}");
    // The engine is dead, so the quit write fails with EPIPE. Fail-closed:
    // that write error is RECORDED as its own structured entry even though
    // the reap itself is confirmed (parent early review 2, blockers A/B).
    let cleanup = engine
        .shutdown()
        .expect_err("quit write to a dead engine is recorded");
    let text = cleanup.to_string();
    assert!(text.contains("closed stdin"), "{text}");
    assert_eq!(cleanup.errors.len(), 1, "{cleanup}");
    assert_eq!(
        cleanup.errors[0].kind,
        bench::uci::ErrorKind::Eof,
        "{cleanup}"
    );
    for pid in read_pids(dir.path(), "engine.pid") {
        wait_gone(pid, Duration::from_secs(3), "search eof reap");
    }
}

#[test]
fn search_trickle_succeeds_within_the_deadline() {
    let dir = TestDir::new();
    let engine_path = mock_engine(&dir, &[("*", "TRICKLE")], &[]);
    let mut engine = new_engine(&engine_path, &fast_timeouts());
    engine.new_game(16, 1).expect("new_game");
    let output = engine.go_nodes(1000).expect("trickled search succeeds");
    assert_eq!(output.best_move.as_deref(), Some("e2e4"));
    assert_eq!(output.nps, Some(500));
    engine.shutdown().expect("clean shutdown after trickle");
}

#[test]
fn search_null_bestmove_returns_none_for_the_puzzle_layer() {
    let dir = TestDir::new();
    let engine_path = mock_engine(&dir, &[("*", "NULL")], &[]);
    let mut engine = new_engine(&engine_path, &fast_timeouts());
    engine.new_game(16, 1).expect("new_game");
    let output = engine.go_nodes(1000).expect("null bestmove is an answer");
    assert_eq!(output.best_move, None);
    engine.shutdown().expect("clean shutdown after null");
}

#[test]
fn search_overlong_output_is_a_protocol_error() {
    let dir = TestDir::new();
    let engine_path = mock_engine(&dir, &[("*", "OVERLONG")], &[]);
    let mut engine = new_engine(&engine_path, &fast_timeouts());
    engine.new_game(16, 1).expect("new_game");
    let error = engine.go_nodes(1000).expect_err("overlong must fail");
    assert_eq!(error.kind, bench::uci::ErrorKind::Protocol, "{error}");
    engine.shutdown().expect("cleanup after overlong");
}

#[test]
fn blocked_stdin_write_times_out_bounded() {
    // After the handshake the mock stops reading stdin entirely. Commands
    // are capped at LINE_CAP, so repeated cap-size commands fill the pipe;
    // the next write partially progresses, blocks, and hits its absolute
    // write deadline.
    let dir = TestDir::new();
    let engine_path = mock_engine(&dir, &[], &[("*", "stop-reading")]);
    let mut engine = new_engine(&engine_path, &fast_timeouts());
    let line = "x".repeat(bench::uci::LINE_CAP);
    let started = Instant::now();
    let mut succeeded = 0usize;
    let error = loop {
        assert!(succeeded < 64, "pipe never filled");
        match engine.command(&line, ErrorStage::Search) {
            Ok(()) => succeeded += 1,
            Err(error) => break error,
        }
    };
    expect_timeout(&error, "blocked stdin");
    assert!(succeeded >= 1, "writes must partially succeed first");
    assert!(started.elapsed() < Duration::from_secs(5), "bounded");
    // The pipe is still full, so the quit write also blocks and is
    // recorded; kill escalation must still reap the child.
    let cleanup = engine
        .shutdown()
        .expect_err("blocked quit write is recorded");
    assert!(cleanup.to_string().contains("timed out"), "{cleanup}");
    for pid in read_pids(dir.path(), "engine.pid") {
        wait_gone(pid, Duration::from_secs(3), "blocked stdin reap");
    }
}

#[test]
fn new_game_transcript_is_exact() {
    let dir = TestDir::new();
    let engine_path = mock_engine(&dir, &[("*", "e2e4")], &[]);
    let mut engine = new_engine(&engine_path, &fast_timeouts());
    engine.new_game(16, 1).expect("new_game");
    engine
        .command("position fen startpos moves e2e4", ErrorStage::Search)
        .expect("position command");
    engine.go_nodes(12_345).expect("go");
    engine.shutdown().expect("clean shutdown");
    let log = read_log(&dir.path().join("engine.log"));
    assert_eq!(
        log,
        vec![
            "uci",
            "ucinewgame",
            "setoption name Hash value 16",
            "setoption name Threads value 1",
            "isready",
            "position fen startpos moves e2e4",
            "go nodes 12345",
            "quit",
        ],
        "exact transcript: {log:?}"
    );
}

#[test]
fn missing_engine_binary_fails_construction() {
    let dir = TestDir::new();
    let missing = dir.path().join("does-not-exist");
    let error = try_new_engine(&missing, &fast_timeouts()).expect_err("missing binary must fail");
    assert_eq!(error.stage, ErrorStage::Spawn);
    assert_eq!(error.kind, bench::uci::ErrorKind::Io);
}

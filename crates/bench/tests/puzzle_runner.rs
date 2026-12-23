#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use bench::report::Report;
use bench::runner::run_benchmark;

struct TestDir(PathBuf);

impl TestDir {
    fn new() -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("beagl-bench-test-{}-{nonce}", std::process::id()));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn runner_applies_opponent_move_and_scores_full_solution() {
    let temp = TestDir::new();
    let engine = temp.path().join("mock_engine.py");
    fs::write(&engine, MOCK_ENGINE).unwrap();
    let mut permissions = fs::metadata(&engine).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&engine, permissions).unwrap();

    let suite = temp.path().join("suite.csv");
    fs::write(&suite, PUZZLE_CSV).unwrap();
    let output = temp.path().join("report.json");
    let report = run_benchmark(&engine, &suite, 1, 1, 16, &output).unwrap();

    assert_eq!(report.engine_name, "MockBeagl");
    assert_eq!(report.summary.total_puzzles, 1);
    assert_eq!(report.summary.first_move_acc, 1.0);
    assert_eq!(report.summary.full_solve_acc, 1.0);
    assert_eq!(report.summary.move_acc, 1.0);
    assert_eq!(report.summary.avg_nps, 1000);
    assert!(report.errors.is_empty());
    assert_eq!(report.puzzle_results.get("00008"), Some(&true));

    let decoded = Report::read_json(&output).unwrap();
    assert_eq!(decoded.summary.full_solve_acc, 1.0);
    assert!(
        report
            .to_markdown()
            .contains("Full-solve accuracy | 100.00%")
    );
}

#[test]
fn runner_rejects_empty_suite_before_starting_engine() {
    let temp = TestDir::new();
    let suite = temp.path().join("empty.csv");
    fs::write(&suite, "PuzzleId,FEN,Moves,Rating,RatingDeviation,Popularity,NbPlays,Themes,GameUrl,OpeningTags,DailyDate\n").unwrap();
    let missing_engine = temp.path().join("does-not-exist");
    let error = run_benchmark(
        &missing_engine,
        &suite,
        1,
        1,
        16,
        &temp.path().join("unused.json"),
    )
    .unwrap_err();
    assert!(error.to_string().contains("no puzzles"));
}

const PUZZLE_CSV: &str = "PuzzleId,FEN,Moves,Rating,RatingDeviation,Popularity,NbPlays,Themes,GameUrl,OpeningTags,DailyDate\n00008,r6k/pp2r2p/4Rp1Q/3p4/8/1N1P2R1/PqP2bPP/7K b - - 0 24,f2g3 e6e7 b2b1 b3c1 b1c1 h6c1,1866,76,95,10675,crushing hangingPiece long middlegame,https://lichess.org/game/787zsVup/black#48,,\n";

const MOCK_ENGINE: &str = r#"#!/usr/bin/env python3
import sys

position = ""
for raw in sys.stdin:
    command = raw.strip()
    if command == "uci":
        print("id name MockBeagl", flush=True)
        print("id author Test", flush=True)
        print("uciok", flush=True)
    elif command == "isready":
        print("readyok", flush=True)
    elif command.startswith("position "):
        position = command
    elif command.startswith("go "):
        moves = position.split(" moves ", 1)[1].split()
        best = {
            ("f2g3",): "e6e7",
            ("f2g3", "e6e7", "b2b1"): "b3c1",
            ("f2g3", "e6e7", "b2b1", "b3c1", "b1c1"): "h6c1",
        }.get(tuple(moves), "a1a1")
        print(f"info depth 1 score cp 0 nodes 1 time 0 nps 1000 pv {best}", flush=True)
        print(f"bestmove {best}", flush=True)
    elif command == "quit":
        break
"#;

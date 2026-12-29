//! Shared helpers for bench integration tests (synthetic data only).

// Each integration-test crate compiles this module and uses a different subset.
#![allow(dead_code)]

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use bench::identity::{
    EngineIdentity, GitProof, HarnessIdentity, REPORT_SCHEMA, REPORT_SCHEMA_VERSION, SuiteIdentity,
    WorkerIdentity, id_set_digest,
};
use bench::puzzle::PuzzleOutcome;
use bench::report::{Budget, Report, ReportContext};

pub struct TestDir(PathBuf);

impl TestDir {
    pub fn new(tag: &str) -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("beagl-bench-{tag}-{}-{nonce}", std::process::id()));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub fn engine(name: &str, sha: &str) -> EngineIdentity {
    EngineIdentity {
        name: name.to_owned(),
        path: "/fake/engine".to_owned(),
        executable_sha256: sha.to_owned(),
        executable_size: 1024,
        available: true,
        error: String::new(),
    }
}

pub fn harness(head: &str) -> HarnessIdentity {
    HarnessIdentity {
        report_schema: REPORT_SCHEMA.to_owned(),
        report_schema_version: REPORT_SCHEMA_VERSION,
        harness_version: "bench/test".to_owned(),
        git: GitProof {
            available: true,
            repo_root: "/fake/repo".to_owned(),
            head: head.to_owned(),
            tree: format!("tree-of-{head}"),
            short_head: head.chars().take(7).collect(),
            dirty: false,
            dirty_files: Vec::new(),
            error: String::new(),
        },
    }
}

pub fn suite(name: &str, sha: &str, ids: &BTreeSet<String>) -> SuiteIdentity {
    SuiteIdentity {
        name: name.to_owned(),
        sha256: sha.to_owned(),
        size: 128,
        puzzle_count: ids.len() as u64,
        id_set_digest: id_set_digest(ids),
        available: true,
        error: String::new(),
    }
}

pub fn outcome(
    id: &str,
    first_correct: bool,
    full_solve: bool,
    tested: u64,
    correct: u64,
) -> PuzzleOutcome {
    PuzzleOutcome {
        id: id.to_owned(),
        rating: 1500,
        themes: vec!["fork".to_owned()],
        first_correct,
        full_solve,
        tested: tested as usize,
        correct: correct as usize,
        nps_total: 1000,
        nps_count: 1,
        error: None,
        worker: Some(0),
        wall_ms: 5,
    }
}

pub fn make_report(
    suite_name: &str,
    suite_sha: &str,
    nodes: u64,
    engine_sha: &str,
    head: &str,
    outcomes: Vec<PuzzleOutcome>,
) -> Report {
    let ids: BTreeSet<String> = outcomes.iter().map(|o| o.id.clone()).collect();
    let context = ReportContext {
        engine_name: "TestEngine".to_owned(),
        engine_identity: engine("TestEngine", engine_sha),
        harness_identity: harness(head),
        suite_identity: suite(suite_name, suite_sha, &ids),
        suite: suite_name.to_owned(),
        budget: Budget {
            kind: "nodes".to_owned(),
            value: nodes,
        },
        worker_count: 1,
        workers: vec![WorkerIdentity {
            index: 0,
            engine_name: "TestEngine".to_owned(),
        }],
        total_wall_ms: 50,
    };
    Report::new(context, outcomes).expect("valid synthetic report")
}

/// A minimal legacy (pre-versioning) report document matching the historical
/// `smoke_results.json` shape.
pub fn legacy_json(puzzle_results: &str, errors: &str) -> String {
    format!(
        r#"{{
  "engine_name": "Beagl",
  "git_sha": "65da4b7",
  "timestamp_utc": "2026-12-27T18:40:15Z",
  "suite": "smoke_100",
  "budget": {{ "type": "nodes", "value": 25000 }},
  "summary": {{
    "total_puzzles": 2,
    "first_move_acc": 0.5,
    "full_solve_acc": 0.5,
    "move_acc": 0.75,
    "avg_nps": 1000,
    "total_wall_ms": 10
  }},
  "by_bracket": {{ "1400-1599": {{ "solved": 1, "total": 2 }} }},
  "by_theme": {{ "fork": {{ "solved": 1, "total": 2 }} }},
  "puzzle_results": {puzzle_results},
  "errors": {errors}
}}"#
    )
}

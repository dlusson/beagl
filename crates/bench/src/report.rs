use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fmt::Write as _;
use std::fs::{self, File};
use std::path::Path;
use std::process::Command;

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::puzzle::PuzzleOutcome;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Budget {
    #[serde(rename = "type")]
    pub kind: String,
    pub value: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Bucket {
    pub solved: usize,
    pub total: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Summary {
    pub total_puzzles: usize,
    pub first_move_acc: f64,
    pub full_solve_acc: f64,
    pub move_acc: f64,
    pub avg_nps: u64,
    pub total_wall_ms: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Report {
    pub engine_name: String,
    pub git_sha: String,
    pub timestamp_utc: String,
    pub suite: String,
    pub budget: Budget,
    pub summary: Summary,
    pub by_bracket: BTreeMap<String, Bucket>,
    pub by_theme: BTreeMap<String, Bucket>,
    pub puzzle_results: BTreeMap<String, bool>,
    #[serde(default)]
    pub errors: BTreeMap<String, String>,
}

impl Report {
    pub fn new(
        engine_name: String,
        suite: String,
        nodes: u64,
        mut outcomes: Vec<PuzzleOutcome>,
        total_wall_ms: u64,
    ) -> Self {
        outcomes.sort_by(|left, right| left.id.cmp(&right.id));
        let total_puzzles = outcomes.len();
        let first_correct = outcomes
            .iter()
            .filter(|outcome| outcome.first_correct)
            .count();
        let full_solves = outcomes.iter().filter(|outcome| outcome.full_solve).count();
        let tested = outcomes.iter().map(|outcome| outcome.tested).sum();
        let correct = outcomes.iter().map(|outcome| outcome.correct).sum();
        let nps_count: usize = outcomes.iter().map(|outcome| outcome.nps_count).sum();
        let nps_total = outcomes.iter().fold(0_u64, |total, outcome| {
            total.saturating_add(outcome.nps_total)
        });

        let mut by_bracket = BTreeMap::new();
        let mut by_theme = BTreeMap::new();
        let mut puzzle_results = BTreeMap::new();
        let mut errors = BTreeMap::new();
        for outcome in &outcomes {
            by_bracket
                .entry(outcome_rated_bracket(outcome.rating))
                .or_insert_with(Bucket::default)
                .total += 1;
            if outcome.full_solve {
                by_bracket
                    .entry(outcome_rated_bracket(outcome.rating))
                    .or_insert_with(Bucket::default)
                    .solved += 1;
            }
            for theme in &outcome.themes {
                let bucket = by_theme
                    .entry(theme.clone())
                    .or_insert_with(Bucket::default);
                bucket.total += 1;
                if outcome.full_solve {
                    bucket.solved += 1;
                }
            }
            puzzle_results.insert(outcome.id.clone(), outcome.full_solve);
            if let Some(error) = &outcome.error {
                errors.insert(outcome.id.clone(), error.clone());
            }
        }

        Self {
            engine_name,
            git_sha: git_sha(),
            timestamp_utc: OffsetDateTime::now_utc()
                .format(&Rfc3339)
                .unwrap_or_else(|_| "unknown".to_owned()),
            suite,
            budget: Budget {
                kind: "nodes".to_owned(),
                value: nodes,
            },
            summary: Summary {
                total_puzzles,
                first_move_acc: ratio(first_correct, total_puzzles),
                full_solve_acc: ratio(full_solves, total_puzzles),
                move_acc: ratio(correct, tested),
                avg_nps: if nps_count == 0 {
                    0
                } else {
                    nps_total / nps_count as u64
                },
                total_wall_ms,
            },
            by_bracket,
            by_theme,
            puzzle_results,
            errors,
        }
    }

    pub fn write_json(&self, path: &Path) -> Result<(), Box<dyn Error>> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let file = File::create(path)?;
        serde_json::to_writer_pretty(file, self)?;
        Ok(())
    }

    pub fn read_json(path: &Path) -> Result<Self, Box<dyn Error>> {
        Ok(serde_json::from_reader(File::open(path)?)?)
    }

    pub fn to_markdown(&self) -> String {
        let mut output = String::new();
        let _ = writeln!(output, "# Beagl puzzle benchmark: {}", self.suite);
        let _ = writeln!(output);
        let _ = writeln!(output, "- Engine: `{}`", self.engine_name);
        let _ = writeln!(output, "- Git SHA: `{}`", self.git_sha);
        let _ = writeln!(
            output,
            "- Budget: {} {}",
            self.budget.value, self.budget.kind
        );
        let _ = writeln!(output);
        let _ = writeln!(output, "| Metric | Value |");
        let _ = writeln!(output, "|---|---:|");
        let _ = writeln!(output, "| Puzzles | {} |", self.summary.total_puzzles);
        let _ = writeln!(
            output,
            "| First-move accuracy | {:.2}% |",
            percent(self.summary.first_move_acc)
        );
        let _ = writeln!(
            output,
            "| Full-solve accuracy | {:.2}% |",
            percent(self.summary.full_solve_acc)
        );
        let _ = writeln!(
            output,
            "| Move accuracy | {:.2}% |",
            percent(self.summary.move_acc)
        );
        let _ = writeln!(output, "| Average NPS | {} |", self.summary.avg_nps);
        let _ = writeln!(
            output,
            "| Wall time (ms) | {} |",
            self.summary.total_wall_ms
        );
        let _ = writeln!(output, "| Errors | {} |", self.errors.len());
        let _ = writeln!(output);
        let _ = writeln!(output, "## By rating bracket");
        let _ = writeln!(output);
        let _ = writeln!(output, "| Bracket | Solved | Total | Accuracy |");
        let _ = writeln!(output, "|---|---:|---:|---:|");
        for (name, bucket) in &self.by_bracket {
            let _ = writeln!(
                output,
                "| {name} | {} | {} | {:.2}% |",
                bucket.solved,
                bucket.total,
                percent(ratio(bucket.solved, bucket.total))
            );
        }
        let _ = writeln!(output);
        let _ = writeln!(output, "## By theme");
        let _ = writeln!(output);
        let _ = writeln!(output, "| Theme | Solved | Total | Accuracy |");
        let _ = writeln!(output, "|---|---:|---:|---:|");
        for (name, bucket) in &self.by_theme {
            let _ = writeln!(
                output,
                "| {name} | {} | {} | {:.2}% |",
                bucket.solved,
                bucket.total,
                percent(ratio(bucket.solved, bucket.total))
            );
        }
        output
    }
}

pub fn diff_markdown(base: &Report, candidate: &Report) -> String {
    let mut output = String::new();
    let _ = writeln!(output, "# Beagl puzzle benchmark diff");
    let _ = writeln!(output);
    let _ = writeln!(output, "| Metric | Base | Candidate | Delta (pp) |");
    let _ = writeln!(output, "|---|---:|---:|---:|");
    for (name, base_value, candidate_value) in [
        (
            "First-move accuracy",
            base.summary.first_move_acc,
            candidate.summary.first_move_acc,
        ),
        (
            "Full-solve accuracy",
            base.summary.full_solve_acc,
            candidate.summary.full_solve_acc,
        ),
        (
            "Move accuracy",
            base.summary.move_acc,
            candidate.summary.move_acc,
        ),
    ] {
        let _ = writeln!(
            output,
            "| {name} | {:.2}% | {:.2}% | {:+.2} |",
            percent(base_value),
            percent(candidate_value),
            (candidate_value - base_value) * 100.0
        );
    }
    let (newly_solved, regressed) = changed_puzzles(base, candidate);
    let _ = writeln!(output);
    let _ = writeln!(output, "## Newly solved ({})", newly_solved.len());
    for id in newly_solved {
        let _ = writeln!(output, "- `{id}`");
    }
    let _ = writeln!(output);
    let _ = writeln!(output, "## Regressed ({})", regressed.len());
    for id in regressed {
        let _ = writeln!(output, "- `{id}`");
    }
    output
}

pub fn diff_json(base: &Report, candidate: &Report) -> serde_json::Value {
    let (newly_solved, regressed) = changed_puzzles(base, candidate);
    serde_json::json!({
        "base": base.git_sha,
        "candidate": candidate.git_sha,
        "first_move_delta_pp": (candidate.summary.first_move_acc - base.summary.first_move_acc) * 100.0,
        "full_solve_delta_pp": (candidate.summary.full_solve_acc - base.summary.full_solve_acc) * 100.0,
        "move_delta_pp": (candidate.summary.move_acc - base.summary.move_acc) * 100.0,
        "newly_solved": newly_solved,
        "regressed": regressed,
    })
}

fn changed_puzzles(base: &Report, candidate: &Report) -> (BTreeSet<String>, BTreeSet<String>) {
    let ids: BTreeSet<String> = base
        .puzzle_results
        .keys()
        .chain(candidate.puzzle_results.keys())
        .cloned()
        .collect();
    let mut newly_solved = BTreeSet::new();
    let mut regressed = BTreeSet::new();
    for id in ids {
        let before = base.puzzle_results.get(&id).copied().unwrap_or(false);
        let after = candidate.puzzle_results.get(&id).copied().unwrap_or(false);
        match (before, after) {
            (false, true) => {
                newly_solved.insert(id);
            }
            (true, false) => {
                regressed.insert(id);
            }
            _ => {}
        }
    }
    (newly_solved, regressed)
}

fn outcome_rated_bracket(rating: u32) -> String {
    crate::puzzle::bracket_for_rating(rating).to_owned()
}

fn ratio(part: usize, total: usize) -> f64 {
    if total == 0 {
        0.0
    } else {
        part as f64 / total as f64
    }
}

fn percent(value: f64) -> f64 {
    value * 100.0
}

fn git_sha() -> String {
    Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|sha| sha.trim().to_owned())
        .unwrap_or_else(|| "unknown".to_owned())
}

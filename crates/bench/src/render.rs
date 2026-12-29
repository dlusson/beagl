//! Markdown rendering for versioned puzzle reports.
//!
//! The legacy lines (including the single `Git SHA: `<short>`` line and the
//! metric/bracket/theme tables) are preserved byte-for-byte so existing
//! consumers keep working; new identity, per-ID outcome, and structured-error
//! sections are appended.

use std::fmt::Write as _;

use crate::report::{Report, percent, ratio};

impl Report {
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
        let _ = writeln!(
            output,
            "- Schema: `{}` v{}",
            self.schema, self.schema_version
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

        self.render_identities(&mut output);
        self.render_outcomes(&mut output);
        self.render_errors(&mut output);
        output
    }

    fn render_identities(&self, output: &mut String) {
        let _ = writeln!(output);
        let _ = writeln!(output, "## Identities");
        let _ = writeln!(output);
        let engine = &self.engine_identity;
        if engine.available {
            let _ = writeln!(
                output,
                "- Engine SHA256: `{}` (size {})",
                engine.executable_sha256, engine.executable_size
            );
        } else {
            let _ = writeln!(output, "- Engine SHA256: unavailable ({})", engine.error);
        }
        let git = &self.harness_identity.git;
        if git.available {
            let _ = writeln!(output, "- Source HEAD: `{}`", git.head);
            let _ = writeln!(output, "- Source tree: `{}`", git.tree);
            let _ = writeln!(output, "- Source dirty: `{}`", git.dirty);
        } else {
            let _ = writeln!(output, "- Source identity: unavailable ({})", git.error);
        }
        let suite = &self.suite_identity;
        if suite.available {
            let _ = writeln!(
                output,
                "- Suite SHA256: `{}` (puzzles {}, id-set `{}`)",
                suite.sha256, suite.puzzle_count, suite.id_set_digest
            );
        } else {
            let _ = writeln!(output, "- Suite identity: unavailable ({})", suite.error);
        }
        let _ = writeln!(output, "- Workers: {}", self.worker_count);
    }

    fn render_outcomes(&self, output: &mut String) {
        let _ = writeln!(output);
        let _ = writeln!(output, "## Per-puzzle outcomes (semantic)");
        let _ = writeln!(output);
        let _ = writeln!(
            output,
            "| PuzzleId | First correct | Full solve | Tested | Correct |"
        );
        let _ = writeln!(output, "|---|---|---|---:|---:|");
        for (id, record) in &self.puzzles {
            let first = record
                .first_correct
                .map_or_else(|| "n/a".to_owned(), |value| value.to_string());
            let tested = record
                .tested
                .map_or_else(|| "n/a".to_owned(), |value| value.to_string());
            let correct = record
                .correct
                .map_or_else(|| "n/a".to_owned(), |value| value.to_string());
            let _ = writeln!(
                output,
                "| `{id}` | {first} | {} | {tested} | {correct} |",
                record.full_solve
            );
        }
    }

    fn render_errors(&self, output: &mut String) {
        let mut any = false;
        for record in self.puzzles.values() {
            if record.error.is_some() {
                any = true;
                break;
            }
        }
        if !any {
            return;
        }
        let _ = writeln!(output);
        let _ = writeln!(output, "## Structured errors");
        let _ = writeln!(output);
        let _ = writeln!(output, "| PuzzleId | Kind | Stage | Message |");
        let _ = writeln!(output, "|---|---|---|---|");
        for (id, record) in &self.puzzles {
            if let Some(error) = &record.error {
                let _ = writeln!(
                    output,
                    "| `{id}` | {:?} | {:?} | {} |",
                    error.kind, error.stage, error.message
                );
            }
        }
    }
}

//! Git source identity for the harness.
//!
//! Records the full source HEAD, tree, and dirty-state evidence (with the
//! discovered repo root) instead of the previous ambiguous short SHA taken
//! from an arbitrary working directory. When git or a repository is
//! unavailable, that fact is recorded honestly rather than fabricated.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};

use super::{HARNESS_VERSION, REPORT_SCHEMA, REPORT_SCHEMA_VERSION};

/// Git source identity for the harness, with honest unavailability evidence.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GitProof {
    pub available: bool,
    pub repo_root: String,
    pub head: String,
    pub tree: String,
    pub short_head: String,
    pub dirty: bool,
    pub dirty_files: Vec<String>,
    pub error: String,
}

/// Harness identity: explicit report/harness version plus full source proof.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HarnessIdentity {
    pub report_schema: String,
    pub report_schema_version: u32,
    pub harness_version: String,
    pub git: GitProof,
}

impl HarnessIdentity {
    pub fn inspect() -> Self {
        Self {
            report_schema: REPORT_SCHEMA.to_owned(),
            report_schema_version: REPORT_SCHEMA_VERSION,
            harness_version: HARNESS_VERSION.to_owned(),
            git: inspect_git(),
        }
    }

    pub fn legacy() -> Self {
        Self {
            report_schema: REPORT_SCHEMA.to_owned(),
            report_schema_version: 1,
            harness_version: "legacy".to_owned(),
            git: GitProof {
                available: false,
                repo_root: String::new(),
                head: String::new(),
                tree: String::new(),
                short_head: String::new(),
                dirty: false,
                dirty_files: Vec::new(),
                error: "legacy report predates harness identity".to_owned(),
            },
        }
    }
}

const MAX_DIRTY_FILES: usize = 64;

fn run_git(root: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .map_err(|error| format!("failed to run git: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "git {:?} exited {}: {}",
            args,
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    String::from_utf8(output.stdout).map_err(|error| format!("git output not UTF-8: {error}"))
}

fn find_repo_root(start: &Path) -> Option<PathBuf> {
    let mut current = Some(start);
    while let Some(dir) = current {
        if dir.join(".git").exists() {
            return Some(dir.to_path_buf());
        }
        current = dir.parent();
    }
    None
}

fn inspect_git() -> GitProof {
    let cwd = std::env::current_dir().ok();
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let root = cwd
        .as_deref()
        .and_then(find_repo_root)
        .or_else(|| find_repo_root(&manifest));
    let Some(root) = root else {
        return GitProof {
            available: false,
            repo_root: String::new(),
            head: String::new(),
            tree: String::new(),
            short_head: String::new(),
            dirty: false,
            dirty_files: Vec::new(),
            error: "no .git directory found from cwd or crate manifest dir".to_owned(),
        };
    };
    let repo_root = root.display().to_string();
    let head = run_git(&root, &["rev-parse", "HEAD"]);
    let tree = run_git(&root, &["rev-parse", "HEAD^{tree}"]);
    let short_head = run_git(&root, &["rev-parse", "--short", "HEAD"]);
    let status = run_git(&root, &["status", "--porcelain"]);
    let mut error = String::new();
    let (head, tree, short_head, dirty, dirty_files) = match (head, tree, short_head, status) {
        (Ok(head), Ok(tree), Ok(short), Ok(status)) => {
            let dirty_files: Vec<String> = status
                .lines()
                .take(MAX_DIRTY_FILES)
                .map(|line| line.to_owned())
                .collect();
            let dirty = !status.trim().is_empty();
            (
                head.trim().to_owned(),
                tree.trim().to_owned(),
                short.trim().to_owned(),
                dirty,
                dirty_files,
            )
        }
        (head, tree, short, status) => {
            for result in [&head, &tree, &short, &status] {
                if let Err(message) = result {
                    let _ = writeln!(error, "{message}");
                }
            }
            (
                head.unwrap_or_default().trim().to_owned(),
                tree.unwrap_or_default().trim().to_owned(),
                short.unwrap_or_default().trim().to_owned(),
                false,
                Vec::new(),
            )
        }
    };
    let available = error.is_empty() && !head.is_empty() && !tree.is_empty();
    GitProof {
        available,
        repo_root,
        head,
        tree,
        short_head,
        dirty,
        dirty_files,
        error: error.trim().to_owned(),
    }
}

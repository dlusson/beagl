import hashlib
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

from test_bench_compare import ROOT

from bench_compare.provenance import _reconstruct_tree
from bench_compare.source import engine_source_sha256


def git(repo: Path, *args: str) -> str:
    completed = subprocess.run(
        ["git", "-C", str(repo), *args],
        check=True,
        capture_output=True,
        text=True,
    )
    return completed.stdout.strip()


def commit_all(repo: Path, message: str) -> None:
    git(repo, "-c", "core.autocrlf=false", "add", "--force", "-A")
    git(
        repo,
        "-c",
        "user.name=Platform Test",
        "-c",
        "user.email=platform@example.invalid",
        "commit",
        "--quiet",
        "-m",
        message,
    )


class Review20RegressionTests(unittest.TestCase):
    def test_reconstruction_includes_force_tracked_ignored_base_and_diff_files(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            origin = root / "origin"
            origin.mkdir()
            git(origin, "init", "--quiet")
            (origin / ".gitignore").write_text("results/\n")
            for relative in ("Cargo.lock", "rust-toolchain.toml", "crates/engine/src/bench.rs"):
                destination = origin / relative
                destination.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(ROOT / relative, destination)
            (origin / "results").mkdir()
            (origin / "results/protocol.md").write_text("base ignored but tracked\n")
            commit_all(origin, "base")
            base_commit = git(origin, "rev-parse", "HEAD")
            base_tree = git(origin, "rev-parse", "HEAD^{tree}")
            archive = root / "source.tar"
            git(origin, "archive", "--format=tar", "--output", str(archive), "HEAD")

            (origin / "results/candidate.md").write_text("candidate ignored but tracked\n")
            commit_all(origin, "candidate")
            candidate_commit = git(origin, "rev-parse", "HEAD")
            candidate_tree = git(origin, "rev-parse", "HEAD^{tree}")
            diff = root / "source.diff"
            diff.write_bytes(
                subprocess.run(
                    ["git", "-C", str(origin), "diff", "--binary", base_commit, candidate_commit],
                    check=True,
                    capture_output=True,
                ).stdout
            )

            fingerprint, hashes, fens = _reconstruct_tree(
                archive, diff, base_tree, candidate_tree
            )
            self.assertEqual(fingerprint, engine_source_sha256(origin))
            self.assertEqual(len(fens), 40)
            self.assertEqual(
                hashes["lockfile_sha256"],
                hashlib.sha256((origin / "Cargo.lock").read_bytes()).hexdigest(),
            )
            self.assertEqual(
                hashes["rust_toolchain_sha256"],
                hashlib.sha256((origin / "rust-toolchain.toml").read_bytes()).hexdigest(),
            )


if __name__ == "__main__":
    unittest.main()

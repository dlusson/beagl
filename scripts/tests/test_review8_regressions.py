from __future__ import annotations

import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest
from unittest import mock

from test_bench_compare import ROOT, make_fake_engine

import bench_compare.acceptance as acceptance
import bench_compare.evidence as evidence
import bench_compare.provenance as provenance
import bench_compare.workflow as workflow
from bench_compare.config import CompareConfig
from bench_compare.core import BenchError
from bench_compare.workflow import run_comparison


def sha(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def pinned_manifest(root: Path, entries: list[dict[str, object]]) -> tuple[Path, str]:
    path = root / "trust/scripts/bench_compare/acceptance-v1.json"
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps({
        "schema": 1,
        "protocol": "platform-first-phase-A",
        "accepted_base": {
            "commits": ["0" * 40],
            "engine_source_sha256": "0" * 64,
            "binary_sha256": "0" * 64,
        },
        "approved_candidates": entries,
    }))
    return path, sha(path)


def approval(diff: Path, review: Path) -> dict[str, object]:
    return {
        "reviewed_diff": str(diff),
        "reviewed_diff_sha256": sha(diff),
        "review_evidence": str(review),
        "review_evidence_sha256": sha(review),
    }


class Review8ToolVersionTests(unittest.TestCase):
    def test_version_cleanup_error_writes_all_observations_then_raises(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            output = Path(temporary)

            def fake_run(command: list[str], _timeout: float) -> subprocess.CompletedProcess[str]:
                if list(command[:2]) == ["rustc", "-vV"]:
                    raise BenchError("CLEANUP ERROR")
                return subprocess.CompletedProcess(command, 0, stdout="ok\n", stderr="")

            with mock.patch.object(evidence, "run_bounded", side_effect=fake_run):
                with self.assertRaises(BenchError) as caught:
                    evidence.tool_versions(output)
            self.assertIn("CLEANUP ERROR", str(caught.exception))
            log = (output / "tool-versions.txt").read_text()
            for name in ("rustc", "cargo", "fastchess", "python"):
                self.assertIn(name, log)
            self.assertIn("observation error", log)

    def test_full_workflow_cannot_turn_version_cleanup_error_into_success(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            executable = make_fake_engine(root, "engine")
            output = root / "output"
            config = CompareConfig(
                root=ROOT,
                output_dir=output,
                base_binary=executable,
                candidate_binary=executable,
                allow_identical=True,
                semantic_only=True,
                require_quiet=False,
            )

            def fake_run(command: list[str], _timeout: float) -> subprocess.CompletedProcess[str]:
                if command[0] == "ps":
                    return subprocess.CompletedProcess(
                        command, 0, stdout="PID PPID PGID COMMAND ARGS\n", stderr=""
                    )
                if command[0] == "rustc":
                    raise BenchError("CLEANUP ERROR")
                return subprocess.CompletedProcess(command, 0, stdout="ok\n", stderr="")

            with mock.patch.object(evidence, "run_bounded", side_effect=fake_run):
                with self.assertRaises(BenchError) as caught:
                    run_comparison(config)
            self.assertIn("CLEANUP ERROR", str(caught.exception))
            summary = json.loads((output / "summary.json").read_text())
            self.assertEqual(summary["decision"], "ERROR")
            failure = json.loads((output / "failure.json").read_text())
            self.assertEqual(failure["stage"], "machine/identity")
            self.assertTrue((output / "tool-versions.txt").is_file())


class Review8InventoryTests(unittest.TestCase):
    def copy_harness(self, root: Path) -> None:
        (root / "scripts").mkdir(parents=True)
        for name in ("compare_bench.py", "compare_bench.sh"):
            shutil.copy2(ROOT / "scripts" / name, root / "scripts" / name)
        shutil.copytree(
            ROOT / "scripts/bench_compare",
            root / "scripts/bench_compare",
            ignore=shutil.ignore_patterns("__pycache__"),
        )
        shutil.copytree(
            ROOT / "scripts/tests",
            root / "scripts/tests",
            ignore=shutil.ignore_patterns("__pycache__"),
        )
        protocol = root / "results/platform-first/01-bench-tools/predeclared.md"
        protocol.parent.mkdir(parents=True)
        shutil.copy2(
            ROOT / "results/platform-first/01-bench-tools/predeclared.md", protocol
        )

    def test_missing_explicit_and_globbed_files_fail_startup_inventory(self) -> None:
        for relative in (
            "scripts/compare_bench.sh",
            "results/platform-first/01-bench-tools/predeclared.md",
            "scripts/tests/test_workflow.py",
        ):
            with self.subTest(relative=relative), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                self.copy_harness(root)
                (root / relative).unlink()
                with self.assertRaises(BenchError) as caught:
                    evidence.current_harness_manifest(root)
                self.assertIn("missing", str(caught.exception))
                self.assertIn(relative, str(caught.exception))

    def test_unregistered_test_is_not_silently_accepted(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            self.copy_harness(root)
            (root / "scripts/tests/test_unregistered.py").write_text("# unregistered\n")
            with self.assertRaises(BenchError) as caught:
                evidence.current_harness_manifest(root)
            self.assertIn("unregistered_tests", str(caught.exception))


class Review8MetadataTests(unittest.TestCase):
    def test_acceptance_hashes_existing_path_with_missing_or_nonstring_hash(self) -> None:
        for mode in ("missing", "nonstring"):
            with self.subTest(mode=mode), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                diff = root / "candidate.diff"
                review = root / "review.md"
                diff.write_text("diff\n")
                review.write_text("review\n")
                entry = approval(diff, review)
                if mode == "missing":
                    del entry["reviewed_diff_sha256"]
                else:
                    entry["reviewed_diff_sha256"] = 17
                _path, manifest_sha = pinned_manifest(root, [entry])
                output = root / "output"
                output.mkdir()
                (output / "acceptance-validation.json").write_text("{}")
                with mock.patch.object(acceptance, "ACCEPTANCE_MANIFEST_SHA256", manifest_sha):
                    with self.assertRaises(BenchError):
                        acceptance.verify_acceptance_evidence(output, root / "trust")
                after = json.loads((output / "acceptance-evidence-after.json").read_text())
                observed = after["approval_evidence"][str(diff.resolve())]
                self.assertEqual(observed["actual_sha256"], sha(diff))
                self.assertTrue(any("metadata" in error for error in after["errors"]))

    def test_frozen_hashes_existing_path_with_missing_or_nonstring_hash(self) -> None:
        for mode in ("missing", "nonstring"):
            with self.subTest(mode=mode), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                manifest_path = root / "provenance.json"
                manifest_path.write_text("manifest\n")
                values: dict[str, object] = {}
                for field, hash_field in provenance._PATH_HASH_PAIRS:
                    path = root / field
                    path.write_text(field + "\n")
                    values[field] = str(path)
                    values[hash_field] = sha(path)
                if mode == "missing":
                    del values["source_diff_sha256"]
                else:
                    values["source_diff_sha256"] = 17
                after_path = root / "after.json"
                with self.assertRaises(BenchError):
                    provenance.verify_frozen_evidence(
                        manifest_path, sha(manifest_path), values, after_path
                    )
                after = json.loads(after_path.read_text())
                observed = after["evidence"]["source_diff"]
                self.assertEqual(observed["actual_sha256"], sha(root / "source_diff"))
                self.assertTrue(any("metadata" in error for error in after["errors"]))


if __name__ == "__main__":
    unittest.main()

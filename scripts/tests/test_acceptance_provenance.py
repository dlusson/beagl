from __future__ import annotations

import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time
import unittest
from unittest import mock

from test_bench_compare import ROOT, make_fake_engine

from bench_compare.config import CompareConfig
from bench_compare.core import BenchError
from bench_compare.identity import prepare_frozen, verify_unchanged
from bench_compare.official import run_official
from bench_compare.process import run_bounded
import bench_compare.runner as runner
from bench_compare.runner import UciConnection, run_uci_workload
from bench_compare.source import engine_source_sha256
import bench_compare.workflow as workflow


FEN = "8/8/8/8/8/8/4K3/4k3 w - - 0 1"


def sha(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def git(*args: str) -> str:
    completed = subprocess.run(
        ["git", "-C", str(ROOT), *args],
        check=True,
        capture_output=True,
        text=True,
    )
    return completed.stdout.strip()


class ProvenanceTests(unittest.TestCase):
    def make_manifest(
        self,
        root: Path,
        *,
        base_ref: str = "HEAD",
        archive_ref: str | None = None,
        candidate_commit: bool = True,
        candidate_tree: str | None = None,
        diff_bytes: bytes = b"",
        engine_config: dict[str, object] | None = None,
    ) -> tuple[Path, Path, Path]:
        executable = make_fake_engine(root, "frozen", **(engine_config or {}))
        archive = root / "source.tar"
        git("archive", "--format=tar", "--output", str(archive), archive_ref or base_ref)
        diff = root / "source.diff"
        diff.write_bytes(diff_bytes)
        shutil.copyfile(ROOT / "Cargo.lock", root / "Cargo.lock")
        shutil.copyfile(ROOT / "rust-toolchain.toml", root / "rust-toolchain.toml")
        review = root / "review.md"
        review.write_text("independent review\n")
        base_commit = git("rev-parse", base_ref)
        base_tree = git("rev-parse", f"{base_ref}^{{tree}}")
        manifest = {
            "schema": 2,
            "executable_sha256": sha(executable),
            "base_commit": base_commit,
            "base_tree": base_tree,
            "candidate_commit": base_commit if candidate_commit else None,
            "candidate_tree": candidate_tree or base_tree,
            "source_archive": "source.tar",
            "source_archive_sha256": sha(archive),
            "source_diff": "source.diff",
            "source_diff_sha256": sha(diff),
            "lockfile": "Cargo.lock",
            "lockfile_sha256": sha(root / "Cargo.lock"),
            "rust_toolchain": "rust-toolchain.toml",
            "rust_toolchain_sha256": sha(root / "rust-toolchain.toml"),
            "toolchain": "rustc recorded by reviewer",
            "build_command": ["cargo", "build", "--release", "--locked"],
            "build_environment": {"CARGO_INCREMENTAL": "0"},
            "reviewed_by": "independent-test-reviewer",
            "review_evidence": "review.md",
            "review_evidence_sha256": sha(review),
        }
        path = root / "provenance.json"
        path.write_text(json.dumps(manifest))
        return executable, path, review

    def test_mechanical_provenance_and_midrun_tampering(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            executable, manifest, review = self.make_manifest(root)
            frozen = prepare_frozen(ROOT, executable, manifest)
            self.assertTrue(frozen.provenance_verified)
            self.assertEqual(frozen.engine_source_sha256, engine_source_sha256(ROOT))
            self.assertEqual(len(frozen.bench_fens or ()), 40)
            verify_unchanged({"base": frozen})
            review.write_text("tampered evidence\n")
            with self.assertRaises(BenchError):
                verify_unchanged({"base": frozen})
            review.write_text("independent review\n")
            data = json.loads(manifest.read_text())
            data["reviewed_by"] = "tampered manifest"
            manifest.write_text(json.dumps(data))
            with self.assertRaises(BenchError):
                verify_unchanged({"base": frozen})

    def test_inconsistent_archive_diff_and_tree_are_rejected(self) -> None:
        cases = (
            ("archive", {"base_ref": "HEAD^", "archive_ref": "HEAD", "candidate_commit": False}),
            ("tree", {"candidate_commit": False, "candidate_tree": "4" * 40}),
            ("diff", {"candidate_commit": False, "diff_bytes": b"not a diff\n"}),
        )
        for name, changes in cases:
            with self.subTest(name=name), tempfile.TemporaryDirectory() as temporary:
                executable, manifest, _review = self.make_manifest(Path(temporary), **changes)
                with self.assertRaises(BenchError):
                    prepare_frozen(ROOT, executable, manifest)

    def test_zero_time_and_provenance_tamper_preserve_final_evidence(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            executable, manifest, review = self.make_manifest(
                root, engine_config={"final_time": 0}
            )
            output = root / "output"
            config = CompareConfig(
                root=ROOT,
                output_dir=output,
                base_binary=executable,
                candidate_binary=executable,
                base_provenance=manifest,
                candidate_provenance=manifest,
                depth=2,
                long_depth=3,
                long_indices=(0,),
                samples=2,
                warmups=0,
                bootstrap_resamples=20,
                fixed_nodes=50,
                expected_official_nodes=80,
                timeout_seconds=1.0,
                semantic_only=True,
                require_quiet=False,
                allow_identical=True,
            )
            real_semantic = workflow.semantic_phase

            def semantic_then_tamper(*args: object, **kwargs: object) -> object:
                result = real_semantic(*args, **kwargs)
                review.write_text("tampered during run\n")
                return result

            with mock.patch.object(workflow, "semantic_phase", side_effect=semantic_then_tamper):
                with self.assertRaises(BenchError):
                    workflow.run_comparison(config)
            summary = json.loads((output / "summary.json").read_text())
            self.assertEqual(summary["decision"], "EVIDENCE_FAILURE")
            primary = json.loads((output / "failure.json").read_text())
            self.assertEqual(primary["error_type"], "InconclusiveMeasurement")
            finalization = json.loads((output / "finalization-errors.json").read_text())
            self.assertTrue(
                any("frozen provenance" in item["error"] for item in finalization["errors"])
            )
            artifacts = json.loads((output / "artifact-manifest.json").read_text())
            for name in (
                "harness-manifest-after.json",
                "provenance-evidence-after-base.json",
                "provenance-evidence-after-candidate.json",
                "finalization-errors.json",
                "summary.json",
            ):
                self.assertIn(name, artifacts["files"])


class CleanupTests(unittest.TestCase):
    def orphan_script(self, root: Path) -> tuple[Path, Path]:
        pidfile = root / "child.pid"
        script = root / "orphan.py"
        script.write_text(
            "#!/usr/bin/env python3\n"
            "import pathlib, subprocess, sys\n"
            "child = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(30)'])\n"
            f"pathlib.Path({str(pidfile)!r}).write_text(str(child.pid))\n"
        )
        script.chmod(0o755)
        return script, pidfile

    def assert_reaped(self, pidfile: Path) -> None:
        child_pid = int(pidfile.read_text())
        for _ in range(60):
            try:
                state = Path(f"/proc/{child_pid}/stat").read_text().split()[2]
            except FileNotFoundError:
                return
            if state == "Z":
                return
            time.sleep(0.05)
        self.fail(f"grandchild {child_pid} survived leader-exited cleanup")

    def test_leader_exited_grandchild_cleanup_for_all_runners(self) -> None:
        for mode in ("bounded", "official", "uci"):
            with self.subTest(mode=mode), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                script, pidfile = self.orphan_script(root)
                started = time.monotonic()
                with self.assertRaises(BenchError):
                    if mode == "bounded":
                        run_bounded([sys.executable, str(script)], 0.2)
                    elif mode == "official":
                        run_official(script, 4, 0.2, root / "official.log")
                    else:
                        run_uci_workload(
                            script, sha(script), [FEN], lambda _index: "go depth 1", 0.2,
                            root / "uci.transcript.log", root / "uci.stderr.log",
                        )
                self.assertLess(time.monotonic() - started, 6.0)
                self.assert_reaped(pidfile)

    def test_uci_post_start_initialization_failure_cleans_process(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            executable = make_fake_engine(root, "init-failure")
            created: list[subprocess.Popen[bytes]] = []
            real_popen = runner.subprocess.Popen

            def tracking_popen(*args: object, **kwargs: object) -> subprocess.Popen[bytes]:
                process = real_popen(*args, **kwargs)
                created.append(process)
                return process

            with (
                mock.patch.object(runner.subprocess, "Popen", side_effect=tracking_popen),
                mock.patch.object(
                    UciConnection, "_record", side_effect=OSError("injected transcript failure")
                ),
            ):
                with self.assertRaises(BenchError):
                    run_uci_workload(
                        executable, sha(executable), [FEN], lambda _index: "go depth 1", 1.0,
                        root / "init.transcript.log", root / "init.stderr.log",
                    )
            self.assertEqual(len(created), 1)
            process = created[0]
            self.assertIsNotNone(process.poll())
            with self.assertRaises(ProcessLookupError):
                os.killpg(process.pid, 0)


if __name__ == "__main__":
    unittest.main()

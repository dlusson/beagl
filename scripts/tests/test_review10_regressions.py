from __future__ import annotations

import hashlib
import json
from pathlib import Path
import shutil
import tempfile
import unittest
from unittest import mock

from test_bench_compare import ROOT, make_fake_engine

import bench_compare.evidence as evidence
import bench_compare.workflow as workflow
from bench_compare.config import CompareConfig
from bench_compare.core import BenchError
from bench_compare.workflow import run_comparison


def sha(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


class Review10InventoryTests(unittest.TestCase):
    def copy_harness(self, root: Path) -> None:
        (root / "scripts").mkdir(parents=True)
        for name in ("compare_bench.py", "compare_bench.sh"):
            shutil.copy2(ROOT / "scripts" / name, root / "scripts" / name)
        shutil.copytree(
            ROOT / "scripts/bench_compare", root / "scripts/bench_compare",
            ignore=shutil.ignore_patterns("__pycache__"),
        )
        shutil.copytree(
            ROOT / "scripts/tests", root / "scripts/tests",
            ignore=shutil.ignore_patterns("__pycache__"),
        )
        protocol = root / "results/platform-first/01-bench-tools/predeclared.md"
        protocol.parent.mkdir(parents=True)
        shutil.copy2(ROOT / "results/platform-first/01-bench-tools/predeclared.md", protocol)

    def test_source_files_inside_pycache_are_not_excluded(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            self.copy_harness(root)
            cache = root / "scripts/tests/__pycache__"
            cache.mkdir()
            (cache / "__init__.py").write_text("")
            (cache / "test_hidden.py").write_text("# hidden discovery test\n")
            with self.assertRaises(BenchError) as caught:
                evidence.current_harness_manifest(root)
            message = str(caught.exception)
            self.assertIn("scripts/tests/__pycache__/__init__.py", message)
            self.assertIn("scripts/tests/__pycache__/test_hidden.py", message)

    def test_parent_directory_symlink_is_rejected(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            self.copy_harness(root)
            protocol_dir = root / "results/platform-first/01-bench-tools"
            actual_dir = root / "results/platform-first/actual-protocol"
            protocol_dir.rename(actual_dir)
            protocol_dir.symlink_to(actual_dir.name, target_is_directory=True)
            with self.assertRaises(BenchError) as caught:
                evidence.current_harness_manifest(root)
            self.assertIn("symlink", str(caught.exception))
            self.assertIn("results/platform-first/01-bench-tools", str(caught.exception))


class Review10AfterEvidenceTests(unittest.TestCase):
    def copy_harness(self, root: Path) -> None:
        (root / "scripts").mkdir(parents=True)
        for name in ("compare_bench.py", "compare_bench.sh"):
            shutil.copy2(ROOT / "scripts" / name, root / "scripts" / name)
        shutil.copytree(
            ROOT / "scripts/bench_compare", root / "scripts/bench_compare",
            ignore=shutil.ignore_patterns("__pycache__"),
        )
        shutil.copytree(
            ROOT / "scripts/tests", root / "scripts/tests",
            ignore=shutil.ignore_patterns("__pycache__"),
        )
        protocol = root / "results/platform-first/01-bench-tools/predeclared.md"
        protocol.parent.mkdir(parents=True)
        shutil.copy2(ROOT / "results/platform-first/01-bench-tools/predeclared.md", protocol)

    def config(self, root: Path) -> CompareConfig:
        executable = make_fake_engine(root, "engine")
        return CompareConfig(
            root=ROOT,
            output_dir=root / "output",
            base_binary=executable,
            candidate_binary=executable,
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

    def test_full_workflow_always_writes_partial_after_state(self) -> None:
        for mode in ("deleted", "unregistered", "symlink", "observer-error"):
            with self.subTest(mode=mode), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                checkout = root / "checkout"
                self.copy_harness(checkout)
                if mode == "deleted":
                    (checkout / "scripts/tests/test_workflow.py").unlink()
                elif mode == "unregistered":
                    helper = checkout / "scripts/tests/nested"
                    helper.mkdir()
                    (helper / "__init__.py").write_text("")
                    (helper / "test_hidden.py").write_text("# hidden\n")
                elif mode == "symlink":
                    target = root / "outside.sh"
                    target.write_text("# outside\n")
                    path = checkout / "scripts/compare_bench.sh"
                    path.unlink()
                    path.symlink_to(target)
                config = self.config(root)
                real_current = evidence.current_harness_manifest

                def observer(root_arg: Path, *, partial: bool = False) -> dict[str, object]:
                    if not partial:
                        return real_current(root_arg)
                    if mode == "observer-error":
                        raise BenchError("injected after inventory failure")
                    return real_current(checkout, partial=True)

                with (
                    mock.patch.object(workflow, "machine_evidence"),
                    mock.patch.object(workflow, "tool_versions"),
                    mock.patch.object(workflow, "current_harness_manifest", side_effect=observer),
                ):
                    with self.assertRaises(BenchError):
                        run_comparison(config)
                after_path = config.output_dir / "harness-manifest-after.json"
                self.assertTrue(after_path.is_file())
                after = json.loads(after_path.read_text())
                self.assertTrue(after["errors"])
                if mode == "symlink":
                    self.assertTrue(after["symlinks"])
                if mode == "unregistered":
                    hidden = checkout / "scripts/tests/nested/test_hidden.py"
                    self.assertIn("scripts/tests/nested/test_hidden.py", after["files"])
                    self.assertEqual(
                        after["files"]["scripts/tests/nested/test_hidden.py"]["sha256"],
                        sha(hidden),
                    )
                summary = json.loads((config.output_dir / "summary.json").read_text())
                self.assertEqual(summary["decision"], "EVIDENCE_FAILURE")


if __name__ == "__main__":
    unittest.main()

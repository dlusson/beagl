from __future__ import annotations

import copy
from dataclasses import replace
import json
from pathlib import Path
import tempfile
import unittest
from unittest import mock

from test_bench_compare import ROOT, make_fake_engine

import bench_compare.evidence as evidence
import bench_compare.workflow as workflow
from bench_compare.config import CompareConfig
from bench_compare.core import BenchError
from bench_compare.workflow import run_comparison


class Review11WorkflowTests(unittest.TestCase):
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

    def test_malformed_after_manifest_cannot_preserve_success(self) -> None:
        real_current = evidence.current_harness_manifest
        valid_after = real_current(ROOT, partial=True)
        symlink_case = copy.deepcopy(valid_after)
        symlink_case["symlinks"] = {"scripts/compare_bench.sh": "/tmp/rogue"}
        missing_case = copy.deepcopy(valid_after)
        del missing_case["errors"]
        del missing_case["symlinks"]
        bad_record_case = copy.deepcopy(valid_after)
        bad_record_case["files"]["scripts/compare_bench.py"]["sha256"] = "rogue"
        for name, malformed in (
            ("symlink", symlink_case),
            ("missing-fields", missing_case),
            ("bad-file-record", bad_record_case),
            ("nonobject", []),
        ):
            with self.subTest(name=name), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                config = self.config(root)

                def observer(
                    root_arg: Path, *, partial: bool = False, value: object = malformed
                ) -> object:
                    if partial:
                        return copy.deepcopy(value)
                    return real_current(root_arg)

                with (
                    mock.patch.object(workflow, "machine_evidence"),
                    mock.patch.object(workflow, "tool_versions"),
                    mock.patch.object(workflow, "current_harness_manifest", side_effect=observer),
                ):
                    with self.assertRaises(BenchError):
                        run_comparison(config)
                summary = json.loads((config.output_dir / "summary.json").read_text())
                self.assertEqual(summary["decision"], "EVIDENCE_FAILURE")
                self.assertTrue((config.output_dir / "harness-manifest-after.json").is_file())
                self.assertTrue((config.output_dir / "hashes-after.json").is_file())
                self.assertTrue((config.output_dir / "artifact-manifest.json").is_file())

    def test_diagnostic_acceptance_symlink_loop_is_verified_and_preserved(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            config = self.config(root)
            real_semantic = workflow.semantic_phase

            def semantic_then_link(*args: object, **kwargs: object) -> object:
                result = real_semantic(*args, **kwargs)
                (config.output_dir / "acceptance-validation.json").symlink_to(
                    "acceptance-validation.json"
                )
                return result

            with (
                mock.patch.object(workflow, "machine_evidence"),
                mock.patch.object(workflow, "tool_versions"),
                mock.patch.object(workflow, "semantic_phase", side_effect=semantic_then_link),
            ):
                with self.assertRaises(BenchError):
                    run_comparison(config)
            summary = json.loads((config.output_dir / "summary.json").read_text())
            self.assertEqual(summary["decision"], "EVIDENCE_FAILURE")
            self.assertTrue((config.output_dir / "acceptance-evidence-after.json").is_file())
            self.assertTrue((config.output_dir / "hashes-after.json").is_file())
            self.assertTrue((config.output_dir / "artifact-manifest.json").is_file())

    def test_lstat_fault_does_not_abort_later_finalization(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            config = self.config(root)
            real_lstat = Path.lstat

            def flaky_lstat(path: Path, *args: object, **kwargs: object) -> object:
                if path == config.output_dir / "acceptance-validation.json":
                    raise OSError("injected acceptance stat fault")
                return real_lstat(path, *args, **kwargs)

            with (
                mock.patch.object(workflow, "machine_evidence"),
                mock.patch.object(workflow, "tool_versions"),
                mock.patch.object(Path, "lstat", autospec=True, side_effect=flaky_lstat),
            ):
                with self.assertRaises(BenchError) as caught:
                    run_comparison(config)
            self.assertIn("injected acceptance stat fault", str(caught.exception))
            summary = json.loads((config.output_dir / "summary.json").read_text())
            self.assertEqual(summary["decision"], "EVIDENCE_FAILURE")
            self.assertTrue((config.output_dir / "hashes-after.json").is_file())
            self.assertTrue((config.output_dir / "artifact-manifest.json").is_file())

    def test_outer_after_abort_still_uses_executable_fallback(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            config = self.config(root)
            with (
                mock.patch.object(workflow, "machine_evidence"),
                mock.patch.object(workflow, "tool_versions"),
                mock.patch.object(
                    workflow, "_collect_after_evidence",
                    side_effect=BenchError("injected outer after abort"),
                ),
            ):
                with self.assertRaises(BenchError) as caught:
                    run_comparison(config)
            self.assertIn("injected outer after abort", str(caught.exception))
            summary = json.loads((config.output_dir / "summary.json").read_text())
            self.assertEqual(summary["decision"], "EVIDENCE_FAILURE")
            self.assertTrue((config.output_dir / "hashes-after.json").is_file())
            self.assertTrue((config.output_dir / "harness-manifest-after.json").is_file())
            artifacts = json.loads((config.output_dir / "artifact-manifest.json").read_text())
            self.assertIn("harness-manifest-after.json", artifacts["files"])
            self.assertIn("hashes-after.json", artifacts["files"])

    def test_outer_abort_acceptance_mode_also_writes_acceptance_after(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            config = replace(self.config(root), mode="acceptance")
            with (
                mock.patch.object(CompareConfig, "validate", return_value=None),
                mock.patch.object(workflow, "machine_evidence"),
                mock.patch.object(workflow, "tool_versions"),
                mock.patch.object(workflow, "validate_acceptance_identities"),
                mock.patch.object(
                    workflow, "semantic_phase", side_effect=BenchError("stop before timing")
                ),
                mock.patch.object(
                    workflow, "_collect_after_evidence",
                    side_effect=BenchError("injected outer after abort"),
                ),
            ):
                with self.assertRaises(BenchError):
                    run_comparison(config)
            summary = json.loads((config.output_dir / "summary.json").read_text())
            self.assertEqual(summary["decision"], "EVIDENCE_FAILURE")
            self.assertTrue((config.output_dir / "harness-manifest-after.json").is_file())
            self.assertTrue((config.output_dir / "acceptance-evidence-after.json").is_file())
            self.assertTrue((config.output_dir / "hashes-after.json").is_file())
            artifacts = json.loads((config.output_dir / "artifact-manifest.json").read_text())
            for name in (
                "harness-manifest-after.json",
                "acceptance-evidence-after.json",
                "hashes-after.json",
            ):
                self.assertIn(name, artifacts["files"])


if __name__ == "__main__":
    unittest.main()

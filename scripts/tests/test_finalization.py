from __future__ import annotations

import hashlib
import json
from pathlib import Path
import tempfile
import unittest
from unittest import mock

from test_bench_compare import ROOT, make_fake_engine

import bench_compare.workflow as workflow
from bench_compare.config import CompareConfig
from bench_compare.core import BenchError
from bench_compare.workflow import run_comparison


class FinalizationTests(unittest.TestCase):
    def config(self, root: Path, base: Path, candidate: Path, output: Path, **changes: object) -> CompareConfig:
        values: dict[str, object] = {
            "root": ROOT,
            "output_dir": output,
            "base_binary": base,
            "candidate_binary": candidate,
            "depth": 2,
            "long_depth": 3,
            "samples": 2,
            "warmups": 0,
            "bootstrap_resamples": 20,
            "fixed_nodes": 50,
            "expected_official_nodes": 80,
            "timeout_seconds": 1.0,
            "semantic_only": True,
            "require_quiet": False,
            "allow_identical": True,
        }
        values.update(changes)
        return CompareConfig(**values)

    def test_finalization_write_faults_never_leave_stale_success(self) -> None:
        for primary in ("success", "failure"):
            for fault in ("artifact", "summary"):
                with self.subTest(primary=primary, fault=fault), tempfile.TemporaryDirectory() as temporary:
                    root = Path(temporary)
                    base = make_fake_engine(root, "base")
                    candidate = (
                        base if primary == "success"
                        else make_fake_engine(root, "candidate", score_delta=1)
                    )
                    output = root / "output"
                    attempts = 0
                    if fault == "artifact":
                        real_write = workflow.write_artifact_manifest

                        def flaky_write(path: Path) -> None:
                            nonlocal attempts
                            attempts += 1
                            if attempts == 1:
                                raise BenchError("injected artifact failure")
                            real_write(path)

                        patcher = mock.patch.object(
                            workflow, "write_artifact_manifest", side_effect=flaky_write
                        )
                    else:
                        real_write = workflow._write_summary_and_report

                        def flaky_write(*args: object, **kwargs: object) -> None:
                            nonlocal attempts
                            attempts += 1
                            if attempts == 1:
                                raise BenchError("injected summary failure")
                            real_write(*args, **kwargs)

                        patcher = mock.patch.object(
                            workflow, "_write_summary_and_report", side_effect=flaky_write
                        )
                    with patcher, self.assertRaises(BenchError):
                        run_comparison(self.config(root, base, candidate, output))
                    summary_bytes = (output / "summary.json").read_bytes()
                    report_bytes = (output / "report.md").read_bytes()
                    summary = json.loads(summary_bytes)
                    self.assertEqual(summary["decision"], "EVIDENCE_FAILURE")
                    self.assertIn(b"EVIDENCE_FAILURE", report_bytes)
                    self.assertIn(
                        f"injected {fault} failure",
                        (output / "finalization-errors.json").read_text(),
                    )
                    artifacts = json.loads((output / "artifact-manifest.json").read_text())
                    self.assertEqual(
                        artifacts["files"]["summary.json"]["sha256"],
                        hashlib.sha256(summary_bytes).hexdigest(),
                    )
                    self.assertEqual(
                        artifacts["files"]["report.md"]["sha256"],
                        hashlib.sha256(report_bytes).hexdigest(),
                    )
                    if primary == "failure":
                        self.assertTrue((output / "failure.json").is_file())

    def test_inconclusive_failure_log_write_error_preserves_both_errors(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            base = make_fake_engine(root, "zero-log-failure", final_time=0)
            output = root / "output"
            real_write_json = workflow.write_json
            failed = False

            def flaky_json(path: Path, value: object) -> None:
                nonlocal failed
                if Path(path).name == "failure.json" and not failed:
                    failed = True
                    raise BenchError("injected failure-log write")
                real_write_json(path, value)

            with mock.patch.object(workflow, "write_json", side_effect=flaky_json):
                with self.assertRaises(BenchError) as caught:
                    run_comparison(self.config(root, base, base, output))
            message = str(caught.exception)
            self.assertIn("semantic reference long timing", message)
            self.assertIn("injected failure-log write", message)
            summary = json.loads((output / "summary.json").read_text())
            self.assertEqual(summary["decision"], "EVIDENCE_FAILURE")
            errors = json.loads((output / "finalization-errors.json").read_text())["errors"]
            self.assertIn("InconclusiveMeasurement", {item["type"] for item in errors})
            self.assertTrue(any("injected failure-log write" in item["error"] for item in errors))

    def test_multi_fault_fallback_quarantines_and_finishes_artifacts(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            base = make_fake_engine(root, "base")
            output = root / "output"
            real_summary = workflow._write_summary_and_report
            real_artifact = workflow.write_artifact_manifest
            real_write_text = Path.write_text
            summary_calls = 0
            artifact_calls = 0
            fallback_report_failed = False

            def normal_summary(*args: object, **kwargs: object) -> None:
                nonlocal summary_calls
                summary_calls += 1
                if summary_calls == 1:
                    real_summary(*args, **kwargs)
                    return
                raise BenchError("persistent normal summary fault")

            def normal_artifact(path: Path) -> None:
                nonlocal artifact_calls
                artifact_calls += 1
                if artifact_calls <= 3:
                    raise BenchError("persistent normal artifact fault")
                real_artifact(path)

            def flaky_write_text(path: Path, text: str, *args: object, **kwargs: object) -> int:
                nonlocal fallback_report_failed
                if (
                    path == output / "report.md"
                    and summary_calls >= 3
                    and not fallback_report_failed
                ):
                    fallback_report_failed = True
                    raise BenchError("transient fallback report fault")
                return real_write_text(path, text, *args, **kwargs)

            with (
                mock.patch.object(workflow, "_write_summary_and_report", side_effect=normal_summary),
                mock.patch.object(workflow, "write_artifact_manifest", side_effect=normal_artifact),
                mock.patch.object(Path, "write_text", autospec=True, side_effect=flaky_write_text),
            ):
                with self.assertRaises(BenchError) as caught:
                    run_comparison(self.config(root, base, base, output))
            self.assertEqual(summary_calls, 3)
            self.assertTrue(fallback_report_failed)
            message = str(caught.exception)
            self.assertIn("persistent normal summary fault", message)
            self.assertIn("persistent normal artifact fault", message)
            self.assertIn("transient fallback report fault", message)
            self.assertTrue((output / "quarantine/summary.json.pre-fallback").is_file())
            self.assertTrue((output / "quarantine/report.md.pre-fallback").is_file())
            summary_bytes = (output / "summary.json").read_bytes()
            report_bytes = (output / "report.md").read_bytes()
            status_bytes = (output / "final-status.json").read_bytes()
            self.assertEqual(json.loads(summary_bytes)["decision"], "EVIDENCE_FAILURE")
            self.assertEqual(json.loads(status_bytes)["decision"], "EVIDENCE_FAILURE")
            self.assertIn(b"EVIDENCE_FAILURE", report_bytes)
            artifacts = json.loads((output / "artifact-manifest.json").read_text())
            for name, content in (
                ("summary.json", summary_bytes),
                ("report.md", report_bytes),
                ("final-status.json", status_bytes),
            ):
                self.assertEqual(
                    artifacts["files"][name]["sha256"],
                    hashlib.sha256(content).hexdigest(),
                )

    def test_quarantine_exists_fault_does_not_skip_final_records_or_artifact(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            base = make_fake_engine(root, "base")
            output = root / "output"
            real_artifact = workflow.write_artifact_manifest
            real_exists = Path.exists
            artifact_calls = 0

            def normal_artifact(path: Path) -> None:
                nonlocal artifact_calls
                artifact_calls += 1
                if artifact_calls <= 3:
                    raise BenchError("normal artifact fault")
                real_artifact(path)

            def flaky_exists(path: Path) -> bool:
                if path == output / "summary.json":
                    raise OSError("injected exists fault")
                return real_exists(path)

            with (
                mock.patch.object(
                    workflow,
                    "_write_summary_and_report",
                    side_effect=BenchError("persistent normal summary fault"),
                ),
                mock.patch.object(workflow, "write_artifact_manifest", side_effect=normal_artifact),
                mock.patch.object(Path, "exists", autospec=True, side_effect=flaky_exists),
            ):
                with self.assertRaises(BenchError) as caught:
                    run_comparison(self.config(root, base, base, output))
            message = str(caught.exception)
            self.assertIn("injected exists fault", message)
            self.assertIn("persistent normal summary fault", message)
            self.assertIn("normal artifact fault", message)
            summary_bytes = (output / "summary.json").read_bytes()
            self.assertEqual(json.loads(summary_bytes)["decision"], "EVIDENCE_FAILURE")
            self.assertTrue((output / "report.md").is_file())
            self.assertTrue((output / "final-status.json").is_file())
            artifacts = json.loads((output / "artifact-manifest.json").read_text())
            self.assertEqual(
                artifacts["files"]["summary.json"]["sha256"],
                hashlib.sha256(summary_bytes).hexdigest(),
            )

    def test_base_identity_survives_candidate_preparation_failure(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            base = make_fake_engine(root, "base")
            missing = root / "missing-candidate.engine"
            output = root / "output"
            with self.assertRaises(FileNotFoundError):
                run_comparison(self.config(root, base, missing, output))
            hashes = json.loads((output / "hashes-after.json").read_text())
            self.assertIn("base", hashes)
            self.assertNotIn("candidate", hashes)
            self.assertTrue(hashes["base"]["unchanged"])
            self.assertEqual(
                hashes["base"]["observed_sha256"], hashes["base"]["sha256"]
            )
            progress = json.loads((output / "identity-progress.json").read_text())
            self.assertIn("base", progress)
            artifacts = json.loads((output / "artifact-manifest.json").read_text())
            for name in ("hashes-after.json", "identity-progress.json", "frozen/base.engine"):
                self.assertIn(name, artifacts["files"])


if __name__ == "__main__":
    unittest.main()

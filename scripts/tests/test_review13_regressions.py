from __future__ import annotations

import hashlib
import json
from pathlib import Path
import stat
import tempfile
import unittest
from unittest import mock

from test_bench_compare import ROOT, make_fake_engine

import bench_compare.evidence as evidence
import bench_compare.workflow as workflow
from bench_compare.config import CompareConfig
from bench_compare.core import BenchError
from bench_compare.workflow import run_comparison


class Review13FallbackTests(unittest.TestCase):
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

    def test_operation_factory_abort_still_reaches_final_records(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            config = self.config(root)
            with (
                mock.patch.object(workflow, "machine_evidence"),
                mock.patch.object(workflow, "tool_versions"),
                mock.patch.object(
                    workflow, "_after_evidence_operations",
                    side_effect=BenchError("injected factory abort"),
                ) as factory,
            ):
                with self.assertRaises(BenchError) as caught:
                    run_comparison(config)
            self.assertIn("injected factory abort", str(caught.exception))
            self.assertEqual(factory.call_count, 1)
            summary = json.loads((config.output_dir / "summary.json").read_text())
            self.assertEqual(summary["decision"], "EVIDENCE_FAILURE")
            self.assertTrue((config.output_dir / "report.md").is_file())
            self.assertTrue((config.output_dir / "artifact-manifest.json").is_file())

    def test_iterator_late_abort_retains_shared_partial_errors(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            config = CompareConfig(root=ROOT, output_dir=root / "unused")
            errors: list[BaseException] = []

            def first_operation() -> list[BaseException]:
                errors.append(BenchError("partial first operation"))
                return errors

            class LateOperations:
                def __iter__(self) -> object:
                    yield first_operation
                    raise BenchError("late iterator abort")

            with self.assertRaises(BenchError) as caught:
                workflow._collect_after_evidence(
                    config, {}, None, error_sink=errors, operations=LateOperations()
                )
            self.assertIn("late iterator abort", str(caught.exception))
            messages = [str(error) for error in errors]
            self.assertTrue(any("partial first operation" in message for message in messages))
            self.assertTrue(any("late iterator abort" in message for message in messages))

    def test_full_fallback_preserves_first_pass_files_and_errors(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            config = self.config(root)

            def late_collect(
                _config: CompareConfig,
                _identities: object,
                _harness: object,
                *,
                error_sink: list[BaseException],
                operations: object,
            ) -> list[BaseException]:
                error_sink.append(BenchError("partial first-pass error"))
                (config.output_dir / "harness-manifest-after.json").write_text(
                    "first-pass-sentinel\n"
                )
                raise BenchError("late collection abort")

            with (
                mock.patch.object(workflow, "machine_evidence"),
                mock.patch.object(workflow, "tool_versions"),
                mock.patch.object(workflow, "_collect_after_evidence", side_effect=late_collect),
            ):
                with self.assertRaises(BenchError) as caught:
                    run_comparison(config)
            message = str(caught.exception)
            self.assertIn("partial first-pass error", message)
            self.assertIn("late collection abort", message)
            history = (
                config.output_dir
                / "after-evidence-history/attempt-1/harness-manifest-after.json"
            )
            self.assertEqual(history.read_text(), "first-pass-sentinel\n")
            current = json.loads((config.output_dir / "harness-manifest-after.json").read_text())
            self.assertIn("files", current)
            errors = (config.output_dir / "finalization-errors.json").read_text()
            self.assertIn("partial first-pass error", errors)
            self.assertIn("late collection abort", errors)
            artifacts = json.loads((config.output_dir / "artifact-manifest.json").read_text())
            self.assertIn(
                "after-evidence-history/attempt-1/harness-manifest-after.json",
                artifacts["files"],
            )
            self.assertIn("harness-manifest-after.json", artifacts["files"])

    def test_history_preserves_symlink_sidecars_and_nonregular_errors(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            output = root / "output"
            output.mkdir()
            data = b"first-pass-target\x00bytes\n"
            target = root / "target-sentinel"
            target.write_bytes(data)
            (output / "harness-manifest-after.json").symlink_to(target)
            (output / "acceptance-evidence-after.json").symlink_to(root / "missing-target")
            (output / "hashes-after.json").mkdir()
            errors: list[BaseException] = []
            workflow._preserve_after_attempt(output, errors)
            history = output / "after-evidence-history/attempt-1"
            name = "harness-manifest-after.json"
            self.assertEqual((history / f"{name}.symlink.txt").read_text(), str(target) + "\n")
            self.assertEqual((history / f"{name}.target").read_bytes(), data)
            self.assertEqual(
                (history / f"{name}.target.sha256").read_text(),
                hashlib.sha256(data).hexdigest() + "\n",
            )
            self.assertTrue((history / "acceptance-evidence-after.json.symlink.txt").is_file())
            self.assertTrue((history / "hashes-after.json.nonregular.txt").is_file())
            messages = [str(error) for error in errors]
            self.assertTrue(any("symlink" in message for message in messages))
            self.assertTrue(any("nonregular" in message for message in messages))
            self.assertTrue(any("could not preserve" in message for message in messages))
            with self.assertRaises(BenchError):
                evidence.write_artifact_manifest(output)
            artifacts = json.loads((output / "artifact-manifest.json").read_text())
            self.assertTrue(artifacts["errors"])
            self.assertTrue(artifacts["symlinks"])
            for sidecar in (
                f"{name}.symlink.txt", f"{name}.target", f"{name}.target.sha256",
                "acceptance-evidence-after.json.symlink.txt",
                "hashes-after.json.nonregular.txt",
            ):
                self.assertIn(f"after-evidence-history/attempt-1/{sidecar}", artifacts["files"])

    def test_history_covers_all_after_types_and_copy_faults(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            output = root / "output"
            output.mkdir()
            names = (
                "harness-manifest-after.json",
                "acceptance-evidence-after.json",
                "hashes-after.json",
                "provenance-evidence-after-base.json",
            )
            for name in names:
                (output / name).write_text(name + "\n")
            errors: list[BaseException] = []
            real_write = workflow._history_write_bytes

            def flaky_write(
                fd: int, name: str, data: bytes, error_sink: list[BaseException]
            ) -> None:
                if name == "acceptance-evidence-after.json":
                    raise OSError("injected history copy fault")
                real_write(fd, name, data, error_sink)

            with mock.patch.object(workflow, "_history_write_bytes", side_effect=flaky_write):
                workflow._preserve_after_attempt(output, errors)
            self.assertTrue(any("injected history copy fault" in str(error) for error in errors))
            history = output / "after-evidence-history/attempt-1"
            for name in (
                "harness-manifest-after.json",
                "hashes-after.json",
                "provenance-evidence-after-base.json",
            ):
                self.assertEqual((history / name).read_text(), name + "\n")
            self.assertFalse((history / "acceptance-evidence-after.json").exists())

    def test_target_write_fault_does_not_skip_hash_sidecar(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            output = root / "output"
            output.mkdir()
            data = b"independent-hash-write\n"
            target = root / "target"
            target.write_bytes(data)
            name = "harness-manifest-after.json"
            (output / name).symlink_to(target)
            history = output / "after-evidence-history/attempt-1"
            (history / f"{name}.target").mkdir(parents=True)
            errors: list[BaseException] = []
            workflow._preserve_after_attempt(output, errors)
            self.assertTrue(
                any(f"could not write history file {name}.target" in str(error) for error in errors)
            )
            self.assertEqual(
                (history / f"{name}.target.sha256").read_text(),
                hashlib.sha256(data).hexdigest() + "\n",
            )
            self.assertTrue(
                stat.S_ISREG((history / f"{name}.target.sha256").lstat().st_mode)
            )

    def test_history_replaces_destination_symlinks_without_external_writes(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            output = root / "output"
            output.mkdir()
            data = b"source-target-data\n"
            source_target = root / "source-target"
            source_target.write_bytes(data)
            (output / "harness-manifest-after.json").symlink_to(source_target)
            (output / "hashes-after.json").write_text("regular-source\n")
            history = output / "after-evidence-history/attempt-1"
            history.mkdir(parents=True)
            external_target = root / "external-target"
            external_target.write_bytes(b"external-target-must-not-change\n")
            external_copy = root / "external-copy"
            external_copy.write_bytes(b"external-copy-must-not-change\n")
            name = "harness-manifest-after.json"
            (history / f"{name}.target").symlink_to(external_target)
            (history / "hashes-after.json").symlink_to(external_copy)
            errors: list[BaseException] = []
            workflow._preserve_after_attempt(output, errors)
            self.assertEqual(external_target.read_bytes(), b"external-target-must-not-change\n")
            self.assertEqual(external_copy.read_bytes(), b"external-copy-must-not-change\n")
            self.assertTrue(stat.S_ISREG((history / f"{name}.target").lstat().st_mode))
            self.assertTrue(stat.S_ISREG((history / "hashes-after.json").lstat().st_mode))
            self.assertEqual((history / f"{name}.target").read_bytes(), data)
            self.assertEqual((history / "hashes-after.json").read_text(), "regular-source\n")

    def test_history_rejects_parent_symlink_without_external_writes(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            output = root / "output"
            output.mkdir()
            (output / "harness-manifest-after.json").write_text("source\n")
            external_history = root / "external-history"
            external_history.mkdir()
            sentinel = external_history / "sentinel"
            sentinel.write_bytes(b"parent-must-not-change\n")
            (output / "after-evidence-history").symlink_to(
                external_history, target_is_directory=True
            )
            errors: list[BaseException] = []
            workflow._preserve_after_attempt(output, errors)
            self.assertTrue(any("unsafe history parent" in str(error) for error in errors))
            self.assertEqual(sentinel.read_bytes(), b"parent-must-not-change\n")
            self.assertFalse((external_history / "attempt-1").exists())

    def test_full_workflow_preserves_symlink_history_before_rewrite(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            config = self.config(root)
            data = b"first-pass-full-workflow-target\n"
            target = root / "full-workflow-target"
            target.write_bytes(data)
            external = root / "external-sentinel"
            external.write_bytes(b"external-must-not-change\n")
            name = "harness-manifest-after.json"
            history = config.output_dir / "after-evidence-history/attempt-1"

            def late_collect(
                _config: CompareConfig,
                _identities: object,
                _harness: object,
                *,
                error_sink: list[BaseException],
                operations: object,
            ) -> list[BaseException]:
                history.mkdir(parents=True)
                (history / f"{name}.target").symlink_to(external)
                error_sink.append(BenchError("partial symlink first-pass"))
                (config.output_dir / "harness-manifest-after.json").symlink_to(target)
                raise BenchError("late symlink collection abort")

            with (
                mock.patch.object(workflow, "machine_evidence"),
                mock.patch.object(workflow, "tool_versions"),
                mock.patch.object(workflow, "_collect_after_evidence", side_effect=late_collect),
            ):
                with self.assertRaises(BenchError) as caught:
                    run_comparison(config)
            self.assertIn("partial symlink first-pass", str(caught.exception))
            self.assertEqual(target.read_bytes(), data)
            self.assertEqual(external.read_bytes(), b"external-must-not-change\n")
            rewritten = config.output_dir / name
            self.assertTrue(stat.S_ISREG(rewritten.lstat().st_mode))
            self.assertFalse(rewritten.is_symlink())
            self.assertIn("files", json.loads(rewritten.read_text()))
            self.assertTrue(stat.S_ISREG((history / f"{name}.target").lstat().st_mode))
            self.assertEqual((history / f"{name}.symlink.txt").read_text(), str(target) + "\n")
            self.assertEqual((history / f"{name}.target").read_bytes(), data)
            self.assertEqual(
                (history / f"{name}.target.sha256").read_text(),
                hashlib.sha256(data).hexdigest() + "\n",
            )
            errors = (config.output_dir / "finalization-errors.json").read_text()
            self.assertIn("first-pass after-evidence symlink", errors)
            artifacts = json.loads((config.output_dir / "artifact-manifest.json").read_text())
            for sidecar in (f"{name}.symlink.txt", f"{name}.target", f"{name}.target.sha256"):
                self.assertIn(f"after-evidence-history/attempt-1/{sidecar}", artifacts["files"])


if __name__ == "__main__":
    unittest.main()

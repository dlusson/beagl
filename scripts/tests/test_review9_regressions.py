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
import bench_compare.phases as phases
import bench_compare.workflow as workflow
from bench_compare.config import CompareConfig
from bench_compare.core import BenchError, InconclusiveMeasurement
from bench_compare.identity import ExecutableIdentity
from bench_compare.source import engine_source_sha256
from bench_compare.workflow import run_comparison


def sha(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def pinned_manifest(root: Path) -> tuple[Path, str]:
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
        "approved_candidates": [],
    }))
    return path, sha(path)


class Review9AcceptanceRecordTests(unittest.TestCase):
    def test_record_fields_are_required_and_exact(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            manifest_path, manifest_sha = pinned_manifest(root)
            output = root / "output"
            output.mkdir()
            record_path = output / "acceptance-validation.json"
            valid = {
                "manifest": str(manifest_path.resolve()),
                "manifest_sha256": manifest_sha,
                "expected_manifest_sha256": manifest_sha,
            }
            cases = (
                ("empty", {}, "manifest"),
                ("missing-alternate", {
                    "manifest": valid["manifest"], "manifest_sha256": manifest_sha,
                }, "expected_manifest_sha256"),
                ("null-alternate", {
                    **valid, "expected_manifest_sha256": None,
                }, "expected_manifest_sha256"),
                ("nonstring", {
                    **valid, "manifest": 17, "manifest_sha256": None,
                }, "manifest"),
            )
            with mock.patch.object(acceptance, "ACCEPTANCE_MANIFEST_SHA256", manifest_sha):
                record_path.write_text(json.dumps(valid))
                acceptance.verify_acceptance_evidence(output, root / "trust")
                self.assertEqual(
                    json.loads((output / "acceptance-evidence-after.json").read_text())["errors"],
                    [],
                )
                for name, record, field in cases:
                    with self.subTest(name=name):
                        record_path.write_text(json.dumps(record))
                        with self.assertRaises(BenchError):
                            acceptance.verify_acceptance_evidence(output, root / "trust")
                        after = json.loads((output / "acceptance-evidence-after.json").read_text())
                        self.assertTrue(after["errors"])
                        self.assertTrue(any(field in error for error in after["errors"]))
                        self.assertEqual(after["actual_manifest_sha256"], manifest_sha)


class Review9InventoryTests(unittest.TestCase):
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

    def test_fresh_copy_and_nested_discovery_are_checked_recursively(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            self.copy_harness(root)
            evidence.current_harness_manifest(root)
            nested = root / "scripts/tests/nested"
            nested.mkdir()
            (nested / "__init__.py").write_text("")
            (nested / "test_unregistered.py").write_text("# nested test\n")
            with self.assertRaises(BenchError) as caught:
                evidence.current_harness_manifest(root)
            message = str(caught.exception)
            self.assertIn("scripts/tests/nested/__init__.py", message)
            self.assertIn("scripts/tests/nested/test_unregistered.py", message)

    def test_inventory_rejects_symlink_identity(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            self.copy_harness(root)
            target = root / "outside.py"
            target.write_text("# outside\n")
            path = root / "scripts/tests/test_workflow.py"
            path.unlink()
            path.symlink_to(target)
            with self.assertRaises(BenchError) as caught:
                evidence.current_harness_manifest(root)
            self.assertIn("symlink", str(caught.exception))


class Review9ToolVersionTests(unittest.TestCase):
    def config(self, root: Path) -> CompareConfig:
        executable = make_fake_engine(root, "engine")
        return CompareConfig(
            root=ROOT,
            output_dir=root / "output",
            base_binary=executable,
            candidate_binary=executable,
            allow_identical=True,
            semantic_only=True,
            require_quiet=False,
        )

    def fake_run(self, command: list[str], error: Exception) -> subprocess.CompletedProcess[str]:
        if command[0] == "ps":
            return subprocess.CompletedProcess(
                command, 0, stdout="PID PPID PGID COMMAND ARGS\n", stderr=""
            )
        if command[0] == "rustc":
            raise error
        return subprocess.CompletedProcess(command, 0, stdout="ok\n", stderr="")

    def test_raw_version_exception_attempts_later_commands_in_full_workflow(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            config = self.config(root)
            error = UnicodeDecodeError("utf-8", b"\xff", 0, 1, "injected decode")
            with mock.patch.object(
                evidence, "run_bounded",
                side_effect=lambda command, _timeout: self.fake_run(command, error),
            ):
                with self.assertRaises(BenchError) as caught:
                    run_comparison(config)
            self.assertIn("injected decode", str(caught.exception))
            log = (config.output_dir / "tool-versions.txt").read_text()
            for name in ("rustc", "cargo", "fastchess", "python"):
                self.assertIn(name, log)
            summary = json.loads((config.output_dir / "summary.json").read_text())
            self.assertEqual(summary["decision"], "ERROR")

    def test_command_and_log_write_errors_are_aggregated_in_full_workflow(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            config = self.config(root)
            real_write_text = Path.write_text

            def flaky_write(path: Path, text: str, *args: object, **kwargs: object) -> int:
                if path == config.output_dir / "tool-versions.txt":
                    raise OSError("injected log write fault")
                return real_write_text(path, text, *args, **kwargs)

            with (
                mock.patch.object(
                    evidence, "run_bounded",
                    side_effect=lambda command, _timeout: self.fake_run(
                        command, BenchError("CLEANUP ERROR")
                    ),
                ),
                mock.patch.object(Path, "write_text", autospec=True, side_effect=flaky_write),
            ):
                with self.assertRaises(BenchError) as caught:
                    run_comparison(config)
            message = str(caught.exception)
            self.assertIn("CLEANUP ERROR", message)
            self.assertIn("injected log write fault", message)
            summary = json.loads((config.output_dir / "summary.json").read_text())
            self.assertEqual(summary["decision"], "ERROR")


class Review9SourceTests(unittest.TestCase):
    def test_target_segment_is_not_excluded_from_engine_fingerprint(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            source = root / "crates/engine/src/lib.rs"
            source.parent.mkdir(parents=True)
            source.write_text("pub fn engine() {}\n")
            baseline = engine_source_sha256(root)
            generated = root / "crates/engine/target/generated.rs"
            generated.parent.mkdir(parents=True)
            generated.write_text("pub fn generated() {}\n")
            self.assertNotEqual(engine_source_sha256(root), baseline)


class Review9WorkflowTests(unittest.TestCase):
    def test_full_workflow_preserves_official_reject_after_long_inconclusive(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            base = make_fake_engine(root, "base")
            candidate = make_fake_engine(root, "candidate")
            candidate.write_text(candidate.read_text() + "# distinct\n")
            fen = "8/8/8/8/8/8/4K3/4k3 w - - 0 1"

            def identity(path: Path, fingerprint: str) -> ExecutableIdentity:
                return ExecutableIdentity(
                    path=path,
                    sha256=sha(path),
                    origin="ref-build",
                    ref="ref",
                    source_commit="1" * 40,
                    source_tree="2" * 40,
                    lockfile_sha256=None,
                    source_diff_sha256=None,
                    build_command=None,
                    build_log=None,
                    provenance_verified=True,
                    engine_source_sha256=fingerprint,
                    bench_fens=(fen,),
                )

            identities = {
                "base": identity(base, "a" * 64),
                "candidate": identity(candidate, "b" * 64),
            }
            config = CompareConfig(
                root=ROOT,
                output_dir=root / "output",
                base_binary=base,
                candidate_binary=candidate,
                mode="acceptance",
                samples=2,
                warmups=0,
                bootstrap_resamples=20,
                long_indices=(0,),
                quiet_cooldown_seconds=0,
                require_quiet=False,
                expected_official_nodes=None,
            )
            semantic = {
                "mismatches": {"official": [], "long": []},
                "fixed_node_scope": "commanded budget only",
                "long_timing": {
                    "base": {"search_only_nps_status": "OK"},
                    "candidate": {"search_only_nps_status": "OK"},
                },
                "long_nodes": {"base": 2, "candidate": 2},
            }
            references = {"official": (), "long": ()}

            def prepare(config: CompareConfig, destination: dict[str, ExecutableIdentity]) -> None:
                destination.update(identities)
                (config.output_dir / "acceptance-validation.json").write_text(json.dumps({
                    "manifest": str((ROOT / "scripts/bench_compare/acceptance-v1.json").resolve()),
                    "manifest_sha256": acceptance.ACCEPTANCE_MANIFEST_SHA256,
                    "expected_manifest_sha256": acceptance.ACCEPTANCE_MANIFEST_SHA256,
                }))

            def fake_sample(
                _config: CompareConfig,
                kind: str,
                side: str,
                _identity: object,
                _fens: object,
                _long_fens: object,
                label: str,
                _long_nodes: int,
                _references: object,
            ) -> dict[str, object]:
                if kind == "long":
                    raise InconclusiveMeasurement(f"{label} zero time")
                return {
                    "nodes": 80,
                    "nps": 1000 if side == "base" else 500,
                    "semantic_sha256": "same",
                    "raw": {},
                }

            with (
                mock.patch.object(CompareConfig, "validate", return_value=None),
                mock.patch.object(workflow, "machine_evidence"),
                mock.patch.object(workflow, "tool_versions"),
                mock.patch.object(workflow, "_prepare_identities", side_effect=prepare),
                mock.patch.object(workflow, "require_identity_permission", return_value="distinct"),
                mock.patch.object(workflow, "validate_acceptance_identities"),
                mock.patch.object(workflow, "semantic_phase", return_value=(semantic, references)),
                mock.patch.object(phases, "machine_evidence"),
                mock.patch.object(phases, "_timed_sample", side_effect=fake_sample),
                mock.patch.object(phases, "semantic_digest", return_value="reference"),
            ):
                decision = run_comparison(config)
            self.assertEqual(decision, "REJECT")
            summary = json.loads((config.output_dir / "summary.json").read_text())
            self.assertEqual(summary["decision"], "REJECT")
            self.assertEqual(summary["finalization_errors"], [])
            self.assertEqual(
                summary["workloads"]["official"]["decision"], "REJECT_SPEED_GATE"
            )
            failure = json.loads((config.output_dir / "failure.json").read_text())
            self.assertEqual(failure["error_type"], "InconclusiveMeasurement")


if __name__ == "__main__":
    unittest.main()

from __future__ import annotations

import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import unittest
from unittest import mock

from test_bench_compare import ROOT

import bench_compare.acceptance as acceptance
import bench_compare.phases as phases
import bench_compare.provenance as provenance
from bench_compare.config import CompareConfig
from bench_compare.core import BenchError, InconclusiveMeasurement
from bench_compare.official import run_official
from bench_compare.process import run_bounded
from bench_compare.runner import run_uci_workload


FEN = "8/8/8/8/8/8/4K3/4k3 w - - 0 1"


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


class Review7DecisionTests(unittest.TestCase):
    def test_official_reject_survives_long_zero_time(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            output = root / "output"
            output.mkdir()
            config = CompareConfig(
                root=ROOT,
                output_dir=output,
                samples=2,
                warmups=0,
                bootstrap_resamples=20,
                long_indices=(0,),
                quiet_cooldown_seconds=0,
                require_quiet=False,
                mode="acceptance",
            )
            summaries: dict[str, object] = {}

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
                mock.patch.object(phases, "machine_evidence"),
                mock.patch.object(phases, "_timed_sample", side_effect=fake_sample),
                mock.patch.object(phases, "semantic_digest", return_value="reference"),
            ):
                with self.assertRaises(InconclusiveMeasurement):
                    phases.timing_phase(
                        config,
                        {"base": None, "candidate": None},
                        [FEN],
                        "distinct",
                        2,
                        {"official": (), "long": ()},
                        summaries=summaries,
                    )
            self.assertEqual(summaries["official"]["decision"], "REJECT_SPEED_GATE")
            self.assertEqual(
                phases.overall_decision(
                    "acceptance", "distinct", summaries, False,
                    measurement_inconclusive=True,
                ),
                "REJECT",
            )

    def test_semantic_error_is_not_relabelled_by_concurrent_quiet_failure(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            config = CompareConfig(root=ROOT, output_dir=root / "output")

            def quiet_observation(
                _output: Path, _require: bool, filename: str, **_kwargs: object
            ) -> None:
                if filename.endswith("-after.txt"):
                    raise InconclusiveMeasurement("concurrent busy machine")

            with (
                mock.patch.object(
                    phases,
                    "_timed_sample_unchecked",
                    side_effect=BenchError("semantic correctness failure"),
                ),
                mock.patch.object(phases, "machine_evidence", side_effect=quiet_observation),
                mock.patch.object(phases, "cpu_snapshot", return_value={}),
                mock.patch.object(phases, "cpu_accounting", return_value={}),
            ):
                with self.assertRaises(BenchError) as caught:
                    phases._timed_sample(
                        config, "long", "base", None, [], [], "semantic-error", 2, {}
                    )
            self.assertNotIsInstance(caught.exception, InconclusiveMeasurement)
            self.assertIn("semantic correctness failure", str(caught.exception))
            self.assertIn("concurrent busy machine", str(caught.exception))


class Review7CleanupTests(unittest.TestCase):
    def closed_pipe_orphan(self, root: Path, mode: str) -> tuple[Path, Path]:
        pidfile = root / f"{mode}.pid"
        script = root / f"{mode}.py"
        script.write_text(
            "#!/usr/bin/env python3\n"
            "import pathlib, subprocess, sys\n"
            "child = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(30)'], "
            "stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)\n"
            f"pathlib.Path({str(pidfile)!r}).write_text(str(child.pid))\n"
            f"mode = {mode!r}\n"
            "if mode == 'bounded':\n"
            "    raise SystemExit(0)\n"
            "if len(sys.argv) > 1 and sys.argv[1] == 'bench':\n"
            "    print('80 nodes 1000 nps', flush=True)\n"
            "    raise SystemExit(0)\n"
            "for raw in sys.stdin:\n"
            "    line = raw.strip()\n"
            "    if line == 'uci':\n"
            "        print('id name fake', flush=True)\n"
            "        print('uciok', flush=True)\n"
            "    elif line == 'isready':\n"
            "        print('readyok', flush=True)\n"
            "    elif line.startswith('go '):\n"
            "        print('info depth 1 seldepth 1 score cp 0 nodes 2 time 1 nps 1000 pv e2e4', flush=True)\n"
            "        print('bestmove e2e4', flush=True)\n"
            "    elif line == 'quit':\n"
            "        break\n"
        )
        script.chmod(0o755)
        return script, pidfile

    def assert_reaped(self, pidfile: Path) -> None:
        child_pid = int(pidfile.read_text())
        for _ in range(60):
            try:
                state = Path(f"/proc/{child_pid}/stat").read_text().split()[2]
            except (FileNotFoundError, ProcessLookupError):
                return
            if state == "Z":
                return
            time.sleep(0.05)
        self.fail(f"closed-pipe grandchild {child_pid} survived normal leader exit")

    def test_closed_pipe_grandchildren_are_killed_after_successful_leaders(self) -> None:
        for mode in ("bounded", "official", "uci"):
            with self.subTest(mode=mode), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                script, pidfile = self.closed_pipe_orphan(root, mode)
                if mode == "bounded":
                    completed = run_bounded([sys.executable, str(script)], 2.0)
                    self.assertEqual(completed.returncode, 0)
                elif mode == "official":
                    sample = run_official(script, 4, 2.0, root / "official.log")
                    self.assertEqual(sample.nodes, 80)
                else:
                    result = run_uci_workload(
                        script, sha(script), [FEN], lambda _index: "go depth 1", 2.0,
                        root / "uci.transcript.log", root / "uci.stderr.log",
                    )
                    self.assertEqual(len(result.positions), 1)
                self.assert_reaped(pidfile)


class Review7AfterEvidenceTests(unittest.TestCase):
    def test_record_symlink_loop_and_alternate_rogue_pin_do_not_skip_approvals(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            diff = root / "candidate.diff"
            review = root / "review.md"
            diff.write_text("diff\n")
            review.write_text("review\n")
            manifest_path, manifest_sha = pinned_manifest(root, [approval(diff, review)])
            loop = root / "record-loop"
            loop.symlink_to(loop)
            output = root / "output"
            output.mkdir()
            (output / "acceptance-validation.json").write_text(json.dumps({
                "manifest": str(loop),
                "manifest_sha256": manifest_sha,
                "expected_manifest_sha256": "0" * 64,
            }))
            with mock.patch.object(acceptance, "ACCEPTANCE_MANIFEST_SHA256", manifest_sha):
                with self.assertRaises(BenchError):
                    acceptance.verify_acceptance_evidence(output, root / "trust")
            after = json.loads((output / "acceptance-evidence-after.json").read_text())
            self.assertTrue(any("path observation failed" in e for e in after["errors"]))
            self.assertTrue(any("expected_manifest_sha256" in e for e in after["errors"]))
            self.assertEqual(after["actual_manifest_sha256"], manifest_sha)
            self.assertIn(str(diff.resolve()), after["approval_evidence"])
            self.assertIn(str(review.resolve()), after["approval_evidence"])
            self.assertEqual(
                after["approval_evidence"][str(review.resolve())]["actual_sha256"], sha(review)
            )

    def test_first_approval_resolve_failure_still_checks_second_file(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            loop = root / "approval-loop"
            loop.symlink_to(loop)
            review = root / "review.md"
            review.write_text("review\n")
            diff = root / "missing-diff"
            diff.write_text("diff\n")
            entry = approval(diff, review)
            entry["reviewed_diff"] = str(loop)
            entry["reviewed_diff_sha256"] = "0" * 64
            _manifest_path, manifest_sha = pinned_manifest(root, [entry])
            output = root / "output"
            output.mkdir()
            (output / "acceptance-validation.json").write_text("{}")
            with mock.patch.object(acceptance, "ACCEPTANCE_MANIFEST_SHA256", manifest_sha):
                with self.assertRaises(BenchError):
                    acceptance.verify_acceptance_evidence(output, root / "trust")
            after = json.loads((output / "acceptance-evidence-after.json").read_text())
            self.assertTrue(any("path observation failed" in e for e in after["errors"]))
            self.assertEqual(
                after["approval_evidence"][str(review.resolve())]["actual_sha256"], sha(review)
            )

    def test_frozen_missing_first_and_second_evidence_preserve_full_after_state(self) -> None:
        for missing in ("source_archive", "source_diff"):
            with self.subTest(missing=missing), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                manifest_path = root / "provenance.json"
                manifest_path.write_text("manifest\n")
                values: dict[str, object] = {}
                for field, _hash_field in provenance._PATH_HASH_PAIRS:
                    path = root / field
                    if field != missing:
                        path.write_text(field + "\n")
                    values[field] = str(path)
                    values[field + "_sha256"] = sha(path) if path.exists() else "0" * 64
                after_path = root / "after.json"
                with self.assertRaises(BenchError):
                    provenance.verify_frozen_evidence(
                        manifest_path, sha(manifest_path), values, after_path
                    )
                after = json.loads(after_path.read_text())
                self.assertEqual(set(after["evidence"]), {
                    field for field, _hash_field in provenance._PATH_HASH_PAIRS
                })
                self.assertTrue(after["errors"])
                for field, _hash_field in provenance._PATH_HASH_PAIRS:
                    if field != missing:
                        self.assertIsNotNone(after["evidence"][field]["actual_sha256"])
                self.assertIn("error", after["evidence"][missing])


if __name__ == "__main__":
    unittest.main()

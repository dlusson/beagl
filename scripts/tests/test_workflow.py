from __future__ import annotations

import json
from pathlib import Path
import sys
import tempfile
import time
import unittest
from typing import Any
from unittest import mock

from test_bench_compare import ROOT, make_fake_engine

import bench_compare.phases as phases
import bench_compare.workflow as workflow
from bench_compare.config import CompareConfig
from bench_compare.core import BenchError, InconclusiveMeasurement, sha256_file
from bench_compare.identity import prepare_frozen
from bench_compare.official import run_official
from bench_compare.process import run_bounded
from bench_compare.runner import run_uci_workload
from bench_compare.workflow import run_comparison


class WorkflowTests(unittest.TestCase):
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

    def test_uci_timeout_is_bounded_and_transcript_survives(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            for hang in ("uci", "ready", "bestmove", "quit"):
                with self.subTest(hang=hang):
                    executable = make_fake_engine(root, f"hang-{hang}", hang=hang)
                    transcript = root / f"{hang}.transcript.log"
                    started = time.monotonic()
                    with self.assertRaises(BenchError):
                        run_uci_workload(
                            executable,
                            sha256_file(executable),
                            ["8/8/8/8/8/8/4K3/4k3 w - - 0 1"],
                            lambda _index: "go depth 1",
                            0.1,
                            transcript,
                            root / f"{hang}.stderr.log",
                        )
                    self.assertLess(time.monotonic() - started, 4.0)
                    text = transcript.read_text()
                    self.assertIn("END", text)
                    if hang in {"bestmove", "quit"}:
                        self.assertIn("go depth 1", text)

    def test_official_and_build_timeouts_preserve_logs(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            executable = make_fake_engine(root, "official-hang", bench_hang=True)
            official_log = root / "new/raw/official.log"
            with self.assertRaises(BenchError):
                run_official(executable, 4, 0.1, official_log)
            self.assertIn("error=", official_log.read_text())
            build_log = root / "new/build/build.log"
            with self.assertRaises(BenchError):
                run_bounded(
                    [sys.executable, "-c", "import time; time.sleep(5)"],
                    0.1,
                    log_path=build_log,
                )
            self.assertIn("TIMEOUT", build_log.read_text())

    def test_timeout_kills_surviving_grandchildren(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            child_pid_path = root / "child.pid"
            script = root / "parent.py"
            script.write_text(
                "import pathlib, subprocess, sys, time\n"
                "child = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(30)'])\n"
                f"pathlib.Path({str(child_pid_path)!r}).write_text(str(child.pid))\n"
                "print('ready', flush=True)\n"
                "time.sleep(30)\n"
            )
            with self.assertRaises(BenchError):
                run_bounded([sys.executable, str(script)], 0.5)
            child_pid = int(child_pid_path.read_text())
            for _ in range(40):
                try:
                    state = Path(f"/proc/{child_pid}/stat").read_text().split()[2]
                except FileNotFoundError:
                    break
                if state == "Z":
                    break
                time.sleep(0.05)
            else:
                self.fail(f"grandchild {child_pid} survived process-group cleanup")

    def test_original_fen_indices_survive_subset_workloads(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            executable = make_fake_engine(root, "indices")
            fen = "8/8/8/8/8/8/4K3/4k3 w - - 0 1"
            calls: list[int] = []
            result = run_uci_workload(
                executable,
                sha256_file(executable),
                [(35, fen), (36, fen)],
                lambda index: calls.append(index) or "go depth 1",
                1.0,
                root / "indices.transcript.log",
                root / "indices.stderr.log",
            )
            self.assertEqual(calls, [35, 36])
            self.assertEqual([position.index for position in result.positions], [35, 36])
            self.assertEqual(
                [item["index"] for item in result.to_dict()["semantics"]], [35, 36]
            )

    def test_semantic_workflow_and_mismatch_failures(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            base = make_fake_engine(root, "base")
            candidate = make_fake_engine(root, "candidate")
            candidate.write_text(candidate.read_text() + "# distinct\n")
            decision = run_comparison(self.config(root, base, candidate, root / "pass"))
            self.assertEqual(decision, "DIAGNOSTIC_SEMANTIC_PASS")
            self.assertTrue((root / "pass" / "semantic-report.json").is_file())
            report = (root / "pass" / "report.md").read_text()
            self.assertIn("No timed samples, warmups, orders, or A/A characterization", report)
            self.assertTrue((root / "pass" / "harness-manifest.json").is_file())
            self.assertTrue((root / "pass" / "harness-manifest-after.json").is_file())
            self.assertTrue((root / "pass" / "artifact-manifest.json").is_file())
            summary = json.loads((root / "pass" / "summary.json").read_text())
            self.assertIsNone(summary["actual_total_nodes_consumed"])
            mutations = (
                ("score", {"score_delta": 1}),
                ("nodes", {"final_nodes": 3}),
                ("seldepth", {"seldepth_delta": 1}),
                ("iteration", {"extra_iteration": True}),
            )
            for name, mutation in mutations:
                with self.subTest(name=name):
                    bad = make_fake_engine(root, f"bad-{name}", **mutation)
                    output = root / f"bad-{name}-output"
                    with self.assertRaises(BenchError):
                        run_comparison(self.config(root, base, bad, output))
                    failure = json.loads((output / "failure.json").read_text())
                    self.assertEqual(failure["stage"], "semantic")

    def test_stale_output_is_preserved_and_bad_index_is_recorded(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            base = make_fake_engine(root, "base")
            candidate = make_fake_engine(root, "candidate")
            candidate.write_text(candidate.read_text() + "# distinct\n")
            stale = root / "stale"
            stale.mkdir()
            sentinel = stale / "sentinel.txt"
            sentinel.write_text("preserve me")
            with self.assertRaises(BenchError):
                run_comparison(self.config(root, base, candidate, stale))
            self.assertEqual(sentinel.read_text(), "preserve me")
            self.assertFalse((stale / "failure.json").exists())

            bad_output = root / "bad-index"
            with self.assertRaises(BenchError) as caught:
                run_comparison(self.config(
                    root, base, candidate, bad_output, long_indices=(40,)
                ))
            self.assertNotIsInstance(caught.exception, IndexError)
            failure = json.loads((bad_output / "failure.json").read_text())
            self.assertEqual(failure["stage"], "semantic")
            self.assertEqual(failure["error_type"], "BenchError")

    def test_identical_input_requires_explicit_permission(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            base = make_fake_engine(root, "same")
            with self.assertRaises(BenchError):
                run_comparison(self.config(
                    root, base, base, root / "rejected", allow_identical=False
                ))
            self.assertTrue((root / "rejected" / "failure.json").is_file())

    def test_small_end_to_end_aa_workflow(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            base = make_fake_engine(root, "aa")
            decision = run_comparison(self.config(
                root,
                base,
                base,
                root / "aa-output",
                semantic_only=False,
                allow_identical=True,
            ))
            self.assertEqual(decision, "DIAGNOSTIC_TIMING_COMPLETE")
            for kind in ("official", "long"):
                samples = json.loads((root / "aa-output" / f"{kind}-samples.json").read_text())
                self.assertEqual(len(samples), 2)
                self.assertEqual({sample["order"] for sample in samples}, {"AB", "BA"})
                for sample in samples:
                    self.assertEqual(sample["a_semantic_sha256"], sample["b_semantic_sha256"])
                    self.assertIn("cpu_accounting", sample["base_raw"])
                    self.assertIn("cpu_accounting", sample["candidate_raw"])
            summary = json.loads((root / "aa-output" / "summary.json").read_text())
            self.assertEqual(summary["identity_class"], "byte-identical")
            self.assertEqual(summary["mode"], "diagnostic")
            for workload in summary["workloads"].values():
                self.assertEqual(workload["decision"], "DIAGNOSTIC_ONLY")
            self.assertTrue((root / "aa-output" / "machine-timing.txt").is_file())
            self.assertTrue((root / "aa-output" / "machine-after.txt").is_file())
            for kind in ("official", "long"):
                self.assertTrue((root / "aa-output" / f"machine-{kind}-pair-01.txt").is_file())
                self.assertTrue((root / "aa-output" / f"machine-{kind}-pair-02.txt").is_file())

    def test_timed_semantic_drift_and_zero_time_are_not_speed_samples(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            base = make_fake_engine(root, "timed-base")
            drift = make_fake_engine(root, "timed-drift", score_delta=1)
            zero = make_fake_engine(root, "timed-zero", final_time=0)
            fen = "8/8/8/8/8/8/4K3/4k3 w - - 0 1"
            indexed = [(35, fen)]
            reference = run_uci_workload(
                base, sha256_file(base), indexed, lambda _index: "go depth 3", 1.0,
                root / "reference.transcript.log", root / "reference.stderr.log",
            )
            references = {"long": reference.positions, "official": reference.positions}
            config = self.config(
                root, base, drift, root / "timed-output", semantic_only=False,
                long_indices=(35,),
            )
            with self.assertRaises(BenchError):
                phases._timed_sample_unchecked(
                    config, "long", "candidate", prepare_frozen(ROOT, drift),
                    indexed, indexed, "drift", 2, references,
                )
            zero_config = self.config(
                root, base, zero, root / "zero-output", semantic_only=False,
                long_indices=(35,),
            )
            with self.assertRaises(InconclusiveMeasurement):
                phases._timed_sample_unchecked(
                    zero_config, "long", "candidate", prepare_frozen(ROOT, zero),
                    indexed, indexed, "zero", 2, references,
                )

    def test_semantic_only_zero_time_is_inconclusive(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            base = make_fake_engine(root, "zero-semantic", final_time=0)
            output = root / "zero-semantic-output"
            decision = run_comparison(self.config(root, base, base, output))
            self.assertEqual(decision, "DIAGNOSTIC_INCONCLUSIVE")
            failure = json.loads((output / "failure.json").read_text())
            self.assertEqual(failure["stage"], "timing")
            self.assertEqual(failure["error_type"], "InconclusiveMeasurement")
            semantic = json.loads((output / "semantic-report.json").read_text())
            self.assertEqual(semantic["mismatches"], {"official": [], "long": []})
            self.assertTrue((output / "harness-manifest-after.json").is_file())

    def test_zero_time_and_harness_tamper_preserve_final_evidence(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            base = make_fake_engine(root, "zero-harness-tamper", final_time=0)
            output = root / "zero-harness-tamper-output"
            after = {
                "files": {"rogue": {"sha256": "0" * 64, "bytes": 1}},
                "python": "test",
                "platform": "test",
            }
            with mock.patch.object(workflow, "current_harness_manifest", return_value=after):
                with self.assertRaises(BenchError):
                    run_comparison(self.config(root, base, base, output))
            summary = json.loads((output / "summary.json").read_text())
            self.assertEqual(summary["decision"], "EVIDENCE_FAILURE")
            primary = json.loads((output / "failure.json").read_text())
            self.assertEqual(primary["error_type"], "InconclusiveMeasurement")
            self.assertEqual(
                json.loads((output / "harness-manifest-after.json").read_text()), after
            )
            artifacts = json.loads((output / "artifact-manifest.json").read_text())
            for name in (
                "harness-manifest-after.json", "finalization-errors.json", "summary.json"
            ):
                self.assertIn(name, artifacts["files"])

    def test_overall_decision_reject_dominates_inconclusive(self) -> None:
        def summaries(*decisions: str) -> dict[str, Any]:
            return {
                kind: {"decision": decision}
                for kind, decision in zip(("official", "long"), decisions)
            }

        self.assertEqual(
            phases.overall_decision(
                "acceptance", "distinct",
                summaries("REJECT_SPEED_GATE", "INCONCLUSIVE_INTERVAL_SPANS_1"), False,
            ),
            "REJECT",
        )
        self.assertEqual(
            phases.overall_decision(
                "acceptance", "distinct",
                summaries("PASS_SPEEDUP", "INCONCLUSIVE_INTERVAL_SPANS_1"), False,
            ),
            "INCONCLUSIVE",
        )
        self.assertEqual(
            phases.overall_decision(
                "acceptance", "distinct", summaries("PASS_SPEEDUP", "PASS_SPEEDUP"), False
            ),
            "PASS_SPEEDUP",
        )
        self.assertEqual(
            phases.overall_decision("acceptance", "unverified-provenance", {}, False),
            "INCONCLUSIVE_PROVENANCE",
        )


if __name__ == "__main__":
    unittest.main()

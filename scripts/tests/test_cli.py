from __future__ import annotations

from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest import mock

from test_bench_compare import ROOT

import compare_bench
import bench_compare.evidence as evidence
from bench_compare.config import CompareConfig
from bench_compare.core import BenchError, InconclusiveMeasurement
from bench_compare.evidence import CpuSnapshot, cpu_accounting, require_valid_cpu


class CliAndValidationTests(unittest.TestCase):
    def cli_config(
        self, indices: str = "0,1,10,11,20,25,30,34,35,36,37,38", *extra: str
    ) -> CompareConfig:
        parser = compare_bench.build_parser()
        args = parser.parse_args([
            "--base-ref", "base",
            "--candidate-ref", "candidate",
            "--long-indices", indices,
            "--output-dir", str(ROOT / "results/platform-first/01-bench-tools/cli-unused"),
            *extra,
        ])
        return compare_bench._config_from_args(parser, args, ROOT)

    def test_cli_reproduces_custom_long_workload_and_optional_node_gate(self) -> None:
        config = self.cli_config("0,35,36", "--no-expected-nodes")
        config.validate()
        self.assertEqual(config.long_indices, (0, 35, 36))
        self.assertIsNone(config.expected_official_nodes)

    def test_invalid_cli_and_config_options_fail_closed(self) -> None:
        for indices in ("", "-1", "1,1", "not-a-number"):
            with self.subTest(indices=indices), self.assertRaises(BenchError):
                self.cli_config(indices).validate()
        config = self.cli_config("0", "--expected-nodes", "0")
        with self.assertRaises(BenchError):
            config.validate()

    def test_acceptance_mode_enforces_every_registered_gate(self) -> None:
        registered = "0,1,10,11,20,25,30,34,35,36,37,38"
        self.cli_config(registered, "--acceptance").validate()
        bypasses = (
            ("--acceptance", "--no-expected-nodes"),
            ("--acceptance", "--no-quiet-check"),
            ("--acceptance", "--semantic-only"),
            ("--acceptance", "--samples", "2"),
            ("--acceptance", "--depth", "1"),
            ("--acceptance", "--long-indices", "0"),
            ("--acceptance", "--seed", "1"),
            ("--acceptance", "--quiet-cooldown-seconds", "0"),
        )
        for arguments in bypasses:
            with self.subTest(arguments=arguments), self.assertRaises(BenchError):
                self.cli_config(registered, *arguments).validate()

    def test_decision_exit_codes_separate_diagnostics_from_acceptance(self) -> None:
        expected = {
            "PASS_SPEEDUP": 0,
            "AA_CONTROL_COMPLETE": 0,
            "INCONCLUSIVE": 3,
            "INCONCLUSIVE_PROVENANCE": 3,
            "REJECT": 2,
            "DIAGNOSTIC_SEMANTIC_PASS": 10,
            "DIAGNOSTIC_TIMING_COMPLETE": 10,
            "DIAGNOSTIC_INCONCLUSIVE": 10,
        }
        for decision, code in expected.items():
            with self.subTest(decision=decision):
                self.assertEqual(compare_bench.exit_code_for_decision(decision), code)

    def test_machine_gate_detects_external_busy_without_own_load_false_positive(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            output = Path(temporary)
            busy_ps = subprocess.CompletedProcess(
                ["ps"], 0,
                stdout=(
                    "PID PPID PGID COMMAND ARGS\n"
                    "123 1 999 cargo cargo build\n"
                    "999 1 999 python unrelated\n"
                ),
                stderr="",
            )
            with (
                mock.patch.object(evidence, "run_bounded", return_value=busy_ps),
                mock.patch.object(evidence.os, "getloadavg", return_value=(0.0, 0.0, 0.0)),
                mock.patch.object(evidence.os, "getpgrp", return_value=100),
            ):
                with self.assertRaises(BenchError):
                    evidence.machine_evidence(output, True, "busy.txt", enforce_load=False)
            text = (output / "busy.txt").read_text()
            self.assertIn("cargo", text)
            self.assertNotIn("unrelated", text)
            idle_ps = subprocess.CompletedProcess(
                ["ps"], 0, stdout="PID PPID PGID COMMAND ARGS\n", stderr=""
            )
            with (
                mock.patch.object(evidence, "run_bounded", return_value=idle_ps),
                mock.patch.object(evidence.os, "getloadavg", return_value=(50.0, 50.0, 50.0)),
                mock.patch.object(evidence.os, "getpgrp", return_value=100),
            ):
                evidence.machine_evidence(output, True, "own-load.txt", enforce_load=False)
                with self.assertRaises(BenchError):
                    evidence.machine_evidence(output, True, "initial-load.txt", enforce_load=True)

    def test_machine_observation_failure_and_external_cpu_are_fail_closed(self) -> None:
        active, steal = evidence._parse_proc_stat(
            "cpu 100 0 100 1000 100 0 0 20 0 0", 100
        )
        self.assertAlmostEqual(active, 2.2)
        self.assertAlmostEqual(steal, 0.2)
        with tempfile.TemporaryDirectory() as temporary:
            output = Path(temporary)
            failed = subprocess.CompletedProcess(["ps"], 1, stdout="", stderr="denied")
            with mock.patch.object(evidence, "run_bounded", return_value=failed):
                with self.assertRaises(BenchError):
                    evidence.machine_evidence(output, False, "failed-ps.txt")
        before = CpuSnapshot(0, 100.0, 0.0, 10.0, 5.0)
        quiet = CpuSnapshot(1_000_000_000, 100.5, 0.0, 10.2, 5.29)
        accounting = cpu_accounting(before, quiet)
        self.assertEqual(accounting["status"], "OK")
        busy = CpuSnapshot(1_000_000_000, 101.0, 0.0, 10.2, 5.29)
        invalid = cpu_accounting(before, busy)
        self.assertEqual(invalid["status"], "INCONCLUSIVE_EXTERNAL_CPU")
        with self.assertRaises(InconclusiveMeasurement):
            require_valid_cpu(invalid, True, "unit-test")
        stolen = CpuSnapshot(1_000_000_000, 100.5, 0.02, 10.2, 5.29)
        self.assertEqual(cpu_accounting(before, stolen)["status"], "INCONCLUSIVE_EXTERNAL_CPU")


if __name__ == "__main__":
    unittest.main()

import argparse
import hashlib
import json
from pathlib import Path
import shutil
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
sys.path.insert(0, str(Path(__file__).resolve().parent))

import ci_checks as checks
import ci_fixtures
import ci_gate
import ci_validate as validate

SHA = "0123456789abcdef0123456789abcdef01234567"
RUN_ID = 123
ATTEMPT = 2


def perft_log(depth):
    counts, _ = checks.PERFT_CASES[depth]
    lines = ["running 1 test"]
    for name, count in zip(checks.CASE_NAMES, counts, strict=True):
        lines.extend((f"running {name} depth {depth} (expected {count})", f"passed {name} depth {depth}: {count} nodes"))
    lines.extend((f"test {checks.PERFT_NAMES[depth]} ... ok", f"test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 4 filtered out; finished in {depth}.25s"))
    return "\n".join(lines) + "\n"


def parallel_perft_log():
    lines = ["running 19 tests"]
    lines.extend(f"test {name} ... ok" for name in sorted(checks.PARALLEL_PERFT_TESTS))
    lines.extend(("", "test result: ok. 19 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.25s"))
    return "\n".join(lines) + "\n"


def compliance_log(script=False):
    lines = [f"Passed Step {index}: synthetic" for index in range(1, 41)] + ["Engine passed all compliance checks."]
    if script:
        lines += ["compliance assertions: rc=0 passed=40 failed=0 success_marker=1", "compliance gate PASS: 40/40 checks for /tmp/engine"]
    return "\n".join(lines) + "\n"


def workspace_log():
    return f"""Running unittests src/lib.rs (/tmp/build/bench/out/bench)
running 7 tests
test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
Running tests/engine_fens.rs (/tmp/build/bench/out/engine_fens)
running 1 tests
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
Running tests/puzzle_runner.rs (/tmp/build/bench/out/puzzle_runner)
running 2 tests
test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
Running unittests src/lib.rs (/tmp/build/engine/out/engine)
running 139 tests
test result: ok. 139 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.01s
Running tests/allocation.rs (/tmp/build/engine/out/allocation)
running 1 tests
test board_movegen_eval_and_search_do_not_allocate ... ok
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
Running tests/perft.rs (/tmp/build/engine/out/perft)
running 5 tests
test standard_positions_depths_1_through_3 ... ok
test tricky_en_passant_castling_and_promotion_positions ... ok
test result: ok. 2 passed; 0 failed; 3 ignored; 0 measured; 0 filtered out; finished in 0.01s
Running tests/perft_parallel.rs (/tmp/build/engine/out/perft_parallel)
{parallel_perft_log()}Running tests/shakmaty_fuzz.rs (/tmp/build/engine/out/shakmaty_fuzz)
running 4 tests
test special_move_state_transitions ... ok
test castling_respects_origin_transit_and_destination_attacks ... ok
test targeted_tricky_positions ... ok
test random_oracle_games ... ok
test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.01s
"""


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


class GateFixture:
    def __init__(self, root):
        self.root = root
        self.producers = root / "producers"
        self.producers.mkdir()
        self.suite = ci_fixtures.SMOKE_SUITE
        results = ci_fixtures.smoke_results()
        full_solves = sum(results.values())
        buckets = ci_fixtures.smoke_buckets(results)
        self.smoke = {
            "engine_name": "Beagl", "git_sha": SHA[:7], "timestamp_utc": "2026-01-01T00:00:00Z", "suite": "smoke_100",
            "budget": {"type": "nodes", "value": 25000},
            "summary": {
                "total_puzzles": 100, "first_move_acc": 0.75, "full_solve_acc": full_solves / 100,
                "move_acc": 0.8, "avg_nps": 1000, "total_wall_ms": 1,
            },
            **buckets,
            "errors": {}, "puzzle_results": results,
        }
        self.release_hashes = None
        for job in ci_gate.PRODUCER_JOBS:
            getattr(self, job.replace("-", "_"))()

    def directory(self, job):
        return self.producers / f"ci-{job}-{SHA}-{RUN_ID}-{ATTEMPT}"

    def make_job(self, job):
        directory = self.directory(job)
        directory.mkdir()
        metadata = {
            "schema": "beagl-ci-metadata-v1", "job": job, "sha": SHA, "head_sha": SHA,
            "run_id": RUN_ID, "run_attempt": ATTEMPT, "event": "push", "clean": True,
        }
        (directory / "metadata.json").write_text(json.dumps(metadata))
        for name in ci_gate.REQUIRED_EXITS[job]:
            (directory / name).write_text("0\n")
        return directory

    def report(self, directory, name, details=None):
        path = directory / f"validation-{name}.json"
        path.write_text(json.dumps({"schema": "beagl-ci-check-v1", "check": name, "status": "pass", "details": details or {}}))
        path.with_suffix(".exit").write_text("0\n")

    def finalize(self, job):
        directory = self.directory(job)
        output = directory / "artifact-manifest.json"
        report = validate.build_manifest(directory, job, SHA, RUN_ID, ATTEMPT, output)
        validate.write_json(output, report)
        (directory / "manifest.exit").write_text("0\n")

    def quality(self):
        directory = self.make_job("quality")
        (directory / "workspace.log").write_text(workspace_log())
        names = "".join(f"{name}: test\n" for name in sorted(checks.ORIGINAL_PERFT_TESTS)) + "5 tests, 0 benchmarks\n"
        (directory / "perft-test-list.txt").write_text(names)
        parallel_names = "".join(f"{name}: test\n" for name in sorted(checks.PARALLEL_PERFT_TESTS)) + "19 tests, 0 benchmarks\n"
        (directory / "parallel-perft-test-list.txt").write_text(parallel_names)
        python_lines = [f"test_{index:02d} (synthetic) ... ok" for index in range(checks.EXPECTED_PYTHON_TESTS)]
        python_lines += ["", "----------------------------------------------------------------------", f"Ran {checks.EXPECTED_PYTHON_TESTS} tests in 0.01s", "", "OK"]
        (directory / "python-tests.log").write_text("\n".join(python_lines) + "\n")
        self.report(directory, "workspace")
        self.report(directory, "test-list")
        self.report(directory, "parallel-test-list")
        self.report(directory, "python-tests", {"tests": checks.EXPECTED_PYTHON_TESTS})
        self.finalize("quality")

    def debug_perft(self):
        directory = self.make_job("debug-perft")
        for depth in (4, 5):
            (directory / f"perft-d{depth}.log").write_text(perft_log(depth))
            self.report(directory, f"d{depth}")
        self.finalize("debug-perft")

    def release_build(self):
        directory = self.make_job("release-build")
        binary_names = ("engine", "bench", "perft-test", "perft-parallel-test")
        for name in binary_names:
            (directory / name).write_bytes(name.encode())
        self.release_hashes = {name: digest(directory / name) for name in binary_names}
        (directory / "SHA256SUMS").write_text("".join(f"{value}  {name}\n" for name, value in self.release_hashes.items()))
        self.report(directory, "cargo-executable", {"executable": "/tmp/perft-test", "sha256": self.release_hashes["perft-test"]})
        self.report(directory, "parallel-cargo-executable", {"executable": "/tmp/perft-parallel-test", "sha256": self.release_hashes["perft-parallel-test"]})
        self.report(directory, "binaries", self.release_hashes)
        self.finalize("release-build")

    def producer_copy(self, directory):
        (directory / "producer-SHA256SUMS").write_text("".join(f"{value}  {name}\n" for name, value in self.release_hashes.items()))

    def before_after(self, directory, binary):
        for phase in ("before", "after"):
            (directory / f"{binary}-{phase}.sha256").write_text(f"{self.release_hashes[binary]}  /tmp/{binary}\n")

    def release_perft(self):
        directory = self.make_job("release-perft")
        self.producer_copy(directory)
        self.before_after(directory, "perft-test")
        self.before_after(directory, "perft-parallel-test")
        (directory / "perft-d6.log").write_text(perft_log(6))
        (directory / "parallel-perft.log").write_text(parallel_perft_log())
        self.report(directory, "producer")
        self.report(directory, "d6")
        self.report(directory, "parallel")
        self.finalize("release-perft")

    def release_validation(self):
        directory = self.make_job("release-validation")
        self.producer_copy(directory)
        self.before_after(directory, "engine")
        self.before_after(directory, "bench")
        (directory / "fastchess-compliance.log").write_text(compliance_log())
        (directory / "script-compliance.log").write_text(compliance_log(script=True))
        (directory / "bench_output.txt").write_text("332502 nodes 100 nps\n")
        (directory / "bench_output_second.txt").write_text("332502 nodes 101 nps\n")
        (directory / "smoke_results.json").write_text(json.dumps(self.smoke))
        (directory / "smoke_report.md").write_text(f"Git SHA: `{SHA[:7]}`\n")
        (directory / "fastchess-version.log").write_text(checks.FASTCHESS_VERSION + "\n")
        (directory / "fastchess-binary-sha256.txt").write_text(checks.FASTCHESS_BINARY_SHA256 + "  fastchess\n")
        (directory / "fastchess-archive-sha256.txt").write_text(checks.FASTCHESS_ARCHIVE_SHA256 + "  archive.tar\n")
        for name in ("producer", "fastchess", "compliance-raw", "compliance-script", "bench", "bench-second", "smoke"):
            self.report(directory, name)
        self.finalize("release-validation")

    def args(self):
        needs = {job: {"result": "success"} for job in ci_gate.PRODUCER_JOBS}
        return argparse.Namespace(
            producers=self.producers, expected_sha=SHA, run_id=RUN_ID, run_attempt=ATTEMPT,
            needs_json=json.dumps(needs), suite=self.suite, output=self.root / "gate.json",
        )


class GateTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory(prefix="beagl-ci-gate-test-")
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.fixture = GateFixture(self.root)

    def test_complete_producer_set_passes(self):
        report = ci_gate.run_gate(self.fixture.args())
        self.assertEqual(report["status"], "pass")
        self.assertEqual(set(report["jobs"]), set(ci_gate.PRODUCER_JOBS))
        self.assertEqual(report["jobs"]["debug-perft"]["details"]["depth_4"]["total"], 10746536)
        self.assertEqual(report["jobs"]["quality"]["details"]["parallel_test_list"]["count"], 19)
        self.assertEqual(report["jobs"]["release-perft"]["details"]["depth_6"]["total"], 18839030791)
        self.assertEqual(report["jobs"]["release-perft"]["details"]["parallel_perft"]["count"], 19)

    def test_needs_skip_is_red(self):
        args = self.fixture.args()
        needs = json.loads(args.needs_json)
        needs["quality"]["result"] = "skipped"
        args.needs_json = json.dumps(needs)
        with self.assertRaises(checks.CheckError):
            ci_gate.run_gate(args)

    def test_missing_artifact_is_red(self):
        shutil.rmtree(self.fixture.directory("quality"))
        with self.assertRaises(checks.CheckError):
            ci_gate.run_gate(self.fixture.args())

    def test_binary_tampering_is_red(self):
        (self.fixture.directory("release-build") / "engine").write_bytes(b"tampered")
        self.fixture.finalize("release-build")
        with self.assertRaisesRegex(checks.CheckError, "SHA256 mismatch: engine"):
            ci_gate.run_gate(self.fixture.args())

    def test_log_tampering_is_red(self):
        path = self.fixture.directory("debug-perft") / "perft-d4.log"
        original = path.read_text()
        path.write_text(original.replace("passed startpos", "passed missing"))
        self.fixture.finalize("debug-perft")
        with self.assertRaisesRegex(checks.CheckError, "passed rows mismatch"):
            ci_gate.run_gate(self.fixture.args())
        path.write_text(original)
        self.fixture.finalize("debug-perft")
        parallel = self.fixture.directory("release-perft") / "parallel-perft.log"
        parallel.write_text(parallel.read_text().replace("test mismatch_is_an_error ... ok", "test renamed ... ok"))
        self.fixture.finalize("release-perft")
        with self.assertRaisesRegex(checks.CheckError, "passed-test names mismatch"):
            ci_gate.run_gate(self.fixture.args())

    def test_zero_python_tests_is_red(self):
        directory = self.fixture.directory("quality")
        (directory / "python-tests.log").write_text("Ran 0 tests in 0.00s\n\nOK\n")
        self.fixture.finalize("quality")
        with self.assertRaisesRegex(checks.CheckError, "Python test count 0"):
            ci_gate.run_gate(self.fixture.args())

    def test_required_exit_and_report_are_red(self):
        directory = self.fixture.directory("quality")
        (directory / "fmt.exit").unlink()
        self.fixture.finalize("quality")
        with self.assertRaisesRegex(checks.CheckError, "required exit files missing"):
            ci_gate.run_gate(self.fixture.args())
        (directory / "fmt.exit").write_text("0\n")
        (directory / "validation-workspace.json").unlink()
        self.fixture.finalize("quality")
        with self.assertRaisesRegex(checks.CheckError, "required validation reports missing"):
            ci_gate.run_gate(self.fixture.args())

    def test_before_after_hash_mismatch_is_red(self):
        (self.fixture.directory("release-validation") / "engine-after.sha256").write_text("0" * 64 + "  engine\n")
        self.fixture.finalize("release-validation")
        with self.assertRaisesRegex(checks.CheckError, "engine: before/after/producer hash mismatch"):
            ci_gate.run_gate(self.fixture.args())

    def test_extra_artifact_file_is_red(self):
        (self.fixture.directory("quality") / "unexpected").write_text("unexpected")
        with self.assertRaises(checks.CheckError):
            ci_gate.run_gate(self.fixture.args())

    def test_metadata_identity_mismatch_is_red(self):
        path = self.fixture.directory("quality") / "metadata.json"
        metadata = json.loads(path.read_text())
        metadata["head_sha"] = "f" * 40
        path.write_text(json.dumps(metadata))
        with self.assertRaises(checks.CheckError):
            ci_gate.run_gate(self.fixture.args())


if __name__ == "__main__":
    unittest.main()

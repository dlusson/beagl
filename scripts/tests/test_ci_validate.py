import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
sys.path.insert(0, str(Path(__file__).resolve().parent))

import ci_checks as checks
import ci_fixtures
import ci_validate as validate

SHA = "0123456789abcdef0123456789abcdef01234567"
RUN_ID = 123
ATTEMPT = 2


def perft_log(depth):
    counts, total = checks.PERFT_CASES[depth]
    lines = ["running 1 test"]
    for name, count in zip(checks.CASE_NAMES, counts, strict=True):
        lines.extend((f"running {name} depth {depth} (expected {count})", f"passed {name} depth {depth}: {count} nodes"))
    lines.extend((
        f"test {checks.PERFT_NAMES[depth]} ... ok",
        "",
        f"test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 4 filtered out; finished in {depth}.25s",
    ))
    return "\n".join(lines) + "\n"


def parallel_perft_log():
    lines = ["running 19 tests"]
    lines.extend(f"test {name} ... ok" for name in sorted(checks.PARALLEL_PERFT_TESTS))
    lines.extend(("", "test result: ok. 19 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.25s"))
    return "\n".join(lines) + "\n"


def compliance_log(script=False, steps=40):
    lines = [f"Passed Step {index}: synthetic check" for index in range(1, steps + 1)]
    lines.append("Engine passed all compliance checks.")
    if script:
        lines.extend(("compliance assertions: rc=0 passed=40 failed=0 success_marker=1", "compliance gate PASS: 40/40 checks for /tmp/engine"))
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
Doc-tests bench
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
Doc-tests engine
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
"""


def write_smoke(root):
    suite = ci_fixtures.SMOKE_SUITE
    results = ci_fixtures.smoke_results()
    full_solves = sum(results.values())
    buckets = ci_fixtures.smoke_buckets(results)
    smoke = {
        "engine_name": "Beagl",
        "git_sha": SHA[:7],
        "timestamp_utc": "2026-01-01T00:00:00Z",
        "suite": "smoke_100",
        "budget": {"type": "nodes", "value": 25000},
        "summary": {
            "total_puzzles": 100,
            "first_move_acc": 0.75,
            "full_solve_acc": full_solves / 100,
            "move_acc": 0.8,
            "avg_nps": 1000,
            "total_wall_ms": 1,
        },
        **buckets,
        "errors": {},
        "puzzle_results": results,
    }
    json_path = root / "smoke.json"
    json_path.write_text(json.dumps(smoke))
    report = root / "report.md"
    report.write_text(f"Git SHA: `{SHA[:7]}`\n")
    return json_path, report, suite, smoke


class SemanticTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory(prefix="beagl-ci-validate-test-")
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)

    def write(self, name, text):
        path = self.root / name
        path.write_text(text)
        return path

    def test_perft_all_depths_and_failures(self):
        for depth in (4, 5, 6):
            with self.subTest(depth=depth):
                path = self.write(f"d{depth}.log", perft_log(depth))
                self.assertEqual(checks.validate_perft(path, depth)["total"], checks.PERFT_CASES[depth][1])
                bad = self.write(f"d{depth}-bad.log", perft_log(depth).replace("passed startpos", "passed missing"))
                with self.assertRaises(checks.CheckError):
                    checks.validate_perft(bad, depth)
        duplicate = self.write("duplicate.log", perft_log(4) + perft_log(4))
        with self.assertRaises(checks.CheckError):
            checks.validate_perft(duplicate, 4)
        parallel = self.write("parallel.log", parallel_perft_log())
        self.assertEqual(checks.validate_parallel_perft(parallel)["count"], 19)
        with self.assertRaises(checks.CheckError):
            checks.validate_parallel_perft(self.write("parallel-duplicate.log", parallel_perft_log() + parallel_perft_log()))
        missing_name = parallel_perft_log().replace("test mismatch_is_an_error ... ok\n", "")
        with self.assertRaisesRegex(checks.CheckError, "passed-test names mismatch"):
            checks.validate_parallel_perft(self.write("parallel-missing.log", missing_name))

    def test_original_test_list(self):
        text = "".join(f"{name}: test\n" for name in sorted(checks.ORIGINAL_PERFT_TESTS)) + "5 tests, 0 benchmarks\n"
        path = self.write("tests.txt", text)
        self.assertEqual(checks.validate_test_list(path)["count"], 5)
        with self.assertRaises(checks.CheckError):
            checks.validate_test_list(self.write("tests-bad.txt", text.replace("standard_positions_depth_4", "renamed")))
        parallel_text = "".join(f"{name}: test\n" for name in sorted(checks.PARALLEL_PERFT_TESTS)) + "19 tests, 0 benchmarks\n"
        parallel = self.write("parallel-tests.txt", parallel_text)
        self.assertEqual(checks.validate_parallel_test_list(parallel)["count"], 19)
        with self.assertRaises(checks.CheckError):
            checks.validate_parallel_test_list(self.write("parallel-tests-bad.txt", parallel_text.replace("mismatch_is_an_error", "renamed")))

    def test_workspace_happy_and_failure_paths(self):
        path = self.write("workspace.log", workspace_log())
        details = checks.validate_workspace(path)
        self.assertEqual(details["engine_unit_tests"], 139)
        self.assertEqual(details["parallel_perft_tests"], 19)
        with self.assertRaises(checks.CheckError):
            checks.validate_workspace(self.write("workspace-missing.log", workspace_log().replace("test random_oracle_games ... ok\n", "")))
        with self.assertRaises(checks.CheckError):
            checks.validate_workspace(self.write("workspace-failed.log", workspace_log() + "test result: FAILED. 1 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.0s\n"))
        with self.assertRaisesRegex(checks.CheckError, "passed-test names mismatch"):
            checks.validate_workspace(self.write("workspace-parallel-missing-name.log", workspace_log().replace("test mismatch_is_an_error ... ok\n", "")))
        text = workspace_log()
        start = text.index("Running tests/perft_parallel.rs")
        end = text.index("Running tests/shakmaty_fuzz.rs")
        with self.assertRaises(checks.CheckError):
            checks.validate_workspace(self.write("workspace-parallel-missing-section.log", text[:start] + text[end:]))

    def test_compliance_and_bench(self):
        raw = self.write("raw.log", compliance_log())
        script = self.write("script.log", compliance_log(script=True))
        self.assertEqual(checks.validate_compliance(raw, "raw")["passed"], 40)
        self.assertEqual(checks.validate_compliance(script, "script")["failed"], 0)
        with self.assertRaises(checks.CheckError):
            checks.validate_compliance(self.write("short.log", compliance_log(steps=39)), "raw")
        with self.assertRaises(checks.CheckError):
            checks.validate_compliance(self.write("failed.log", compliance_log() + "Failed Step 4: bad\n"), "raw")
        bench = self.write("bench.txt", "332502 nodes 12345 nps\n")
        self.assertEqual(checks.validate_bench(bench)["nodes"], 332502)
        for name, text in (("nodes", "332501 nodes 1 nps\n"), ("nps", "332502 nodes 0 nps\n"), ("multiple", "332502 nodes 1 nps\n332502 nodes 2 nps\n")):
            with self.subTest(name=name), self.assertRaises(checks.CheckError):
                checks.validate_bench(self.write(f"bench-{name}.txt", text))

    def test_smoke_and_fastchess_identity(self):
        json_path, report, suite, smoke = write_smoke(self.root)
        result = checks.validate_smoke(json_path, report, suite, SHA)
        self.assertEqual(result["puzzle_count"], 100)
        smoke["errors"] = {"ID-000": "bad"}
        json_path.write_text(json.dumps(smoke))
        with self.assertRaises(checks.CheckError):
            checks.validate_smoke(json_path, report, suite, SHA)
        smoke["errors"] = {}
        puzzle_id = next(iter(smoke["puzzle_results"]))
        original = smoke["puzzle_results"][puzzle_id]
        original_first_move = smoke["summary"]["first_move_acc"]
        smoke["puzzle_results"][puzzle_id] = not original
        smoke["summary"]["full_solve_acc"] = sum(smoke["puzzle_results"].values()) / 100
        smoke.update(ci_fixtures.smoke_buckets(smoke["puzzle_results"]))
        json_path.write_text(json.dumps(smoke))
        with self.assertRaisesRegex(checks.CheckError, "outcome hash mismatch"):
            checks.validate_smoke(json_path, report, suite, SHA)
        smoke["puzzle_results"][puzzle_id] = original
        smoke["summary"]["full_solve_acc"] = sum(smoke["puzzle_results"].values()) / 100
        smoke.update(ci_fixtures.smoke_buckets(smoke["puzzle_results"]))
        smoke["puzzle_results"][puzzle_id] = {"full_solve": original}
        json_path.write_text(json.dumps(smoke))
        with self.assertRaisesRegex(checks.CheckError, "must all be Boolean"):
            checks.validate_smoke(json_path, report, suite, SHA)
        smoke["puzzle_results"][puzzle_id] = original
        smoke["summary"]["full_solve_acc"] = 0.0
        json_path.write_text(json.dumps(smoke))
        with self.assertRaisesRegex(checks.CheckError, "full-solve accuracy differs"):
            checks.validate_smoke(json_path, report, suite, SHA)
        smoke["summary"]["full_solve_acc"] = sum(smoke["puzzle_results"].values()) / 100
        smoke["summary"]["first_move_acc"] = 0.0
        json_path.write_text(json.dumps(smoke))
        with self.assertRaisesRegex(checks.CheckError, "first-move accuracy"):
            checks.validate_smoke(json_path, report, suite, SHA)
        smoke["summary"]["first_move_acc"] = original_first_move
        smoke["by_theme"] = {"not-in-suite": {"solved": 0, "total": 0}}
        json_path.write_text(json.dumps(smoke))
        with self.assertRaisesRegex(checks.CheckError, "by_theme buckets differ"):
            checks.validate_smoke(json_path, report, suite, SHA)
        version = self.write("version.txt", checks.FASTCHESS_VERSION + "\n")
        binary = self.write("binary.sha", checks.FASTCHESS_BINARY_SHA256 + "  fastchess\n")
        archive = self.write("archive.sha", checks.FASTCHESS_ARCHIVE_SHA256 + "  fastchess.tar\n")
        self.assertEqual(checks.validate_fastchess(version, binary, archive)["binary_sha256"], checks.FASTCHESS_BINARY_SHA256)
        with self.assertRaises(checks.CheckError):
            checks.validate_fastchess(version, binary, self.write("archive-bad.sha", "0" * 64 + "\n"))


class ArtifactTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory(prefix="beagl-ci-artifact-test-")
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)

    def test_manifest_roundtrip_and_tampering(self):
        directory = self.root / "artifact"
        directory.mkdir()
        (directory / "a.txt").write_text("alpha")
        (directory / "b.bin").write_bytes(b"beta")
        output = directory / "artifact-manifest.json"
        report = validate.build_manifest(directory, "quality", SHA, RUN_ID, ATTEMPT, output)
        validate.write_json(output, report)
        (directory / "manifest.exit").write_text("0\n")
        self.assertEqual(validate.validate_manifest(directory, "quality", SHA, RUN_ID, ATTEMPT)["job"], "quality")
        (directory / "a.txt").write_text("tampered")
        with self.assertRaises(checks.CheckError):
            validate.validate_manifest(directory, "quality", SHA, RUN_ID, ATTEMPT)

    def test_manifest_rejects_extra_files_and_symlinks(self):
        directory = self.root / "artifact"
        directory.mkdir()
        (directory / "a").write_text("a")
        output = directory / "artifact-manifest.json"
        validate.write_json(output, validate.build_manifest(directory, "quality", SHA, RUN_ID, ATTEMPT, output))
        (directory / "manifest.exit").write_text("0\n")
        (directory / "extra").write_text("extra")
        with self.assertRaises(checks.CheckError):
            validate.validate_manifest(directory, "quality", SHA, RUN_ID, ATTEMPT)
        (directory / "extra").unlink()
        (directory / "link").symlink_to(directory / "a")
        with self.assertRaises(checks.CheckError):
            validate.regular_files(directory)

    def test_sha256sums_and_cargo_executable_cli(self):
        directory = self.root / "binaries"
        directory.mkdir()
        engine = directory / "engine"
        engine.write_bytes(b"engine")
        harness = directory / "perft-test"
        harness.write_bytes(b"harness")
        manifest = directory / "SHA256SUMS"
        manifest.write_text(f"{hashlib.sha256(engine.read_bytes()).hexdigest()}  engine\n{hashlib.sha256(harness.read_bytes()).hexdigest()}  perft-test\n")
        self.assertEqual(set(validate.verify_sha256sums(directory, manifest)), {"engine", "perft-test"})
        engine.write_bytes(b"tampered")
        with self.assertRaises(checks.CheckError):
            validate.verify_sha256sums(directory, manifest)
        engine.write_bytes(b"engine")
        records = self.root / "cargo.jsonl"
        records.write_text(json.dumps({"reason": "compiler-artifact", "target": {"name": "perft"}, "executable": str(harness)}) + "\n")
        output = self.root / "executable.json"
        command = [sys.executable, str(Path(validate.__file__)), "cargo-executable", "--input", str(records), "--target", "perft", "--output", str(output)]
        result = subprocess.run(command, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=False)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(output.read_text())["details"]["executable"], str(harness))
        records.write_text(records.read_text() + json.dumps({"reason": "compiler-artifact", "target": {"name": "perft"}, "executable": str(engine)}) + "\n")
        result = subprocess.run(command, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=False)
        self.assertEqual(result.returncode, 1)
        self.assertEqual(json.loads(output.read_text())["status"], "fail")


if __name__ == "__main__":
    unittest.main()

#!/usr/bin/env python3
"""Always-run independent gate for downloaded Beagl CI producer artifacts."""

from __future__ import annotations

import argparse
import json
from pathlib import Path
import re
import sys

from ci_checks import (
    CheckError,
    validate_bench,
    validate_compliance,
    validate_fastchess,
    validate_parallel_perft,
    validate_parallel_test_list,
    validate_perft,
    validate_python_tests,
    validate_smoke,
    validate_test_list,
    validate_workspace,
)
from ci_validate import (
    expected_sha,
    read_sha256sums,
    regular_files,
    validate_manifest,
    validate_metadata,
    verify_sha256sums,
    write_json,
)

PRODUCER_JOBS = ("quality", "debug-perft", "release-build", "release-perft", "release-validation")
REQUIRED_EXITS = {
    "quality": {
        "metadata.exit", "cache-identity.exit", "cache-state.exit", "fmt.exit", "clippy.exit",
        "workspace.exit", "python-tests.exit", "perft-test-list.exit", "parallel-perft-test-list.exit",
        "validation-workspace.exit", "validation-test-list.exit", "validation-parallel-test-list.exit",
        "validation-python-tests.exit", "manifest.exit",
    },
    "debug-perft": {
        "metadata.exit", "cache-identity.exit", "cache-state.exit", "build.exit", "perft-d4.exit",
        "perft-d5.exit", "validation-d4.exit", "validation-d5.exit", "manifest.exit",
    },
    "release-build": {
        "metadata.exit", "cache-identity.exit", "cache-state.exit", "build.exit", "perft-build.exit",
        "validation-cargo-executable.exit", "validation-parallel-cargo-executable.exit",
        "prepare-binaries.exit", "validation-binaries.exit", "manifest.exit",
    },
    "release-perft": {
        "metadata.exit", "validation-producer.exit", "prepare.exit", "perft-d6.exit", "parallel-perft.exit", "after.exit",
        "validation-d6.exit", "validation-parallel.exit", "manifest.exit",
    },
    "release-validation": {
        "metadata.exit", "validation-producer.exit", "prepare.exit", "fastchess-install.exit",
        "fastchess-compliance.exit", "script-compliance.exit", "bench.exit", "bench-second.exit",
        "smoke.exit", "after.exit", "validation-fastchess.exit", "validation-compliance-raw.exit",
        "validation-compliance-script.exit", "validation-bench.exit", "validation-bench-second.exit",
        "validation-smoke.exit", "manifest.exit",
    },
}
REQUIRED_REPORTS = {
    "quality": {"validation-workspace.json", "validation-test-list.json", "validation-parallel-test-list.json", "validation-python-tests.json"},
    "debug-perft": {"validation-d4.json", "validation-d5.json"},
    "release-build": {"validation-cargo-executable.json", "validation-parallel-cargo-executable.json", "validation-binaries.json"},
    "release-perft": {"validation-producer.json", "validation-d6.json", "validation-parallel.json"},
    "release-validation": {
        "validation-producer.json", "validation-fastchess.json", "validation-compliance-raw.json",
        "validation-compliance-script.json", "validation-bench.json", "validation-bench-second.json",
        "validation-smoke.json",
    },
}


def require(condition: bool, message: str) -> None:
    if not condition:
        raise CheckError(message)


def validate_exit_files(directory: Path) -> dict:
    files = regular_files(directory)
    exits = {name: path for name, path in files.items() if name.endswith(".exit")}
    require(exits, f"{directory}: no exit-code files")
    result = {}
    for name, path in sorted(exits.items()):
        value = path.read_text().strip()
        require(value == "0", f"{directory}: {name} contains {value!r}")
        result[name] = 0
    return result


def validate_check_reports(directory: Path) -> dict:
    files = regular_files(directory)
    reports = {name: path for name, path in files.items() if name.startswith("validation") and name.endswith(".json")}
    require(reports, f"{directory}: no validation reports")
    result = {}
    for name, path in sorted(reports.items()):
        report = json.loads(path.read_text())
        require(report.get("schema") == "beagl-ci-check-v1", f"{directory}: bad report schema in {name}")
        require(report.get("status") == "pass", f"{directory}: report {name} is not passing")
        result[name] = report.get("details")
    return result


def hash_file_value(path: Path) -> str:
    value = path.read_text().split()[0]
    require(re.fullmatch(r"[0-9a-f]{64}", value) is not None, f"invalid hash file: {path}")
    return value


def validate_before_after(directory: Path, producer_hashes: dict, binary: str) -> None:
    before = hash_file_value(directory / f"{binary}-before.sha256")
    after = hash_file_value(directory / f"{binary}-after.sha256")
    require(binary in producer_hashes, f"producer hash missing for {binary}")
    require(before == after == producer_hashes[binary], f"{binary}: before/after/producer hash mismatch")


def validate_job(root: Path, job: str, sha: str, run_id: int, run_attempt: int, suite: Path, release_hashes: dict | None) -> dict:
    directory = root / f"ci-{job}-{sha}-{run_id}-{run_attempt}"
    validate_metadata(directory, job, sha, run_id, run_attempt)
    validate_manifest(directory, job, sha, run_id, run_attempt)
    exits = validate_exit_files(directory)
    reports = validate_check_reports(directory)
    missing_exits = REQUIRED_EXITS[job] - set(exits)
    missing_reports = REQUIRED_REPORTS[job] - set(reports)
    require(not missing_exits, f"{job}: required exit files missing: {sorted(missing_exits)}")
    require(not missing_reports, f"{job}: required validation reports missing: {sorted(missing_reports)}")
    details: dict = {"exit_files": sorted(exits), "reports": sorted(reports)}

    if job == "quality":
        details["workspace"] = validate_workspace(directory / "workspace.log")
        details["test_list"] = validate_test_list(directory / "perft-test-list.txt")
        details["parallel_test_list"] = validate_parallel_test_list(directory / "parallel-perft-test-list.txt")
        details["python_tests"] = validate_python_tests(directory / "python-tests.log")
    elif job == "debug-perft":
        details["depth_4"] = validate_perft(directory / "perft-d4.log", 4)
        details["depth_5"] = validate_perft(directory / "perft-d5.log", 5)
    elif job == "release-build":
        release_hashes = verify_sha256sums(directory, directory / "SHA256SUMS")
        details["binaries"] = release_hashes
        cargo_report = reports.get("validation-cargo-executable.json")
        require(isinstance(cargo_report, dict), "release-build: Cargo executable report missing")
        require(cargo_report.get("sha256") == release_hashes.get("perft-test"), "release-build: harness hash/report mismatch")
        parallel_cargo_report = reports.get("validation-parallel-cargo-executable.json")
        require(isinstance(parallel_cargo_report, dict), "release-build: parallel Cargo executable report missing")
        require(parallel_cargo_report.get("sha256") == release_hashes.get("perft-parallel-test"), "release-build: parallel harness hash/report mismatch")
    elif job == "release-perft":
        require(release_hashes is not None, "release-perft: release hashes unavailable")
        require(read_sha256sums(directory / "producer-SHA256SUMS") == release_hashes, "release-perft: producer manifest mismatch")
        validate_before_after(directory, release_hashes, "perft-test")
        validate_before_after(directory, release_hashes, "perft-parallel-test")
        details["depth_6"] = validate_perft(directory / "perft-d6.log", 6)
        details["parallel_perft"] = validate_parallel_perft(directory / "parallel-perft.log")
    elif job == "release-validation":
        require(release_hashes is not None, "release-validation: release hashes unavailable")
        require(read_sha256sums(directory / "producer-SHA256SUMS") == release_hashes, "release-validation: producer manifest mismatch")
        validate_before_after(directory, release_hashes, "engine")
        validate_before_after(directory, release_hashes, "bench")
        details["compliance_raw"] = validate_compliance(directory / "fastchess-compliance.log", "raw")
        details["compliance_script"] = validate_compliance(directory / "script-compliance.log", "script")
        details["bench"] = validate_bench(directory / "bench_output.txt")
        details["bench_second"] = validate_bench(directory / "bench_output_second.txt")
        details["smoke"] = validate_smoke(directory / "smoke_results.json", directory / "smoke_report.md", suite, sha)
        details["fastchess"] = validate_fastchess(directory / "fastchess-version.log", directory / "fastchess-binary-sha256.txt", directory / "fastchess-archive-sha256.txt")
    else:
        raise CheckError(f"unknown producer job {job}")
    return {"directory": directory.name, "details": details, "release_hashes": release_hashes}


def run_gate(args: argparse.Namespace) -> dict:
    sha = expected_sha(args.expected_sha)
    require(args.run_id > 0 and args.run_attempt > 0, "run ID and attempt must be positive")
    needs = json.loads(args.needs_json)
    require(isinstance(needs, dict) and set(needs) == set(PRODUCER_JOBS), f"needs job set mismatch: {sorted(needs)}")
    for job in PRODUCER_JOBS:
        require(needs[job].get("result") == "success", f"needs {job} result is {needs[job].get('result')}")
    expected_directories = {f"ci-{job}-{sha}-{args.run_id}-{args.run_attempt}" for job in PRODUCER_JOBS}
    require(args.producers.is_dir() and not args.producers.is_symlink(), "producer download root is invalid")
    entries = list(args.producers.iterdir())
    require(all(path.is_dir() and not path.is_symlink() for path in entries), "producer root contains non-directory/symlink entry")
    require({path.name for path in entries} == expected_directories, "producer artifact directory set mismatch")

    jobs = {}
    release_hashes = None
    for job in PRODUCER_JOBS:
        result = validate_job(args.producers, job, sha, args.run_id, args.run_attempt, args.suite, release_hashes)
        if job == "release-build":
            release_hashes = result["release_hashes"]
        result.pop("release_hashes", None)
        jobs[job] = result
    return {
        "schema": "beagl-ci-gate-v1",
        "status": "pass",
        "sha": sha,
        "run_id": args.run_id,
        "run_attempt": args.run_attempt,
        "needs": {job: "success" for job in PRODUCER_JOBS},
        "jobs": jobs,
    }


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--producers", type=Path, required=True)
    parser.add_argument("--expected-sha", required=True)
    parser.add_argument("--run-id", type=int, required=True)
    parser.add_argument("--run-attempt", type=int, required=True)
    parser.add_argument("--needs-json", required=True)
    parser.add_argument("--suite", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    try:
        report = run_gate(args)
        write_json(args.output, report)
        return 0
    except Exception as error:
        try:
            write_json(args.output, {"schema": "beagl-ci-gate-v1", "status": "fail", "error": str(error), "type": type(error).__name__})
        except Exception as write_error:
            print(f"failed to write gate failure: {write_error}", file=sys.stderr)
        print(f"ci-gate: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())

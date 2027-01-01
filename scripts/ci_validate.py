#!/usr/bin/env python3
"""Metadata, artifact and semantic validation commands for Beagl CI."""

from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import re
import subprocess
import sys
import tempfile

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

SHA_RE = re.compile(r"[0-9a-f]{40}")
JOB_RE = re.compile(r"[a-z][a-z0-9-]*")


def require(condition: bool, message: str) -> None:
    if not condition:
        raise CheckError(message)


def expected_sha(value: str) -> str:
    require(SHA_RE.fullmatch(value) is not None, "expected SHA must be exactly 40 lowercase hex characters")
    return value


def sha256_path(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def write_json(path: Path, value: dict) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    temporary = None
    try:
        with tempfile.NamedTemporaryFile("w", dir=path.parent, prefix=path.name + ".", delete=False) as stream:
            temporary = Path(stream.name)
            json.dump(value, stream, indent=2, sort_keys=True)
            stream.write("\n")
            stream.flush()
            os.fsync(stream.fileno())
        os.replace(temporary, path)
    finally:
        if temporary is not None and temporary.exists():
            temporary.unlink()


def regular_files(root: Path) -> dict[str, Path]:
    require(root.is_dir() and not root.is_symlink(), f"not a regular directory: {root}")
    result: dict[str, Path] = {}
    for parent, directories, files in os.walk(root, followlinks=False):
        parent_path = Path(parent)
        for name in directories:
            path = parent_path / name
            require(not path.is_symlink(), f"symlinked directory in artifact: {path}")
        for name in files:
            path = parent_path / name
            require(path.is_file() and not path.is_symlink(), f"nonregular artifact file: {path}")
            relative = path.relative_to(root).as_posix()
            require(relative not in result, f"duplicate artifact path: {relative}")
            result[relative] = path
    return result


def safe_relative(value: str) -> str:
    path = PurePosixPath(value)
    require(bool(value) and not path.is_absolute() and ".." not in path.parts and "\\" not in value, f"unsafe artifact path: {value!r}")
    return path.as_posix()


def metadata(args: argparse.Namespace) -> dict:
    sha = expected_sha(args.expected_sha)
    require(JOB_RE.fullmatch(args.job) is not None, f"invalid job name {args.job!r}")
    require(args.run_id > 0 and args.run_attempt > 0, "run ID and attempt must be positive")
    head = subprocess.run(["git", "rev-parse", "HEAD"], check=True, text=True, stdout=subprocess.PIPE).stdout.strip()
    status = subprocess.run(["git", "status", "--porcelain"], check=True, text=True, stdout=subprocess.PIPE).stdout
    require(head == sha, f"checkout HEAD {head} != expected {sha}")
    require(status == "", f"checkout is not clean: {status}")
    rustc = subprocess.run(["rustc", "--version", "--verbose"], check=True, text=True, stdout=subprocess.PIPE).stdout
    cargo = subprocess.run(["cargo", "--version", "--verbose"], check=True, text=True, stdout=subprocess.PIPE).stdout
    return {
        "schema": "beagl-ci-metadata-v1",
        "job": args.job,
        "sha": sha,
        "head_sha": head,
        "run_id": args.run_id,
        "run_attempt": args.run_attempt,
        "event": args.event,
        "clean": True,
        "runner": {
            "os": os.environ.get("RUNNER_OS"),
            "arch": os.environ.get("RUNNER_ARCH"),
            "name": os.environ.get("RUNNER_NAME"),
            "image_os": os.environ.get("ImageOS"),
            "image_version": os.environ.get("ImageVersion"),
        },
        "toolchain": {"rustc": rustc, "cargo": cargo, "python": sys.version},
    }


def build_manifest(directory: Path, job: str, sha: str, run_id: int, run_attempt: int, output: Path) -> dict:
    sha = expected_sha(sha)
    require(JOB_RE.fullmatch(job) is not None, f"invalid job name {job!r}")
    require(output.name == "artifact-manifest.json", "manifest filename must be artifact-manifest.json")
    files = regular_files(directory)
    excluded = {output.name, "manifest.exit"}
    hashes = {
        relative: sha256_path(path)
        for relative, path in sorted(files.items())
        if relative not in excluded
    }
    return {
        "schema": "beagl-ci-artifact-manifest-v1",
        "job": job,
        "sha": sha,
        "run_id": run_id,
        "run_attempt": run_attempt,
        "files": hashes,
    }


def validate_manifest(directory: Path, job: str, sha: str, run_id: int, run_attempt: int) -> dict:
    manifest_path = directory / "artifact-manifest.json"
    manifest = json.loads(manifest_path.read_text())
    require(manifest.get("schema") == "beagl-ci-artifact-manifest-v1", f"{job}: manifest schema mismatch")
    require(manifest.get("job") == job, f"{job}: manifest job mismatch")
    require(manifest.get("sha") == sha, f"{job}: manifest SHA mismatch")
    require(manifest.get("run_id") == run_id and manifest.get("run_attempt") == run_attempt, f"{job}: manifest run identity mismatch")
    files = manifest.get("files")
    require(isinstance(files, dict) and files, f"{job}: manifest files missing")
    actual = regular_files(directory)
    expected_names = set(files) | {"artifact-manifest.json", "manifest.exit"}
    require(set(actual) == expected_names, f"{job}: artifact file set mismatch: actual={sorted(actual)} expected={sorted(expected_names)}")
    for relative, expected in files.items():
        safe_relative(relative)
        require(isinstance(expected, str) and re.fullmatch(r"[0-9a-f]{64}", expected) is not None, f"{job}: invalid hash for {relative}")
        require(sha256_path(actual[relative]) == expected, f"{job}: hash mismatch for {relative}")
    require((directory / "manifest.exit").read_text().strip() == "0", f"{job}: manifest exit is not zero")
    return manifest


def validate_metadata(directory: Path, job: str, sha: str, run_id: int, run_attempt: int) -> dict:
    metadata = json.loads((directory / "metadata.json").read_text())
    require(metadata.get("schema") == "beagl-ci-metadata-v1", f"{job}: metadata schema mismatch")
    require(metadata.get("job") == job, f"{job}: metadata job mismatch")
    require(metadata.get("sha") == sha and metadata.get("head_sha") == sha, f"{job}: metadata SHA mismatch")
    require(metadata.get("run_id") == run_id and metadata.get("run_attempt") == run_attempt, f"{job}: metadata run mismatch")
    require(metadata.get("clean") is True, f"{job}: metadata clean state is not true")
    return metadata


def read_sha256sums(manifest: Path) -> dict:
    expected: dict[str, str] = {}
    for line in manifest.read_text().splitlines():
        match = re.fullmatch(r"([0-9a-f]{64}) [ *](.+)", line)
        require(match is not None, f"malformed SHA256SUMS line: {line!r}")
        digest, name = match.groups()
        name = safe_relative(name)
        require(name not in expected, f"duplicate SHA256SUMS path: {name}")
        expected[name] = digest
    require(expected, "SHA256SUMS is empty")
    return expected


def verify_sha256sums(directory: Path, manifest: Path) -> dict:
    expected = read_sha256sums(manifest)
    actual = regular_files(directory)
    for name, digest in expected.items():
        require(name in actual, f"missing hashed file: {name}")
        require(sha256_path(actual[name]) == digest, f"SHA256 mismatch: {name}")
    return {name: expected[name] for name in sorted(expected)}


def write_check(path: Path, check: str, status: str, details: dict) -> None:
    write_json(path, {"schema": "beagl-ci-check-v1", "check": check, "status": status, "details": details})


def semantic_command(args: argparse.Namespace, check: str, function) -> int:
    try:
        details = function()
        write_check(args.output, check, "pass", details)
    except Exception as error:
        try:
            write_check(args.output, check, "fail", {"error": str(error), "type": type(error).__name__})
        except Exception as write_error:
            print(f"failed to write failure report: {write_error}", file=sys.stderr)
        print(f"{check}: {error}", file=sys.stderr)
        return 1
    return 0


def add_identity(parser: argparse.ArgumentParser) -> None:
    parser.add_argument("--job", required=True)
    parser.add_argument("--expected-sha", required=True)
    parser.add_argument("--run-id", type=int, required=True)
    parser.add_argument("--run-attempt", type=int, required=True)


def main() -> int:
    parser = argparse.ArgumentParser()
    subparsers = parser.add_subparsers(dest="command", required=True)

    metadata_parser = subparsers.add_parser("metadata")
    add_identity(metadata_parser)
    metadata_parser.add_argument("--event", required=True)
    metadata_parser.add_argument("--output", type=Path, required=True)

    manifest_parser = subparsers.add_parser("manifest")
    add_identity(manifest_parser)
    manifest_parser.add_argument("--directory", type=Path, required=True)
    manifest_parser.add_argument("--output", type=Path, required=True)

    hashes_parser = subparsers.add_parser("verify-hashes")
    hashes_parser.add_argument("--directory", type=Path, required=True)
    hashes_parser.add_argument("--manifest", type=Path, required=True)
    hashes_parser.add_argument("--output", type=Path, required=True)

    executable_parser = subparsers.add_parser("cargo-executable")
    executable_parser.add_argument("--input", type=Path, required=True)
    executable_parser.add_argument("--target", required=True)
    executable_parser.add_argument("--output", type=Path, required=True)

    perft_parser = subparsers.add_parser("perft")
    perft_parser.add_argument("--depth", type=int, required=True)
    perft_parser.add_argument("--log", type=Path, required=True)
    perft_parser.add_argument("--output", type=Path, required=True)

    parallel_perft_parser = subparsers.add_parser("parallel-perft")
    parallel_perft_parser.add_argument("--log", type=Path, required=True)
    parallel_perft_parser.add_argument("--output", type=Path, required=True)

    for name in ("test-list", "parallel-test-list", "workspace", "bench", "python-tests"):
        sub = subparsers.add_parser(name)
        sub.add_argument("--log", type=Path, required=True)
        sub.add_argument("--output", type=Path, required=True)

    compliance_parser = subparsers.add_parser("compliance")
    compliance_parser.add_argument("--kind", choices=("raw", "script"), required=True)
    compliance_parser.add_argument("--log", type=Path, required=True)
    compliance_parser.add_argument("--output", type=Path, required=True)

    smoke_parser = subparsers.add_parser("smoke")
    smoke_parser.add_argument("--json", type=Path, required=True)
    smoke_parser.add_argument("--report", type=Path, required=True)
    smoke_parser.add_argument("--suite", type=Path, required=True)
    smoke_parser.add_argument("--expected-sha", required=True)
    smoke_parser.add_argument("--output", type=Path, required=True)

    fastchess_parser = subparsers.add_parser("fastchess")
    fastchess_parser.add_argument("--version", type=Path, required=True)
    fastchess_parser.add_argument("--binary-hash", type=Path, required=True)
    fastchess_parser.add_argument("--archive-hash", type=Path, required=True)
    fastchess_parser.add_argument("--output", type=Path, required=True)

    args = parser.parse_args()
    try:
        if args.command == "metadata":
            write_json(args.output, metadata(args))
            return 0
        if args.command == "manifest":
            report = build_manifest(args.directory, args.job, args.expected_sha, args.run_id, args.run_attempt, args.output)
            write_json(args.output, report)
            return 0
        if args.command == "verify-hashes":
            return semantic_command(args, "sha256sums", lambda: verify_sha256sums(args.directory, args.manifest))
        if args.command == "cargo-executable":
            def executable() -> dict:
                matches = set()
                for line in args.input.read_text().splitlines():
                    record = json.loads(line)
                    if record.get("reason") == "compiler-artifact" and record.get("target", {}).get("name") == args.target and record.get("executable"):
                        matches.add(record["executable"])
                require(len(matches) == 1, f"expected one {args.target} executable, got {sorted(matches)}")
                path = Path(matches.pop())
                require(path.is_file() and not path.is_symlink(), f"executable is not a regular file: {path}")
                return {"executable": str(path), "sha256": sha256_path(path)}
            return semantic_command(args, "cargo-executable", executable)
        if args.command == "perft":
            return semantic_command(args, "perft", lambda: validate_perft(args.log, args.depth))
        if args.command == "parallel-perft":
            return semantic_command(args, "parallel-perft", lambda: validate_parallel_perft(args.log))
        if args.command == "test-list":
            return semantic_command(args, "test-list", lambda: validate_test_list(args.log))
        if args.command == "parallel-test-list":
            return semantic_command(args, "parallel-test-list", lambda: validate_parallel_test_list(args.log))
        if args.command == "workspace":
            return semantic_command(args, "workspace", lambda: validate_workspace(args.log))
        if args.command == "python-tests":
            return semantic_command(args, "python-tests", lambda: validate_python_tests(args.log))
        if args.command == "bench":
            return semantic_command(args, "bench", lambda: validate_bench(args.log))
        if args.command == "compliance":
            return semantic_command(args, "compliance", lambda: validate_compliance(args.log, args.kind))
        if args.command == "smoke":
            return semantic_command(args, "smoke", lambda: validate_smoke(args.json, args.report, args.suite, expected_sha(args.expected_sha)))
        if args.command == "fastchess":
            return semantic_command(args, "fastchess", lambda: validate_fastchess(args.version, args.binary_hash, args.archive_hash))
    except Exception as error:
        print(f"{args.command}: {error}", file=sys.stderr)
        return 1
    parser.error("unhandled command")
    return 2


if __name__ == "__main__":
    raise SystemExit(main())

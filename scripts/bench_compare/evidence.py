"""Machine-quiet, harness-identity, and artifact evidence."""

from __future__ import annotations

from dataclasses import dataclass
import hashlib
import os
from pathlib import Path
import platform
import re
import resource
import shutil
import stat
import sys
import time
from typing import Any

from .core import (
    BenchError,
    InconclusiveMeasurement,
    open_directory_nofollow,
    sha256_file,
    write_json,
    write_json_nofollow,
)
from .process import run_bounded


_BUSY_NAMES = {
    "cargo",
    "rustc",
    "cargo-clippy",
    "clippy-driver",
    "fastchess",
    "stockfish",
    "engine",
    "make",
    "cmake",
    "ninja",
    "go",
    "pytest",
    "java",
}
_BUSY_ARGS = re.compile(
    r"(?:^|/)(?:cargo|rustc|fastchess|stockfish)(?:\s|$)|"
    r"\b(?:sprt|opensearch|elasticsearch)\b",
    re.IGNORECASE,
)


def _read_optional(path: Path) -> str:
    try:
        return path.read_text()
    except OSError:
        return "unavailable\n"


def machine_evidence(
    output: Path,
    require_quiet: bool,
    filename: str = "machine-before.txt",
    enforce_load: bool = True,
    inconclusive: bool = False,
) -> None:
    load = os.getloadavg()
    completed = run_bounded(["ps", "-eo", "pid,ppid,pgid,comm,args"], 10)
    if completed.returncode != 0 or completed.stderr:
        raise BenchError(
            f"could not observe processes for quiet gate: rc={completed.returncode}, "
            f"stderr={completed.stderr.strip()!r}"
        )
    own_pgid = os.getpgrp()
    busy: list[str] = []
    for line in completed.stdout.splitlines()[1:]:
        fields = line.strip().split(None, 4)
        if len(fields) < 4:
            continue
        try:
            pgid = int(fields[2])
        except ValueError:
            raise BenchError(f"malformed ps output line: {line!r}")
        if pgid == own_pgid:
            continue
        command = fields[3]
        arguments = fields[4] if len(fields) > 4 else ""
        if command in _BUSY_NAMES or _BUSY_ARGS.search(arguments):
            busy.append(line)
    affinity = sorted(os.sched_getaffinity(0)) if hasattr(os, "sched_getaffinity") else []
    text = (
        f"loadavg={load}\naffinity={affinity}\nown_pgid={own_pgid}\n"
        f"cpu_max={_read_optional(Path('/sys/fs/cgroup/cpu.max'))}"
        f"cpuset={_read_optional(Path('/sys/fs/cgroup/cpuset.cpus.effective'))}"
        f"enforce_load={enforce_load}\n"
        f"--- relevant external build/match processes ---\n" + "\n".join(busy) + "\n"
    )
    (output / filename).write_text(text)
    error_type = InconclusiveMeasurement if inconclusive else BenchError
    if require_quiet and busy:
        raise error_type("quiet-machine gate found external build/match processes:\n" + "\n".join(busy))
    if require_quiet and enforce_load and load[0] >= 2.0:
        raise error_type(f"quiet-machine gate requires one-minute loadavg < 2.0, got {load[0]}")


def _parse_proc_stat(line: str, hz: int) -> tuple[float, float]:
    fields = line.split()
    if fields[0] != "cpu" or len(fields) < 9:
        raise ValueError("short /proc/stat cpu line")
    values = [int(value) for value in fields[1:9]]
    # user/nice/system/irq/softirq/steal are active CPU; exclude idle and iowait.
    active = (sum(values[:3]) + sum(values[5:8])) / hz
    return active, values[7] / hz


@dataclass(frozen=True)
class CpuSnapshot:
    wall_ns: int
    system_cpu_seconds: float
    steal_seconds: float
    own_self_seconds: float
    own_children_seconds: float


def cpu_snapshot() -> CpuSnapshot:
    try:
        first = Path("/proc/stat").read_text().splitlines()[0]
        system, steal = _parse_proc_stat(first, os.sysconf("SC_CLK_TCK"))
    except (OSError, ValueError) as error:
        raise BenchError(f"could not read /proc/stat CPU accounting: {error}") from error
    own = resource.getrusage(resource.RUSAGE_SELF)
    children = resource.getrusage(resource.RUSAGE_CHILDREN)
    return CpuSnapshot(
        wall_ns=time.perf_counter_ns(),
        system_cpu_seconds=system,
        steal_seconds=steal,
        own_self_seconds=own.ru_utime + own.ru_stime,
        own_children_seconds=children.ru_utime + children.ru_stime,
    )


def cpu_accounting(before: CpuSnapshot, after: CpuSnapshot) -> dict[str, Any]:
    elapsed = (after.wall_ns - before.wall_ns) / 1_000_000_000
    if elapsed <= 0:
        raise BenchError("nonpositive CPU-accounting interval")
    system_delta = after.system_cpu_seconds - before.system_cpu_seconds
    own_delta = (
        after.own_self_seconds
        - before.own_self_seconds
        + after.own_children_seconds
        - before.own_children_seconds
    )
    raw_external = system_delta - own_delta
    steal_delta = max(0.0, after.steal_seconds - before.steal_seconds)
    external = max(0.0, raw_external)
    allowed_external = max(0.02, 0.01 * elapsed)
    allowed_steal = 0.01
    status = (
        "OK"
        if external <= allowed_external and steal_delta <= allowed_steal
        else "INCONCLUSIVE_EXTERNAL_CPU"
    )
    return {
        "status": status,
        "elapsed_seconds": elapsed,
        "system_cpu_delta_seconds": system_delta,
        "own_self_plus_children_cpu_delta_seconds": own_delta,
        "raw_external_cpu_delta_seconds": raw_external,
        "external_cpu_delta_seconds": external,
        "allowed_external_cpu_delta_seconds": allowed_external,
        "steal_delta_seconds": steal_delta,
        "allowed_steal_delta_seconds": allowed_steal,
        "rule": "external <= max(0.02s, 1% of elapsed wall) and steal <= 0.01s",
    }


def require_valid_cpu(accounting: dict[str, Any], require_quiet: bool, label: str) -> None:
    if require_quiet and accounting["status"] != "OK":
        raise InconclusiveMeasurement(f"external CPU accounting invalidated {label}: {accounting}")


def tool_versions(output: Path) -> None:
    fastchess = shutil.which("fastchess") or "/home/dev/.local/bin/fastchess"
    commands = [
        ("rustc", ["rustc", "-vV"]),
        ("cargo", ["cargo", "-vV"]),
        ("fastchess", [fastchess, "--version"]),
        ("python", [sys.executable, "--version"]),
    ]
    lines: list[str] = []
    errors: list[Exception] = []
    for name, command in commands:
        try:
            completed = run_bounded(command, 30)
            lines.append(
                f"=== {name}: rc={completed.returncode} ===\n"
                f"{completed.stdout}{completed.stderr}"
            )
            if completed.returncode != 0:
                errors.append(BenchError(f"{name} version command exited {completed.returncode}"))
        except Exception as error:
            # Decoding and other raw exceptions are observations too; do not
            # abort the remaining commands or lose the accumulated log.
            lines.append(f"=== {name}: observation error ===\n{error}")
            errors.append(error)
    # Preserve every observation, including later commands, before failing the
    # workflow. Guard the log write so it cannot mask command/cleanup errors.
    try:
        (output / "tool-versions.txt").write_text("\n".join(lines))
    except Exception as error:
        errors.append(error)
    if errors:
        detail = [f"{type(error).__name__}: {error}" for error in errors]
        raise BenchError(f"tool version observation/cleanup failures: {detail}")


_HARNESS_MODULES = (
    "scripts/bench_compare/__init__.py",
    "scripts/bench_compare/acceptance-v1.json",
    "scripts/bench_compare/acceptance.py",
    "scripts/bench_compare/acceptance_manifest.py",
    "scripts/bench_compare/config.py",
    "scripts/bench_compare/core.py",
    "scripts/bench_compare/evidence.py",
    "scripts/bench_compare/identity.py",
    "scripts/bench_compare/official.py",
    "scripts/bench_compare/phases.py",
    "scripts/bench_compare/process.py",
    "scripts/bench_compare/provenance.py",
    "scripts/bench_compare/report.py",
    "scripts/bench_compare/rootdraw.py",
    "scripts/bench_compare/runner.py",
    "scripts/bench_compare/source.py",
    "scripts/bench_compare/stats.py",
    "scripts/bench_compare/workflow.py",
)
_HARNESS_TESTS = (
    "scripts/tests/test_acceptance.py",
    "scripts/tests/test_acceptance_early.py",
    "scripts/tests/test_acceptance_provenance.py",
    "scripts/tests/test_bench_compare.py",
    "scripts/tests/test_cli.py",
    "scripts/tests/test_finalization.py",
    "scripts/tests/test_review7_regressions.py",
    "scripts/tests/test_review8_regressions.py",
    "scripts/tests/test_review9_regressions.py",
    "scripts/tests/test_review10_regressions.py",
    "scripts/tests/test_review11_regressions.py",
    "scripts/tests/test_review13_regressions.py",
    "scripts/tests/test_review16_regressions.py",
    "scripts/tests/test_review17_regressions.py",
    "scripts/tests/test_review18_regressions.py",
    "scripts/tests/test_review20_regressions.py",
    "scripts/tests/test_review21_regressions.py",
    "scripts/tests/test_workflow.py",
)
_HARNESS_EXPLICIT = (
    "scripts/compare_bench.py",
    "scripts/compare_bench.sh",
    "results/platform-first/01-bench-tools/predeclared.md",
)


def _new_inventory_observation() -> dict[str, Any]:
    return {
        "expected_readable": set(),
        "actual_modules": set(),
        "actual_tests": set(),
        "errors": [],
        "symlinks": {},
    }


def _record_symlink(root: Path, path: Path, observation: dict[str, Any]) -> None:
    try:
        relative = path.relative_to(root).as_posix()
    except ValueError:
        relative = str(path)
    try:
        target = os.readlink(path)
    except Exception as error:
        target = f"<unreadable: {error}>"
    if relative not in observation["symlinks"]:
        observation["symlinks"][relative] = target
        observation["errors"].append(f"symlink={relative} -> {target}")


def _check_path_links(root: Path, path: Path, observation: dict[str, Any]) -> bool:
    """Check root and every relative parent/final component without following links."""
    try:
        relative = path.relative_to(root)
        current = root
        if current.is_symlink():
            _record_symlink(root, current, observation)
            return False
        for part in relative.parts:
            current = current / part
            if current.is_symlink():
                _record_symlink(root, current, observation)
                return False
    except Exception as error:
        observation["errors"].append(f"link observation failed for {path}: {error}")
        return False
    return True


def _walk_inventory_directory(
    root: Path, directory: Path, found: set[str], observation: dict[str, Any]
) -> None:
    try:
        entries = sorted(directory.iterdir(), key=lambda path: path.name)
    except Exception as error:
        observation["errors"].append(f"enumeration failed for {directory}: {error}")
        return
    for path in entries:
        try:
            relative = path.relative_to(root).as_posix()
            if path.is_symlink():
                _record_symlink(root, path, observation)
                continue
            if path.is_dir():
                # Do not prune __pycache__: Python discovery can import source
                # files there. Only actual bytecode payloads are disposable.
                _walk_inventory_directory(root, path, found, observation)
                continue
            if path.suffix in {".pyc", ".pyo"}:
                continue
            if not path.is_file():
                observation["errors"].append(f"non-regular={relative}")
                continue
            found.add(relative)
        except Exception as error:
            observation["errors"].append(f"inventory observation failed for {path}: {error}")


def _inspect_inventory(root: Path) -> dict[str, Any]:
    observation = _new_inventory_observation()
    expected_relative = list(_HARNESS_EXPLICIT + _HARNESS_MODULES + _HARNESS_TESTS)
    for relative in expected_relative:
        path = root / relative
        if not _check_path_links(root, path, observation):
            continue
        try:
            if not path.is_file():
                observation["errors"].append(f"missing={relative}")
            else:
                observation["expected_readable"].add(relative)
        except Exception as error:
            observation["errors"].append(f"file observation failed for {relative}: {error}")

    for scope_relative, found_key in (
        ("scripts/bench_compare", "actual_modules"),
        ("scripts/tests", "actual_tests"),
    ):
        scope = root / scope_relative
        if not _check_path_links(root, scope, observation):
            continue
        try:
            if not scope.exists():
                continue
            if not scope.is_dir():
                observation["errors"].append(f"invalid_scope={scope_relative}")
                continue
        except Exception as error:
            observation["errors"].append(f"scope observation failed for {scope}: {error}")
            continue
        _walk_inventory_directory(root, scope, observation[found_key], observation)

    for relative in sorted(observation["actual_modules"] - set(_HARNESS_MODULES)):
        observation["errors"].append(f"unregistered_modules={relative}")
    for relative in sorted(observation["actual_tests"] - set(_HARNESS_TESTS)):
        observation["errors"].append(f"unregistered_tests={relative}")
    return observation


def _harness_files(root: Path) -> list[Path]:
    observation = _inspect_inventory(root)
    if observation["errors"]:
        raise BenchError(
            "harness inventory mismatch: " + "; ".join(observation["errors"])
        )
    return [
        root / relative
        for relative in _HARNESS_EXPLICIT + _HARNESS_MODULES + _HARNESS_TESTS
    ]


def _hash_files(root: Path) -> dict[str, Any]:
    return {
        str(path.relative_to(root)): {
            "sha256": sha256_file(path),
            "bytes": path.stat().st_size,
        }
        for path in _harness_files(root)
    }


def _partial_harness_manifest(root: Path) -> dict[str, Any]:
    """Best-effort actual after-state; observation failures are data, not skips."""
    try:
        observation = _inspect_inventory(root)
    except Exception as error:
        observation = _new_inventory_observation()
        observation["errors"].append(f"inventory observation failed: {error}")
    files: dict[str, Any] = {}
    candidates = (
        observation["expected_readable"]
        | observation["actual_modules"]
        | observation["actual_tests"]
    )
    for relative in sorted(candidates):
        path = root / relative
        if not _check_path_links(root, path, observation):
            continue
        try:
            files[relative] = {
                "sha256": sha256_file(path),
                "bytes": path.stat().st_size,
            }
        except Exception as error:
            observation["errors"].append(f"hash observation failed for {relative}: {error}")
    return {
        "files": files,
        "python": sys.version,
        "platform": platform.platform(),
        "errors": observation["errors"],
        "symlinks": observation["symlinks"],
    }


def current_harness_manifest(root: Path, *, partial: bool = False) -> dict[str, Any]:
    if partial:
        return _partial_harness_manifest(root)
    return {
        "files": _hash_files(root),
        "python": sys.version,
        "platform": platform.platform(),
    }


def write_harness_manifest(root: Path, output: Path) -> dict[str, Any]:
    manifest = current_harness_manifest(root)
    write_json(output / "harness-manifest.json", manifest)
    return manifest


def verify_harness_unchanged(root: Path, manifest: dict[str, Any]) -> dict[str, Any]:
    current = current_harness_manifest(root)
    if current["files"] != manifest["files"]:
        raise BenchError("harness or protocol files changed during the comparison")
    return current


class ArtifactSymlinkError(BenchError):
    def __init__(self, path: Path, target: str):
        self.path = path
        self.target = target
        self.cleanup_errors: list[BaseException] = []
        super().__init__(f"artifact symlink during hashing: {path} -> {target}")

    def add_cleanup_errors(self, errors: list[BaseException]) -> None:
        self.cleanup_errors.extend(errors)
        if errors:
            detail = "; ".join(
                f"{type(error).__name__}: {error}" for error in errors
            )
            self.args = (f"{self.args[0]}; cleanup failures: {detail}",)


def _artifact_identity(value: os.stat_result) -> tuple[int, int, int, int, int, int, int]:
    return (
        value.st_dev,
        value.st_ino,
        value.st_mode,
        value.st_size,
        value.st_mtime_ns,
        value.st_ctime_ns,
        value.st_nlink,
    )


def _require_artifact_identity(
    expected: os.stat_result, observed: os.stat_result, path: Path, label: str
) -> None:
    if _artifact_identity(expected) != _artifact_identity(observed):
        raise BenchError(f"artifact {label} changed while being hashed: {path}")


def _artifact_path_stat(path: Path, parent_fd: int) -> os.stat_result:
    observed = os.stat(path.name, dir_fd=parent_fd, follow_symlinks=False)
    if stat.S_ISLNK(observed.st_mode):
        target = os.readlink(path.name, dir_fd=parent_fd)
        raise ArtifactSymlinkError(path, target)
    return observed


def _artifact_cleanup(
    parent_fd: int, fd: int, reopened_parent_fd: int
) -> list[BaseException]:
    errors: list[BaseException] = []
    for label, descriptor in (
        ("artifact", fd),
        ("reopened parent", reopened_parent_fd),
        ("parent", parent_fd),
    ):
        if descriptor >= 0:
            try:
                os.close(descriptor)
            except BaseException as error:
                errors.append(BenchError(f"could not close {label}: {error}"))
    return errors


def _artifact_cleanup_detail(errors: list[BaseException]) -> str:
    return "; ".join(f"{type(error).__name__}: {error}" for error in errors)


def _artifact_file_hash(path: Path) -> tuple[str, int]:
    """Hash one stable regular pathname, detecting replacement during reading."""
    parent_fd = open_directory_nofollow(path.parent)
    fd = reopened_parent_fd = -1
    try:
        parent_before = os.fstat(parent_fd)
        pathname_before = _artifact_path_stat(path, parent_fd)
        if not stat.S_ISREG(pathname_before.st_mode):
            raise BenchError(f"artifact pathname is not regular: {path}")
        try:
            fd = os.open(
                path.name,
                os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK,
                dir_fd=parent_fd,
            )
        except OSError:
            # Classify a link installed between observation and open as such,
            # rather than losing its target in a generic ELOOP error.
            _artifact_path_stat(path, parent_fd)
            raise
        before = os.fstat(fd)
        if not stat.S_ISREG(before.st_mode):
            # O_NONBLOCK ensures a FIFO installed in the stat/open race cannot
            # hang the evidence writer before this descriptor check.
            raise BenchError(f"artifact is not a regular file: {path}")
        _require_artifact_identity(before, pathname_before, path, "pathname")

        digest = hashlib.sha256()
        while True:
            chunk = os.read(fd, 1024 * 1024)
            if not chunk:
                break
            digest.update(chunk)

        after = os.fstat(fd)
        # Inspect the pathname first: unlinking the opened file changes its
        # descriptor ctime/link count, and a replacement link must retain its
        # target in the evidence rather than being hidden by that generic change.
        pathname_after = _artifact_path_stat(path, parent_fd)
        _require_artifact_identity(before, after, path, "descriptor")
        if not stat.S_ISREG(pathname_after.st_mode):
            raise BenchError(f"artifact pathname is not regular: {path}")
        _require_artifact_identity(before, pathname_after, path, "pathname")
        _require_artifact_identity(parent_before, os.fstat(parent_fd), path, "parent")

        # A renamed parent can leave the original dirfd stable. Reopen the
        # absolute parent and require it to be the same directory as well.
        reopened_parent_fd = open_directory_nofollow(path.parent)
        _require_artifact_identity(
            parent_before, os.fstat(reopened_parent_fd), path, "reopened parent"
        )
        result = digest.hexdigest(), after.st_size
    except BaseException as primary:
        cleanup_errors = _artifact_cleanup(parent_fd, fd, reopened_parent_fd)
        if cleanup_errors:
            if isinstance(primary, ArtifactSymlinkError):
                # Preserve the classification and target; record secondary
                # close failures alongside them instead of replacing either.
                primary.add_cleanup_errors(cleanup_errors)
                raise
            raise BenchError(
                f"primary {type(primary).__name__}: {primary}; "
                f"cleanup failures: {_artifact_cleanup_detail(cleanup_errors)}"
            ) from primary
        raise
    else:
        cleanup_errors = _artifact_cleanup(parent_fd, fd, reopened_parent_fd)
        if cleanup_errors:
            raise BenchError(
                f"artifact-hash cleanup failures: "
                f"{_artifact_cleanup_detail(cleanup_errors)}"
            )
        return result


def _write_artifact_json(output: Path, manifest: dict[str, Any]) -> None:
    """Use the shared no-follow, parent-checked atomic JSON writer."""
    write_json_nofollow(output / "artifact-manifest.json", manifest)


def write_artifact_manifest(output: Path) -> None:
    files: dict[str, Any] = {}
    errors: list[str] = []
    symlinks: dict[str, str] = {}
    total_bytes = 0
    try:
        paths = sorted(output.rglob("*"))
    except BaseException as error:
        paths = []
        errors.append(f"artifact enumeration failed: {error}")
    for path in paths:
        relative = path.relative_to(output)
        try:
            mode = path.lstat().st_mode
            if stat.S_ISLNK(mode):
                target = os.readlink(path)
                symlinks[str(relative)] = target
                errors.append(f"artifact symlink: {relative} -> {target}")
                continue
            if stat.S_ISDIR(mode):
                continue
            if not stat.S_ISREG(mode):
                errors.append(f"artifact nonregular entry: {relative}")
                continue
            if path.name == "artifact-manifest.json":
                continue
            if relative.parts[0] == "build" and "target" in relative.parts:
                continue
            digest, size = _artifact_file_hash(path)
            files[str(relative)] = {"sha256": digest, "bytes": size}
            total_bytes += size
        except ArtifactSymlinkError as error:
            symlinks[str(relative)] = error.target
            errors.append(f"artifact symlink: {relative} -> {error.target}")
            for cleanup_error in error.cleanup_errors:
                errors.append(
                    f"artifact cleanup failure for {relative}: {cleanup_error}"
                )
        except BaseException as error:
            errors.append(f"artifact observation failed for {relative}: {error}")
    manifest = {
        "file_count": len(files),
        "total_bytes": total_bytes,
        "exclusions": [
            "build/*/target/** disposable Cargo intermediates; final executable SHA256 values are in identities.json and hashes-after.json"
        ],
        "files": files,
        "errors": errors,
        "symlinks": symlinks,
    }
    _write_artifact_json(output, manifest)
    if errors or symlinks:
        raise BenchError(f"artifact evidence failures: {errors}; symlinks={symlinks}")

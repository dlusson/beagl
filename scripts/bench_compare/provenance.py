"""Mechanical hash/source/archive/diff validation for frozen executables."""

from __future__ import annotations

from dataclasses import dataclass
import json
import os
from pathlib import Path
import re
import tarfile
import tempfile
from typing import Any

from .core import (
    BenchError,
    extract_bench_fens,
    sha256_file,
    write_json_nofollow as write_json,
)
from .process import run_bounded
from .source import engine_source_sha256


_REQUIRED = {
    "schema",
    "executable_sha256",
    "base_commit",
    "base_tree",
    "candidate_commit",
    "candidate_tree",
    "source_archive",
    "source_archive_sha256",
    "source_diff",
    "source_diff_sha256",
    "lockfile",
    "lockfile_sha256",
    "rust_toolchain",
    "rust_toolchain_sha256",
    "toolchain",
    "build_command",
    "build_environment",
    "reviewed_by",
    "review_evidence",
    "review_evidence_sha256",
}
_PATH_HASH_PAIRS = (
    ("source_archive", "source_archive_sha256"),
    ("source_diff", "source_diff_sha256"),
    ("lockfile", "lockfile_sha256"),
    ("rust_toolchain", "rust_toolchain_sha256"),
    ("review_evidence", "review_evidence_sha256"),
)


@dataclass(frozen=True)
class ProvenanceValidation:
    manifest: dict[str, Any]
    manifest_path: Path
    manifest_sha256: str
    engine_source_sha256: str
    bench_fens: tuple[str, ...]


def _environment() -> dict[str, str]:
    environment = {
        key: value for key, value in os.environ.items() if not key.startswith("GIT_")
    }
    environment.update({
        "GIT_CONFIG_NOSYSTEM": "1",
        "GIT_CONFIG_GLOBAL": "/dev/null",
        "LC_ALL": "C",
    })
    return environment


def _run(command: list[str], cwd: Path | None = None) -> str:
    completed = run_bounded(command, 120, env=_environment(), cwd=cwd)
    if completed.returncode != 0:
        raise BenchError(
            f"provenance command failed {command}: {completed.stderr.strip()}"
        )
    return completed.stdout.strip()


def _git(root: Path, *args: str) -> str:
    return _run(["git", "-C", str(root), *args])


def _hash(value: Any, label: str) -> str:
    if not isinstance(value, str) or re.fullmatch(r"[0-9a-f]{64}", value) is None:
        raise BenchError(f"provenance {label} must be a lowercase SHA256")
    return value


def _git_id(value: Any, label: str, nullable: bool = False) -> str | None:
    if nullable and value is None:
        return None
    if not isinstance(value, str) or re.fullmatch(r"[0-9a-f]{40}", value) is None:
        raise BenchError(f"provenance {label} must be a full lowercase git object ID")
    return value


def _validate_files(data: dict[str, Any], manifest_path: Path) -> dict[str, Any]:
    normalized = dict(data)
    for path_field, hash_field in _PATH_HASH_PAIRS:
        expected = _hash(data[hash_field], hash_field)
        raw_path = data[path_field]
        if not isinstance(raw_path, str) or not raw_path:
            raise BenchError(f"provenance {path_field} must be a path string")
        evidence = Path(raw_path)
        if not evidence.is_absolute():
            evidence = manifest_path.parent / evidence
        evidence = evidence.resolve()
        if not evidence.is_file():
            raise BenchError(f"provenance evidence is missing: {evidence}")
        actual = sha256_file(evidence)
        if actual != expected:
            raise BenchError(
                f"provenance {path_field} hash mismatch: expected {expected}, got {actual}"
            )
        normalized[path_field] = str(evidence)
        normalized[hash_field] = actual
    return normalized


def _validate_commit(root: Path, commit: str, tree: str, label: str) -> None:
    actual_commit = _git(root, "rev-parse", "--verify", f"{commit}^{{commit}}")
    actual_tree = _git(root, "rev-parse", "--verify", f"{commit}^{{tree}}")
    if actual_commit != commit or actual_tree != tree:
        raise BenchError(
            f"provenance {label} commit/tree mismatch: {actual_commit}/{actual_tree}"
        )


def _reconstruct_tree(
    archive: Path, diff: Path, base_tree: str, candidate_tree: str
) -> tuple[str, dict[str, str], tuple[str, ...]]:
    with tempfile.TemporaryDirectory(prefix="beagl-provenance-") as temporary:
        source = Path(temporary) / "source"
        source.mkdir()
        try:
            with tarfile.open(archive) as bundle:
                bundle.extractall(source, filter="data")
        except (OSError, tarfile.TarError) as error:
            raise BenchError(f"could not extract provenance archive {archive}: {error}") from error
        _run(["git", "init", "--quiet"], cwd=source)
        _run(["git", "-c", "core.autocrlf=false", "add", "--force", "-A"], cwd=source)
        actual_base = _run(["git", "write-tree"], cwd=source)
        if actual_base != base_tree:
            raise BenchError(
                f"provenance archive tree {actual_base} != declared base tree {base_tree}"
            )
        if diff.stat().st_size:
            _run(
                ["git", "apply", "--binary", "--whitespace=error", str(diff)],
                cwd=source,
            )
            _run(["git", "-c", "core.autocrlf=false", "add", "--force", "-A"], cwd=source)
        actual_candidate = _run(["git", "write-tree"], cwd=source)
        if actual_candidate != candidate_tree:
            raise BenchError(
                f"provenance reconstructed tree {actual_candidate} != declared "
                f"candidate tree {candidate_tree}"
            )
        candidate_hashes: dict[str, str] = {}
        for filename, hash_field in (
            ("Cargo.lock", "lockfile_sha256"),
            ("rust-toolchain.toml", "rust_toolchain_sha256"),
        ):
            path = source / filename
            if not path.is_file():
                raise BenchError(f"reconstructed candidate lacks {filename}")
            candidate_hashes[hash_field] = sha256_file(path)
        bench_source = source / "crates/engine/src/bench.rs"
        if not bench_source.is_file():
            raise BenchError("reconstructed candidate lacks crates/engine/src/bench.rs")
        bench_fens = tuple(extract_bench_fens(bench_source.read_text()))
        return engine_source_sha256(source), candidate_hashes, bench_fens


def load_frozen_provenance(
    root: Path, manifest_path: Path, executable_sha256: str
) -> ProvenanceValidation:
    resolved_manifest = manifest_path.resolve()
    try:
        data = json.loads(resolved_manifest.read_text())
    except (OSError, json.JSONDecodeError) as error:
        raise BenchError(f"could not read provenance manifest {resolved_manifest}: {error}") from error
    if not isinstance(data, dict) or set(data) != _REQUIRED:
        missing = sorted(_REQUIRED - set(data)) if isinstance(data, dict) else []
        unexpected = sorted(set(data) - _REQUIRED) if isinstance(data, dict) else []
        raise BenchError(
            f"provenance manifest schema mismatch; missing={missing}, unexpected={unexpected}"
        )
    if type(data["schema"]) is not int or data["schema"] != 2:
        raise BenchError("provenance manifest schema must be integer 2")
    if _hash(data["executable_sha256"], "executable_sha256") != executable_sha256:
        raise BenchError("provenance manifest executable hash does not match the frozen binary")
    base_commit = _git_id(data["base_commit"], "base_commit")
    base_tree = _git_id(data["base_tree"], "base_tree")
    candidate_commit = _git_id(data["candidate_commit"], "candidate_commit", nullable=True)
    candidate_tree = _git_id(data["candidate_tree"], "candidate_tree")
    assert base_commit is not None and base_tree is not None and candidate_tree is not None
    if _git(root, "rev-parse", "--show-object-format") != "sha1":
        raise BenchError("provenance validation requires a sha1 git object database")
    _validate_commit(root, base_commit, base_tree, "base")
    if candidate_commit is not None:
        _validate_commit(root, candidate_commit, candidate_tree, "candidate")
    if not isinstance(data["toolchain"], str) or not data["toolchain"].strip():
        raise BenchError("provenance toolchain must be a nonempty string")
    if (
        not isinstance(data["build_command"], list)
        or not data["build_command"]
        or any(not isinstance(item, str) or not item for item in data["build_command"])
    ):
        raise BenchError("provenance build_command must be a nonempty string list")
    if not isinstance(data["build_environment"], dict):
        raise BenchError("provenance build_environment must be an object")
    if not isinstance(data["reviewed_by"], str) or not data["reviewed_by"].strip():
        raise BenchError("provenance reviewed_by must identify the reviewer")
    normalized = _validate_files(data, resolved_manifest)
    archive = Path(normalized["source_archive"])
    diff = Path(normalized["source_diff"])
    fingerprint, candidate_hashes, bench_fens = _reconstruct_tree(
        archive, diff, base_tree, candidate_tree
    )
    for hash_field, actual in candidate_hashes.items():
        if actual != normalized[hash_field]:
            raise BenchError(
                f"reconstructed candidate {hash_field} {actual} != cited evidence "
                f"{normalized[hash_field]}"
            )
    return ProvenanceValidation(
        manifest=normalized,
        manifest_path=resolved_manifest,
        manifest_sha256=sha256_file(resolved_manifest),
        engine_source_sha256=fingerprint,
        bench_fens=bench_fens,
    )


def frozen_evidence_state(
    manifest_path: Path, expected_manifest_sha256: str, manifest: dict[str, Any]
) -> dict[str, Any]:
    """Observe every file, retaining partial state and all observation errors."""
    state: dict[str, Any] = {
        "manifest": str(manifest_path),
        "expected_manifest_sha256": expected_manifest_sha256,
        "actual_manifest_sha256": None,
        "evidence": {},
        "errors": [],
    }
    errors: list[str] = state["errors"]
    try:
        actual_manifest = sha256_file(manifest_path)
        state["actual_manifest_sha256"] = actual_manifest
        if actual_manifest != expected_manifest_sha256:
            errors.append("frozen provenance manifest changed during comparison")
    except BaseException as error:
        errors.append(f"frozen provenance manifest observation failed: {error}")
    for path_field, hash_field in _PATH_HASH_PAIRS:
        expected = manifest.get(hash_field)
        hash_valid = (
            isinstance(expected, str)
            and re.fullmatch(r"[0-9a-f]{64}", expected) is not None
        )
        evidence: dict[str, Any] = {
            "path": None,
            "expected_sha256": expected,
            "actual_sha256": None,
        }
        state["evidence"][path_field] = evidence
        if not hash_valid:
            errors.append(f"frozen provenance {hash_field} metadata is invalid")
        # Path observation and actual hashing do not depend on valid expected
        # metadata; otherwise a missing hash would erase required after-state.
        try:
            path = Path(manifest[path_field])
            evidence["path"] = str(path)
            actual = sha256_file(path)
            evidence["actual_sha256"] = actual
            if hash_valid and actual != expected:
                errors.append(
                    "frozen provenance evidence changed during comparison: "
                    f"{path_field} {path}"
                )
        except BaseException as error:
            evidence["error"] = str(error)
            errors.append(f"frozen provenance {path_field} observation failed: {error}")
    return state


def verify_frozen_evidence(
    manifest_path: Path,
    expected_manifest_sha256: str,
    manifest: dict[str, Any],
    after_path: Path | None = None,
) -> None:
    try:
        state = frozen_evidence_state(manifest_path, expected_manifest_sha256, manifest)
    except BaseException as error:
        # Even an unexpected state-construction fault must not suppress the
        # independent after-state attempt.
        state = {
            "manifest": str(manifest_path),
            "expected_manifest_sha256": expected_manifest_sha256,
            "actual_manifest_sha256": None,
            "evidence": {},
            "errors": [f"frozen provenance state construction failed: {error}"],
        }
    if after_path is not None:
        try:
            write_json(after_path, state)
        except BaseException as error:
            state["errors"].append(f"frozen provenance after-state write failed: {error}")
    if state["errors"]:
        raise BenchError(f"frozen provenance evidence failure: {state['errors']}")

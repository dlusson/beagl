"""Executable provenance, isolated ref builds, and identity gates."""

from __future__ import annotations

from dataclasses import dataclass
import hashlib
import os
from pathlib import Path
import tarfile
from typing import Any

from .core import BenchError, sha256_file, write_json
from .process import run_bounded
from .provenance import load_frozen_provenance, verify_frozen_evidence
from .source import engine_source_sha256


_EMPTY_SHA256 = hashlib.sha256(b"").hexdigest()
_ENVIRONMENT_ALLOWLIST = (
    "PATH",
    "HOME",
    "CARGO_HOME",
    "RUSTUP_HOME",
    "USER",
    "LOGNAME",
    "LANG",
)


@dataclass(frozen=True)
class ExecutableIdentity:
    path: Path
    sha256: str
    origin: str
    ref: str | None
    source_commit: str | None
    source_tree: str | None
    lockfile_sha256: str | None
    source_diff_sha256: str | None
    build_command: tuple[str, ...] | None
    build_log: Path | None
    provenance_verified: bool = False
    provenance_manifest_sha256: str | None = None
    provenance_manifest: dict[str, Any] | None = None
    toolchain_log: Path | None = None
    build_environment: tuple[str, ...] = ()
    provenance_manifest_path: Path | None = None
    engine_source_sha256: str | None = None
    bench_fens: tuple[str, ...] | None = None

    def to_dict(self) -> dict[str, Any]:
        return {
            "path": str(self.path),
            "sha256": self.sha256,
            "origin": self.origin,
            "ref": self.ref,
            "source_commit": self.source_commit,
            "source_tree": self.source_tree,
            "lockfile_sha256": self.lockfile_sha256,
            "source_diff_sha256": self.source_diff_sha256,
            "build_command": list(self.build_command) if self.build_command else None,
            "build_log": str(self.build_log) if self.build_log else None,
            "provenance_verified": self.provenance_verified,
            "provenance_manifest_sha256": self.provenance_manifest_sha256,
            "provenance_manifest": self.provenance_manifest,
            "toolchain_log": str(self.toolchain_log) if self.toolchain_log else None,
            "build_environment": list(self.build_environment),
            "provenance_manifest_path": (
                str(self.provenance_manifest_path) if self.provenance_manifest_path else None
            ),
            "engine_source_sha256": self.engine_source_sha256,
            "bench_fens": list(self.bench_fens) if self.bench_fens is not None else None,
        }


def _git(root: Path, *args: str) -> str:
    completed = run_bounded(["git", "-C", str(root), *args], 30)
    if completed.returncode != 0:
        raise BenchError(f"git {' '.join(args)} failed: {completed.stderr.strip()}")
    return completed.stdout.strip()


def _head(root: Path) -> str:
    return _git(root, "rev-parse", "HEAD")


def _reject_dirty_engine_head(root: Path, commit: str) -> None:
    if commit != _head(root):
        return
    status = _git(
        root,
        "status",
        "--porcelain",
        "--untracked-files=all",
        "--",
        "crates",
        ".cargo",
        "Cargo.toml",
        "Cargo.lock",
        "rust-toolchain.toml",
        "build.rs",
    )
    if status:
        raise BenchError(
            "ref names the dirty HEAD; commit the engine changes or supply a frozen "
            f"candidate binary instead of archiving them away:\n{status}"
        )


def prepare_frozen(
    root: Path, path: Path, provenance_path: Path | None = None
) -> ExecutableIdentity:
    resolved = path.resolve()
    if not resolved.is_file():
        raise BenchError(f"frozen executable does not exist: {resolved}")
    if not os.access(resolved, os.X_OK):
        raise BenchError(f"frozen executable is not executable: {resolved}")
    executable_sha = sha256_file(resolved)
    if provenance_path is not None:
        validation = load_frozen_provenance(root, provenance_path, executable_sha)
        manifest = validation.manifest
        return ExecutableIdentity(
            path=resolved,
            sha256=executable_sha,
            origin="frozen-manifest",
            ref=None,
            source_commit=manifest["candidate_commit"],
            source_tree=manifest["candidate_tree"],
            lockfile_sha256=manifest["lockfile_sha256"],
            source_diff_sha256=manifest["source_diff_sha256"],
            build_command=tuple(manifest["build_command"]),
            build_log=None,
            provenance_verified=True,
            provenance_manifest_sha256=validation.manifest_sha256,
            provenance_manifest=manifest,
            build_environment=tuple(sorted(manifest["build_environment"])),
            provenance_manifest_path=validation.manifest_path,
            engine_source_sha256=validation.engine_source_sha256,
            bench_fens=validation.bench_fens,
        )

    # Current-worktree fields are diagnostic context only, never source proof.
    commit = _head(root)
    tree = _git(root, "rev-parse", "HEAD^{tree}")
    diff = run_bounded(
        [
            "git", "-C", str(root), "diff", "--binary", "HEAD", "--",
            "crates", ".cargo", "Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "build.rs",
        ],
        30,
        text=False,
    )
    if diff.returncode != 0:
        raise BenchError(f"could not record frozen-binary source diff: {diff.stderr!r}")
    lockfile = root / "Cargo.lock"
    return ExecutableIdentity(
        path=resolved,
        sha256=executable_sha,
        origin="frozen",
        ref=None,
        source_commit=commit,
        source_tree=tree,
        lockfile_sha256=sha256_file(lockfile) if lockfile.is_file() else None,
        source_diff_sha256=hashlib.sha256(diff.stdout).hexdigest(),
        build_command=None,
        build_log=None,
        provenance_verified=False,
        engine_source_sha256=engine_source_sha256(root),
    )


def _sanitized_environment(target_dir: Path) -> dict[str, str]:
    environment = {
        name: os.environ[name] for name in _ENVIRONMENT_ALLOWLIST if name in os.environ
    }
    environment.update({
        "CARGO_TARGET_DIR": str(target_dir),
        "CARGO_INCREMENTAL": "0",
        "LC_ALL": "C",
        "TZ": "UTC",
    })
    return environment


def _toolchain_log(source_dir: Path, workdir: Path, environment: dict[str, str]) -> Path:
    path = workdir / "toolchain.log"
    lines: list[str] = []
    for command in (("rustc", "-vV"), ("cargo", "-vV")):
        completed = run_bounded(command, 60, env=environment, cwd=source_dir)
        lines.append(
            f"=== {command}: rc={completed.returncode} ===\n"
            f"{completed.stdout}{completed.stderr}"
        )
        path.write_text("\n".join(lines))
        if completed.returncode != 0:
            raise BenchError(f"toolchain command failed for archived ref: {command}; see {path}")
    return path


def prepare_ref(
    root: Path, ref: str, workdir: Path, build_timeout_seconds: float = 1800
) -> ExecutableIdentity:
    commit = _git(root, "rev-parse", "--verify", f"{ref}^{{commit}}")
    tree = _git(root, "rev-parse", "--verify", f"{ref}^{{tree}}")
    _reject_dirty_engine_head(root, commit)
    if workdir.exists():
        raise BenchError(f"ref build directory already exists: {workdir}")
    source_dir = workdir / "source"
    target_dir = workdir / "target"
    source_dir.mkdir(parents=True)
    archive = workdir / "source.tar"
    archived = run_bounded(
        ["git", "-C", str(root), "archive", "--format=tar", "--output", str(archive), commit],
        120,
    )
    if archived.returncode != 0:
        raise BenchError(f"git archive {ref} failed: {archived.stderr.strip()}")
    with tarfile.open(archive) as bundle:
        bundle.extractall(source_dir, filter="data")
    manifest = source_dir / "Cargo.toml"
    if not manifest.is_file():
        raise BenchError(f"ref {ref} has no Cargo.toml")
    environment = _sanitized_environment(target_dir)
    write_json(workdir / "build-metadata.json", {
        "source_commit": commit,
        "source_tree": tree,
        "environment": environment,
        "environment_allowlist": list(_ENVIRONMENT_ALLOWLIST),
        "build_timeout_seconds": build_timeout_seconds,
    })
    toolchain_log = _toolchain_log(source_dir, workdir, environment)
    build_log = workdir / "build.log"
    command = (
        "cargo",
        "build",
        "--release",
        "-p",
        "engine",
        "--locked",
        "--manifest-path",
        str(manifest),
    )
    completed = run_bounded(
        command,
        build_timeout_seconds,
        env=environment,
        log_path=build_log,
        cwd=source_dir,
    )
    if completed.returncode != 0:
        raise BenchError(f"release build failed for {ref}; see {build_log}")
    executable = target_dir / "release" / "engine"
    if not executable.is_file() or not os.access(executable, os.X_OK):
        raise BenchError(f"release build produced no executable for {ref}: {executable}")
    lockfile = source_dir / "Cargo.lock"
    return ExecutableIdentity(
        path=executable,
        sha256=sha256_file(executable),
        origin="ref-build",
        ref=ref,
        source_commit=commit,
        source_tree=tree,
        lockfile_sha256=sha256_file(lockfile) if lockfile.is_file() else None,
        source_diff_sha256=_EMPTY_SHA256,
        build_command=command,
        build_log=build_log,
        provenance_verified=True,
        toolchain_log=toolchain_log,
        build_environment=tuple(sorted(environment)),
        engine_source_sha256=engine_source_sha256(source_dir),
    )


def identity_class(base: ExecutableIdentity, candidate: ExecutableIdentity) -> str:
    if base.sha256 == candidate.sha256:
        return "byte-identical"
    verified_origins = {"ref-build", "frozen-manifest"}
    if (
        base.origin not in verified_origins
        or candidate.origin not in verified_origins
        or not base.provenance_verified
        or not candidate.provenance_verified
        or base.engine_source_sha256 is None
        or candidate.engine_source_sha256 is None
    ):
        return "unverified-provenance"
    if base.engine_source_sha256 == candidate.engine_source_sha256:
        return "same-source-different-binary"
    return "distinct"


def require_identity_permission(
    base: ExecutableIdentity, candidate: ExecutableIdentity, allow_identical: bool
) -> str:
    kind = identity_class(base, candidate)
    if kind != "distinct" and not allow_identical:
        raise BenchError(
            f"refusing implicit {kind} comparison; use --allow-identical only for an "
            "explicit A/A, build-identity, or unverified-provenance control"
        )
    return kind


def verify_unchanged(identities: dict[str, ExecutableIdentity]) -> None:
    for name, identity in identities.items():
        current = sha256_file(identity.path)
        if current != identity.sha256:
            raise BenchError(
                f"{name} executable changed during comparison: {identity.sha256} -> {current}"
            )
        if (
            identity.provenance_manifest_path is not None
            and identity.provenance_manifest_sha256 is not None
            and identity.provenance_manifest is not None
        ):
            verify_frozen_evidence(
                identity.provenance_manifest_path,
                identity.provenance_manifest_sha256,
                identity.provenance_manifest,
            )


def write_identities(path: Path, identities: dict[str, ExecutableIdentity], kind: str) -> None:
    write_json(
        path,
        {
            "identity_class": kind,
            "identities": {name: identity.to_dict() for name, identity in identities.items()},
            "note": (
                "Only distinct verified engine-source fingerprints are eligible for review; "
                "whole-repository/docs-only differences are not engine changes. Byte-identical, "
                "same-engine-source, and unverified-provenance "
                "comparisons are controls only. Frozen current-worktree fields without a manifest "
                "are diagnostic context, not proof of source. Manifest schema/hash checks do not "
                "replace independent review of the cited review evidence."
            ),
        },
    )

"""Atomic, strictly pinned acceptance-manifest loading without engine/core imports."""

from __future__ import annotations

import hashlib
import json
import os
from pathlib import Path
import re
import stat
from typing import Any


ACCEPTANCE_MANIFEST_SHA256 = "b8cf4d81d45f090eecd84375c6cee295080a5f1b8d3bcf0f1b7b33f28e129784"
_TOP_KEYS = {"schema", "protocol", "accepted_base", "approved_candidates"}
_BASE_KEYS = {"commits", "engine_source_sha256", "binary_sha256"}
_OPEN_FLAGS = os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK
_DIRECTORY_FLAGS = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW


class AcceptanceManifestError(ValueError):
    """The fixed acceptance trust root failed identity, hash, or schema validation."""

    def __init__(self, message: str, *, actual_sha256: str | None = None) -> None:
        super().__init__(message)
        # Observational after-evidence only; rejected data is never returned.
        self.actual_sha256 = actual_sha256


def _identity(value: os.stat_result) -> tuple[int, int, int, int, int, int, int]:
    return (
        value.st_dev,
        value.st_ino,
        value.st_mode,
        value.st_size,
        value.st_mtime_ns,
        value.st_ctime_ns,
        value.st_nlink,
    )


def _open_parent(absolute: Path) -> int:
    descriptor = os.open(absolute.anchor, _DIRECTORY_FLAGS)
    try:
        for part in absolute.parts[1:-1]:
            next_descriptor = os.open(part, _DIRECTORY_FLAGS, dir_fd=descriptor)
            os.close(descriptor)
            descriptor = next_descriptor
        return descriptor
    except BaseException:
        os.close(descriptor)
        raise


class _StableFile:
    """One opened regular file plus pathname and absolute-parent identity checks."""

    def __init__(self, path: Path) -> None:
        self.absolute = Path(os.path.abspath(path))
        self.parent_fd = _open_parent(self.absolute)
        self.file_fd = -1
        try:
            self.parent_identity = _identity(os.fstat(self.parent_fd))
            self.file_fd = os.open(
                self.absolute.name, _OPEN_FLAGS, dir_fd=self.parent_fd
            )
            self.before = os.fstat(self.file_fd)
            if not stat.S_ISREG(self.before.st_mode):
                raise AcceptanceManifestError(
                    f"acceptance manifest is not a regular file: {self.absolute}"
                )
        except BaseException as primary:
            try:
                self.close()
            except BaseException as cleanup:
                raise AcceptanceManifestError(
                    f"{primary}; manifest initialization cleanup also failed: {cleanup}"
                ) from primary
            raise

    def read_bytes(self) -> bytes:
        chunks: list[bytes] = []
        while True:
            chunk = os.read(self.file_fd, 1024 * 1024)
            if not chunk:
                break
            chunks.append(chunk)
        self.verify()
        return b"".join(chunks)

    def verify(self) -> None:
        descriptor = os.fstat(self.file_fd)
        pathname = os.stat(
            self.absolute.name, dir_fd=self.parent_fd, follow_symlinks=False
        )
        if not (
            _identity(self.before) == _identity(descriptor) == _identity(pathname)
        ):
            raise AcceptanceManifestError(
                f"acceptance manifest changed while being read: {self.absolute}"
            )
        reopened_fd = _open_parent(self.absolute)
        try:
            if _identity(os.fstat(reopened_fd)) != self.parent_identity:
                raise AcceptanceManifestError(
                    f"acceptance manifest parent changed while being read: {self.absolute}"
                )
        finally:
            os.close(reopened_fd)

    def close(self) -> None:
        errors: list[OSError] = []
        if self.file_fd >= 0:
            try:
                os.close(self.file_fd)
            except OSError as error:
                errors.append(error)
            self.file_fd = -1
        if hasattr(self, "parent_fd"):
            try:
                os.close(self.parent_fd)
            except OSError as error:
                errors.append(error)
            self.parent_fd = -1
        if errors:
            raise AcceptanceManifestError(
                f"acceptance manifest close failed: {errors}"
            )


def _sha256(value: Any, label: str) -> str:
    if not isinstance(value, str) or re.fullmatch(r"[0-9a-f]{64}", value) is None:
        raise AcceptanceManifestError(f"acceptance {label} must be a lowercase SHA256")
    return value


def _git_list(value: Any, label: str) -> list[str]:
    if not isinstance(value, list):
        raise AcceptanceManifestError(f"acceptance {label} must be a list")
    for index, item in enumerate(value):
        if not isinstance(item, str) or re.fullmatch(r"[0-9a-f]{40}", item) is None:
            raise AcceptanceManifestError(
                f"acceptance {label}[{index}] must be a full lowercase git ID"
            )
    return value


def _validate_schema(data: Any) -> dict[str, Any]:
    if not isinstance(data, dict) or set(data) != _TOP_KEYS:
        raise AcceptanceManifestError("acceptance manifest top-level schema mismatch")
    if type(data["schema"]) is not int or data["schema"] != 1:
        raise AcceptanceManifestError("acceptance manifest schema must be integer 1")
    if data["protocol"] != "platform-first-phase-A":
        raise AcceptanceManifestError("acceptance manifest protocol mismatch")
    base = data["accepted_base"]
    if not isinstance(base, dict) or set(base) != _BASE_KEYS:
        raise AcceptanceManifestError("acceptance accepted_base schema mismatch")
    _git_list(base["commits"], "accepted_base.commits")
    _sha256(base["engine_source_sha256"], "accepted_base.engine_source_sha256")
    _sha256(base["binary_sha256"], "accepted_base.binary_sha256")
    if not isinstance(data["approved_candidates"], list):
        raise AcceptanceManifestError("accepted candidates must be a list")
    return data


def load_acceptance_manifest(
    path: Path, *, expected_sha256: str
) -> tuple[dict[str, Any], str]:
    """Hash and parse one stable byte read, always enforcing the supplied pin."""
    try:
        reader = _StableFile(path)
    except AcceptanceManifestError:
        raise
    except OSError as error:
        raise AcceptanceManifestError(
            f"could not open acceptance manifest {path}: {error}"
        ) from error
    actual: str | None = None
    primary: BaseException | None = None
    try:
        payload = reader.read_bytes()
        actual = hashlib.sha256(payload).hexdigest()
        if actual != expected_sha256:
            raise AcceptanceManifestError(
                "acceptance manifest SHA256 does not match the reviewed pin; "
                "update manifest and pin together through independent review"
            )
        try:
            data = _validate_schema(json.loads(payload.decode("utf-8")))
        except (UnicodeDecodeError, json.JSONDecodeError) as error:
            raise AcceptanceManifestError(
                f"could not parse acceptance manifest {path}: {error}"
            ) from error
        # Detect replacement during hashing or JSON parsing as well as reading.
        reader.verify()
        result = (data, actual)
    except BaseException as error:
        primary = error
        if isinstance(error, AcceptanceManifestError):
            if actual is not None and error.actual_sha256 is None:
                error.actual_sha256 = actual
            raise
        if isinstance(error, OSError):
            raise AcceptanceManifestError(
                f"could not read acceptance manifest {path}: {error}",
                actual_sha256=actual,
            ) from error
        raise
    finally:
        try:
            reader.close()
        except BaseException as cleanup:
            if primary is not None:
                observed = actual or getattr(primary, "actual_sha256", None)
                raise AcceptanceManifestError(
                    f"{primary}; manifest cleanup also failed: {cleanup}",
                    actual_sha256=observed,
                ) from primary
            raise
    return result

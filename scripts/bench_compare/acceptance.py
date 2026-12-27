"""Pinned accepted-base and reviewed-candidate acceptance gate."""

from __future__ import annotations

import json
from pathlib import Path
import re
from typing import Any, Callable

from .config import CompareConfig
from .core import BenchError, sha256_file, write_json_nofollow as write_json
from .identity import ExecutableIdentity


ACCEPTANCE_MANIFEST_SHA256 = "b8cf4d81d45f090eecd84375c6cee295080a5f1b8d3bcf0f1b7b33f28e129784"
_TOP_KEYS = {"schema", "protocol", "accepted_base", "approved_candidates"}
_BASE_KEYS = {"commits", "engine_source_sha256", "binary_sha256"}
_CANDIDATE_KEYS = {
    "engine_source_sha256",
    "commits",
    "binary_sha256",
    "reviewed_diff",
    "reviewed_diff_sha256",
    "review_evidence",
    "review_evidence_sha256",
}
_EVIDENCE_PAIRS = (
    ("reviewed_diff", "reviewed_diff_sha256"),
    ("review_evidence", "review_evidence_sha256"),
)


class AcceptanceEvidenceError(BenchError):
    """Primary validation error plus any durable-record logging error."""

    def __init__(self, primary: BaseException, secondary: BaseException | None = None):
        self.errors = (primary,) if secondary is None else (primary, secondary)
        message = str(primary)
        if secondary is not None:
            message += f"; acceptance record logging also failed: {secondary}"
        super().__init__(message)


def _sha256(value: Any, label: str) -> str:
    if not isinstance(value, str) or re.fullmatch(r"[0-9a-f]{64}", value) is None:
        raise BenchError(f"acceptance {label} must be a lowercase SHA256")
    return value


def _sha256_list(value: Any, label: str) -> list[str]:
    if not isinstance(value, list):
        raise BenchError(f"acceptance {label} must be a list")
    return [_sha256(item, f"{label}[{index}]") for index, item in enumerate(value)]


def _git_list(value: Any, label: str) -> list[str]:
    if not isinstance(value, list):
        raise BenchError(f"acceptance {label} must be a list")
    for index, item in enumerate(value):
        if not isinstance(item, str) or re.fullmatch(r"[0-9a-f]{40}", item) is None:
            raise BenchError(f"acceptance {label}[{index}] must be a full lowercase git ID")
    return value


def _trusted_manifest(root: Path) -> Path:
    path = (root / "scripts/bench_compare/acceptance-v1.json").resolve()
    actual = sha256_file(path)
    if actual != ACCEPTANCE_MANIFEST_SHA256:
        raise BenchError(
            "acceptance manifest SHA256 does not match the reviewed pin; "
            "update manifest and pin together through independent review"
        )
    return path


def _load(path: Path) -> tuple[dict[str, Any], str]:
    try:
        data = json.loads(path.read_text())
    except (OSError, json.JSONDecodeError) as error:
        raise BenchError(f"could not read acceptance manifest {path}: {error}") from error
    if not isinstance(data, dict) or set(data) != _TOP_KEYS:
        raise BenchError("acceptance manifest top-level schema mismatch")
    if type(data["schema"]) is not int or data["schema"] != 1:
        raise BenchError("acceptance manifest schema must be integer 1")
    if data["protocol"] != "platform-first-phase-A":
        raise BenchError("acceptance manifest protocol mismatch")
    base = data["accepted_base"]
    if not isinstance(base, dict) or set(base) != _BASE_KEYS:
        raise BenchError("acceptance accepted_base schema mismatch")
    _git_list(base["commits"], "accepted_base.commits")
    _sha256(base["engine_source_sha256"], "accepted_base.engine_source_sha256")
    _sha256(base["binary_sha256"], "accepted_base.binary_sha256")
    if not isinstance(data["approved_candidates"], list):
        raise BenchError("accepted candidates must be a list")
    return data, sha256_file(path)


def _evidence_path(manifest: Path, value: Any, label: str) -> Path:
    if not isinstance(value, str) or not value:
        raise BenchError(f"acceptance {label} must be a path")
    path = Path(value)
    if not path.is_absolute():
        path = manifest.parent / path
    return path.resolve()


def _approved_candidate(
    manifest_path: Path,
    entries: list[Any],
    candidate: ExecutableIdentity,
    record: dict[str, Any],
    save_record: Callable[[], None],
) -> dict[str, Any] | None:
    for entry in entries:
        if not isinstance(entry, dict) or set(entry) != _CANDIDATE_KEYS:
            raise BenchError("acceptance candidate entry schema mismatch")
        _sha256(entry["engine_source_sha256"], "candidate.engine_source_sha256")
        commits = _git_list(entry["commits"], "candidate.commits")
        binaries = _sha256_list(entry["binary_sha256"], "candidate.binary_sha256")
        for _path_field, hash_field in _EVIDENCE_PAIRS:
            _sha256(entry[hash_field], f"candidate.{hash_field}")
        if entry["engine_source_sha256"] != candidate.engine_source_sha256:
            continue
        if candidate.origin == "ref-build":
            if candidate.source_commit not in commits:
                continue
        elif candidate.origin == "frozen-manifest":
            if candidate.sha256 not in binaries:
                continue
            if commits and candidate.source_commit not in commits:
                continue
        else:
            continue
        normalized = dict(entry)
        record["candidate_approval"] = normalized
        save_record()
        for path_field, hash_field in _EVIDENCE_PAIRS:
            path = _evidence_path(manifest_path, entry[path_field], path_field)
            normalized[path_field] = str(path)
            normalized[f"{path_field}_expected_sha256"] = entry[hash_field]
            save_record()
            actual = sha256_file(path)
            normalized[f"{path_field}_observed_before_sha256"] = actual
            if actual != entry[hash_field]:
                raise BenchError(f"acceptance {path_field} hash mismatch: {path}")
            normalized[hash_field] = actual
            save_record()
        return normalized
    return None


def validate_acceptance_identities(
    config: CompareConfig,
    identities: dict[str, ExecutableIdentity],
    identity_kind: str,
) -> None:
    manifest_path = (config.root / "scripts/bench_compare/acceptance-v1.json").resolve()
    record: dict[str, Any] = {
        "identity_class": identity_kind,
        "accepted": False,
        "manifest": str(manifest_path),
        "expected_manifest_sha256": ACCEPTANCE_MANIFEST_SHA256,
    }

    def save_record() -> None:
        write_json(config.output_dir / "acceptance-validation.json", record)

    try:
        save_record()
        record["observed_manifest_sha256_before"] = sha256_file(manifest_path)
        manifest_path = _trusted_manifest(config.root)
        record["manifest"] = str(manifest_path)
        record["observed_manifest_sha256_before"] = sha256_file(manifest_path)
        data, manifest_sha = _load(manifest_path)
        record["manifest_sha256"] = manifest_sha
        save_record()
        accepted = data["accepted_base"]
        base = identities["base"]
        candidate = identities["candidate"]
        record["base_engine_source_sha256"] = base.engine_source_sha256
        record["candidate_engine_source_sha256"] = candidate.engine_source_sha256
        if base.engine_source_sha256 != accepted["engine_source_sha256"]:
            raise BenchError("acceptance base engine fingerprint is not the reviewed baseline")
        base_ok = (
            base.origin == "ref-build"
            and base.provenance_verified
            and base.source_commit in accepted["commits"]
        ) or (
            base.origin == "frozen-manifest"
            and base.provenance_verified
            and base.sha256 == accepted["binary_sha256"]
        ) or (
            identity_kind == "byte-identical"
            and base.sha256 == accepted["binary_sha256"]
            and candidate.sha256 == accepted["binary_sha256"]
        )
        if not base_ok:
            raise BenchError("acceptance base commit/binary is not the reviewed baseline")
        record["base_accepted"] = True
        if identity_kind == "distinct":
            approval = _approved_candidate(
                manifest_path, data["approved_candidates"], candidate, record, save_record
            )
            if approval is None:
                raise BenchError(
                    "distinct candidate is not approved for its origin in the pinned "
                    "acceptance manifest; independent review must register exact "
                    "fingerprint/commit/binary and hashed diff/evidence"
                )
            record["candidate_approval"] = approval
        elif identity_kind not in {"byte-identical", "same-source-different-binary"}:
            raise BenchError(f"acceptance identity class is not eligible: {identity_kind}")
        record["accepted"] = True
        record["scope"] = (
            "distinct reviewed candidate" if identity_kind == "distinct"
            else "control only; no engine-speed claim"
        )
        save_record()
    except BaseException as error:
        record["error"] = str(error)
        try:
            save_record()
        except BaseException as record_error:
            raise AcceptanceEvidenceError(error, record_error) from error
        raise AcceptanceEvidenceError(error) from error


def verify_acceptance_evidence(output: Path, root: Path) -> None:
    """Write all observable after-state, aggregating independent failures."""
    after: dict[str, Any] = {
        "manifest": None,
        "expected_manifest_sha256": ACCEPTANCE_MANIFEST_SHA256,
        "actual_manifest_sha256": None,
        "approval_evidence": {},
        "errors": [],
    }
    errors: list[str] = after["errors"]
    record: dict[str, Any] = {}
    try:
        loaded = json.loads((output / "acceptance-validation.json").read_text())
        if not isinstance(loaded, dict):
            raise BenchError("acceptance validation record is not an object")
        record = loaded
    except BaseException as error:
        errors.append(f"acceptance record observation failed: {error}")

    # Keep the fixed, unresolved path as a fallback for independent read
    # attempts if resolving a malicious symlink itself fails.
    fixed_path = root / "scripts/bench_compare/acceptance-v1.json"
    manifest_path = fixed_path
    try:
        manifest_path = fixed_path.resolve()
        after["manifest"] = str(manifest_path)
    except BaseException as error:
        after["manifest"] = str(fixed_path)
        errors.append(f"acceptance manifest path observation failed: {error}")
    after["expected_manifest_sha256"] = ACCEPTANCE_MANIFEST_SHA256
    after["record_observed"] = {
        "manifest": record.get("manifest"),
        "manifest_sha256": record.get("manifest_sha256"),
        "expected_manifest_sha256": record.get("expected_manifest_sha256"),
    }
    recorded_path = record.get("manifest")
    if not isinstance(recorded_path, str) or not recorded_path:
        errors.append("validation record manifest path is missing or invalid")
    else:
        try:
            resolved_recorded = Path(recorded_path).resolve()
            if recorded_path != str(manifest_path) or resolved_recorded != manifest_path:
                errors.append("validation record manifest path mismatch")
        except BaseException as error:
            errors.append(f"validation record manifest path observation failed: {error}")
    # Never use `or` or a None check here: missing, null, and non-string
    # alternates must not be hidden by a correct canonical field.
    for field in ("manifest_sha256", "expected_manifest_sha256"):
        recorded_pin = record.get(field)
        if not isinstance(recorded_pin, str) or not recorded_pin:
            errors.append(f"validation record {field} is missing or invalid")
        elif recorded_pin != ACCEPTANCE_MANIFEST_SHA256:
            errors.append(f"validation record pin mismatch: {field}")
    try:
        actual_manifest = sha256_file(manifest_path)
        after["actual_manifest_sha256"] = actual_manifest
        if actual_manifest != ACCEPTANCE_MANIFEST_SHA256:
            errors.append("acceptance manifest hash mismatch")
    except BaseException as error:
        errors.append(f"acceptance manifest observation failed: {error}")

    approvals: list[Any] = []
    try:
        manifest_data = json.loads(manifest_path.read_text())
        if not isinstance(manifest_data, dict):
            raise BenchError("acceptance manifest is not an object")
        entries = manifest_data.get("approved_candidates")
        if not isinstance(entries, list):
            raise BenchError("acceptance approved_candidates is not a list")
        approvals.extend(entries)
    except BaseException as error:
        errors.append(f"acceptance manifest parse failed: {error}")

    seen: set[str] = set()
    for approval in approvals:
        if not isinstance(approval, dict):
            errors.append("malformed candidate approval entry")
            continue
        for path_field, hash_field in _EVIDENCE_PAIRS:
            raw_path = approval.get(path_field)
            expected_hash = approval.get(hash_field)
            alternate_hash = approval.get(f"{path_field}_expected_sha256")
            if alternate_hash is not None and alternate_hash != expected_hash:
                errors.append(f"conflicting approval hash fields for {path_field}")
            hash_valid = (
                isinstance(expected_hash, str)
                and re.fullmatch(r"[0-9a-f]{64}", expected_hash) is not None
            )
            if not hash_valid:
                errors.append(f"invalid approval hash metadata for {path_field}")
            if not isinstance(raw_path, str) or not raw_path:
                errors.append(f"incomplete approval path for {path_field}")
                continue
            key = raw_path
            evidence: dict[str, Any] = {
                "path": key,
                "expected_sha256": expected_hash,
                "actual_sha256": None,
            }
            try:
                path = Path(raw_path)
                if not path.is_absolute():
                    path = manifest_path.parent / path
                key = str(path.resolve())
                evidence["path"] = key
            except BaseException as error:
                evidence["error"] = f"path resolution failed: {error}"
                after["approval_evidence"][key] = evidence
                errors.append(f"{path_field} path observation failed for {key}: {error}")
                continue
            if key in seen:
                previous = after["approval_evidence"].get(key)
                if previous is not None and previous.get("expected_sha256") != expected_hash:
                    errors.append(f"conflicting expected hashes for approval evidence: {key}")
                continue
            seen.add(key)
            after["approval_evidence"][key] = evidence
            try:
                actual = sha256_file(path)
                evidence["actual_sha256"] = actual
                if hash_valid and actual != expected_hash:
                    errors.append(f"{path_field} hash mismatch: {key}")
            except BaseException as error:
                evidence["error"] = str(error)
                errors.append(f"{path_field} observation failed for {key}: {error}")
    try:
        write_json(output / "acceptance-evidence-after.json", after)
    except BaseException as error:
        errors.append(f"acceptance after-state write failed: {error}")
    if errors:
        raise BenchError(f"acceptance evidence failure: {errors}")

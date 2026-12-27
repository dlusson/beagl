"""End-to-end benchmark comparison workflow with exception-safe evidence finalization."""

from __future__ import annotations

from pathlib import Path
import hashlib
import os
import stat
import shutil
import uuid
from typing import Any, Callable

from .acceptance import (
    AcceptanceEvidenceError,
    validate_acceptance_identities,
    verify_acceptance_evidence,
)
from .config import CompareConfig
from .core import (
    BenchError,
    InconclusiveMeasurement,
    load_bench_fens,
    sha256_file,
    write_json_nofollow as write_json,
)
from .evidence import (
    current_harness_manifest,
    machine_evidence,
    tool_versions,
    write_artifact_manifest,
    write_harness_manifest,
)
from .identity import (
    ExecutableIdentity,
    prepare_frozen,
    prepare_ref,
    require_identity_permission,
    write_identities,
)
from .phases import overall_decision, semantic_phase, timing_phase
from .provenance import verify_frozen_evidence
from .report import markdown_report


__all__ = ["CompareConfig", "run_comparison", "overall_decision"]


def _prepare_identities(
    config: CompareConfig, identities: dict[str, ExecutableIdentity]
) -> None:
    for side, ref, binary, provenance in (
        ("base", config.base_ref, config.base_binary, config.base_provenance),
        ("candidate", config.candidate_ref, config.candidate_binary, config.candidate_provenance),
    ):
        if ref is not None:
            identities[side] = prepare_ref(
                config.root, ref, config.output_dir / "build" / side,
                config.build_timeout_seconds,
            )
        else:
            assert binary is not None
            frozen_copy = config.output_dir / "frozen" / f"{side}.engine"
            frozen_copy.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(binary, frozen_copy)
            identities[side] = prepare_frozen(config.root, frozen_copy, provenance)
        write_json(config.output_dir / "identity-progress.json", {
            name: identity.to_dict() for name, identity in identities.items()
        })


def _fens_for_identity(config: CompareConfig, identity: ExecutableIdentity) -> list[str]:
    if identity.bench_fens is not None:
        return list(identity.bench_fens)
    if identity.origin == "ref-build" and identity.build_log is not None:
        source = identity.build_log.parent / "source" / "crates" / "engine" / "src" / "bench.rs"
        return load_bench_fens(source)
    # Unverified frozen binaries are diagnostic controls only; this is not source proof.
    return load_bench_fens(config.root / "crates" / "engine" / "src" / "bench.rs")


def _write_summary_and_report(
    config: CompareConfig,
    identity_kind: str,
    semantic: dict[str, Any],
    summaries: dict[str, Any],
    decision: str,
    finalization_errors: list[BaseException],
) -> None:
    report = markdown_report(config, identity_kind, semantic, summaries, decision)
    (config.output_dir / "report.md").write_text(report)
    write_json(config.output_dir / "summary.json", {
        "decision": decision,
        "mode": config.mode,
        "identity_class": identity_kind,
        "semantic_report": "semantic-report.json" if semantic else None,
        "fixed_node_scope": semantic.get("fixed_node_scope"),
        "actual_total_nodes_consumed": None,
        "finalization_errors": [str(error) for error in finalization_errors],
        "workloads": summaries,
    })


def _after_manifest_schema_errors(after: Any) -> list[str]:
    if not isinstance(after, dict):
        return ["after-manifest is not an object"]
    errors: list[str] = []
    for field in ("python", "platform"):
        if not isinstance(after.get(field), str) or not after.get(field):
            errors.append(f"{field} is missing or not a nonempty string")
    files = after.get("files")
    if not isinstance(files, dict):
        errors.append("files is missing or not an object")
    else:
        for name, record in files.items():
            if not isinstance(name, str) or not name:
                errors.append("file name is missing or invalid")
                continue
            if not isinstance(record, dict):
                errors.append(f"file record is not an object: {name}")
                continue
            digest = record.get("sha256")
            if (
                not isinstance(digest, str)
                or len(digest) != 64
                or any(character not in "0123456789abcdef" for character in digest)
            ):
                errors.append(f"file SHA256 is invalid: {name}")
            size = record.get("bytes")
            if type(size) is not int or size < 0:
                errors.append(f"file byte count is invalid: {name}")
    observation_errors = after.get("errors")
    if not isinstance(observation_errors, list) or any(
        not isinstance(error, str) for error in observation_errors
    ):
        errors.append("errors is missing or not a string list")
    symlinks = after.get("symlinks")
    if not isinstance(symlinks, dict) or any(
        not isinstance(key, str) or not isinstance(value, str)
        for key, value in symlinks.items()
    ):
        errors.append("symlinks is missing or not a string mapping")
    return errors


def _collect_executable_after_evidence(
    config: CompareConfig,
    identities: dict[str, ExecutableIdentity],
    error_sink: list[BaseException] | None = None,
) -> list[BaseException]:
    """Independently preserve executable/provenance after-state."""
    errors = error_sink if error_sink is not None else []
    executable_state: dict[str, Any] = {}
    for side, identity in identities.items():
        observed: str | None = None
        try:
            data = identity.to_dict()
        except BaseException as error:
            errors.append(error)
            data = {"path": str(identity.path), "sha256": identity.sha256}
        try:
            observed = sha256_file(identity.path)
            data["observed_sha256"] = observed
            data["unchanged"] = observed == identity.sha256
            if observed != identity.sha256:
                raise BenchError(
                    f"{side} executable changed during comparison: "
                    f"{identity.sha256} -> {observed}"
                )
        except BaseException as error:
            data["observed_sha256"] = observed
            data["unchanged"] = False
            errors.append(error)
        executable_state[side] = data
        try:
            if (
                identity.provenance_manifest_path is not None
                and identity.provenance_manifest_sha256 is not None
                and identity.provenance_manifest is not None
            ):
                verify_frozen_evidence(
                    identity.provenance_manifest_path,
                    identity.provenance_manifest_sha256,
                    identity.provenance_manifest,
                    config.output_dir / f"provenance-evidence-after-{side}.json",
                )
        except BaseException as error:
            errors.append(error)
    try:
        write_json(config.output_dir / "hashes-after.json", executable_state)
    except BaseException as error:
        errors.append(error)
    return errors


def _collect_harness_after_evidence(
    config: CompareConfig,
    harness: dict[str, Any] | None,
    error_sink: list[BaseException] | None = None,
) -> list[BaseException]:
    """Independently preserve partial harness after-state and identity checks."""
    errors = error_sink if error_sink is not None else []
    after: Any = None
    try:
        after = current_harness_manifest(config.root, partial=True)
    except BaseException as error:
        errors.append(error)
        after = {
            "files": {},
            "python": None,
            "platform": None,
            "errors": [str(error)],
            "symlinks": {},
        }
    # The after-state write is independent of observation and comparison
    # failures; even a partial/failed inventory must leave durable evidence.
    try:
        write_json(config.output_dir / "harness-manifest-after.json", after)
    except BaseException as error:
        errors.append(error)
    try:
        schema_errors = _after_manifest_schema_errors(after)
    except BaseException as error:
        schema_errors = [f"schema validation aborted: {error}"]
    if schema_errors:
        errors.append(BenchError(f"invalid harness after-manifest: {schema_errors}"))
    try:
        if harness is not None:
            if after["files"] != harness["files"]:
                errors.append(BenchError("harness or protocol files changed during the comparison"))
            for field in ("python", "platform"):
                if after.get(field) != harness.get(field):
                    errors.append(BenchError(f"harness {field} changed during the comparison"))
    except BaseException as error:
        errors.append(error)
    try:
        observation_errors = after.get("errors")
        if observation_errors:
            errors.append(BenchError(f"harness after-observation failures: {observation_errors}"))
    except BaseException as error:
        errors.append(error)
    try:
        symlinks = after.get("symlinks")
        if symlinks:
            errors.append(BenchError(f"harness after-symlink failures: {symlinks}"))
    except BaseException as error:
        errors.append(error)

    return errors


def _collect_acceptance_after_evidence(
    config: CompareConfig, error_sink: list[BaseException] | None = None
) -> list[BaseException]:
    """Independently detect and verify acceptance after-evidence."""
    errors = error_sink if error_sink is not None else []
    record_path = config.output_dir / "acceptance-validation.json"
    record_entry = False
    try:
        record_path.lstat()
        record_entry = True
    except FileNotFoundError:
        pass
    except BaseException as error:
        # Unknown entry state is treated as present and verified, never skipped.
        record_entry = True
        errors.append(BenchError(f"acceptance record entry observation failed: {error}"))
    if config.mode == "acceptance" or record_entry:
        try:
            verify_acceptance_evidence(config.output_dir, config.root)
        except BaseException as error:
            errors.append(error)
    return errors


def _after_evidence_operations(
    config: CompareConfig,
    identities: dict[str, ExecutableIdentity],
    harness: dict[str, Any] | None,
    error_sink: list[BaseException] | None = None,
) -> tuple[Callable[[], list[BaseException]], ...]:
    errors = error_sink if error_sink is not None else []
    return (
        lambda: _collect_harness_after_evidence(config, harness, errors),
        lambda: _collect_acceptance_after_evidence(config, errors),
        lambda: _collect_executable_after_evidence(config, identities, errors),
    )


def _collect_after_evidence(
    config: CompareConfig,
    identities: dict[str, ExecutableIdentity],
    harness: dict[str, Any] | None,
    error_sink: list[BaseException] | None = None,
    operations: tuple[Callable[[], list[BaseException]], ...] | None = None,
) -> list[BaseException]:
    """Attempt operations with one shared sink; iterator aborts retain prior errors."""
    errors = error_sink if error_sink is not None else []
    if operations is None:
        try:
            operations = tuple(_after_evidence_operations(config, identities, harness, errors))
        except BaseException as error:
            errors.append(error)
            return errors
    try:
        for operation in operations:
            try:
                result = operation()
                if isinstance(result, list) and result is not errors:
                    errors.extend(result)
            except BaseException as error:
                errors.append(error)
    except BaseException as error:
        # The shared sink already contains errors from completed operations.
        # Re-raise so the caller can retry the same materialized tuple.
        errors.append(error)
        raise
    return errors


def _silent_close(fd: int) -> None:
    if fd >= 0:
        try:
            os.close(fd)
        except OSError:
            pass


def _read_regular_descriptor(fd: int, label: str) -> bytes:
    if not stat.S_ISREG(os.fstat(fd).st_mode):
        raise BenchError(f"history source is not a regular file: {label}")
    chunks: list[bytes] = []
    while True:
        chunk = os.read(fd, 1024 * 1024)
        if not chunk:
            break
        chunks.append(chunk)
    return b"".join(chunks)


def _read_regular_path_no_block(path: Path) -> bytes:
    fd = os.open(path, os.O_RDONLY | os.O_NONBLOCK)
    try:
        return _read_regular_descriptor(fd, str(path))
    finally:
        _silent_close(fd)


def _open_existing_directory(path: Path) -> int:
    """Open every absolute parent component without following any symlink."""
    absolute = Path(os.path.abspath(path))
    fd = os.open(absolute.anchor, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        for part in absolute.parts[1:]:
            next_fd = os.open(
                part, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=fd
            )
            os.close(fd)
            fd = next_fd
        return fd
    except BaseException:
        _silent_close(fd)
        raise


def _open_child_directory(parent_fd: int, name: str) -> int:
    try:
        os.mkdir(name, dir_fd=parent_fd)
    except FileExistsError:
        pass
    return os.open(
        name, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=parent_fd
    )


def _history_write_bytes(
    history_fd: int, name: str, data: bytes, error_sink: list[BaseException]
) -> None:
    """Write a regular temp file and atomically replace, never follow, destination."""
    temporary = f".{name}.{uuid.uuid4().hex}.tmp"
    fd = -1
    replace_attempted = False
    try:
        fd = os.open(
            temporary,
            os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW,
            0o600,
            dir_fd=history_fd,
        )
        view = memoryview(data)
        while view:
            written = os.write(fd, view)
            if written <= 0:
                raise OSError(f"short history write for {name}")
            view = view[written:]
        os.fsync(fd)
        os.close(fd)
        fd = -1
        # An ambiguous replace result must never cause deletion of a new
        # entrant that reused the temporary pathname.
        replace_attempted = True
        os.replace(
            temporary, name, src_dir_fd=history_fd, dst_dir_fd=history_fd
        )
        mode = os.stat(name, dir_fd=history_fd, follow_symlinks=False).st_mode
        if not stat.S_ISREG(mode):
            raise BenchError(f"history destination is not regular: {name}")
    except BaseException as error:
        error_sink.append(BenchError(f"could not write history file {name}: {error}"))
        _silent_close(fd)
        if not replace_attempted:
            try:
                os.unlink(temporary, dir_fd=history_fd)
            except FileNotFoundError:
                pass
            except BaseException as cleanup_error:
                error_sink.append(cleanup_error)


def _preserve_after_entry(
    output: Path,
    output_fd: int,
    attempt_fd: int,
    name: str,
    error_sink: list[BaseException],
) -> None:
    mode = os.stat(name, dir_fd=output_fd, follow_symlinks=False).st_mode
    if stat.S_ISLNK(mode):
        target = os.readlink(name, dir_fd=output_fd)
        # Linux link targets are arbitrary bytes. os.fsencode round-trips
        # surrogate-escaped, non-UTF-8 targets instead of aborting the loop.
        _history_write_bytes(
            attempt_fd,
            f"{name}.symlink.txt",
            os.fsencode(target) + b"\n",
            error_sink,
        )
        error_sink.append(
            BenchError(f"first-pass after-evidence symlink: {name} -> {target}")
        )
        try:
            target_path = Path(target)
            if not target_path.is_absolute():
                target_path = output / target_path
            data = _read_regular_path_no_block(target_path)
        except BaseException as error:
            error_sink.append(
                BenchError(f"could not preserve first-pass symlink target {name}: {error}")
            )
            return
        # Independent writes: a target-byte failure does not skip the hash attempt.
        _history_write_bytes(attempt_fd, f"{name}.target", data, error_sink)
        _history_write_bytes(
            attempt_fd,
            f"{name}.target.sha256",
            (hashlib.sha256(data).hexdigest() + "\n").encode(),
            error_sink,
        )
        return
    if stat.S_ISREG(mode):
        source_fd = os.open(
            name,
            os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK,
            dir_fd=output_fd,
        )
        try:
            data = _read_regular_descriptor(source_fd, name)
        finally:
            _silent_close(source_fd)
        _history_write_bytes(attempt_fd, name, data, error_sink)
        return
    _history_write_bytes(
        attempt_fd,
        f"{name}.nonregular.txt",
        f"mode={stat.S_IFMT(mode)}\n".encode(),
        error_sink,
    )
    error_sink.append(BenchError(f"first-pass after-evidence nonregular entry: {name}"))


def _preserve_after_attempt(output: Path, error_sink: list[BaseException]) -> None:
    """Retain first-pass files and link targets using no-follow dirfd writes."""
    output = Path(os.path.abspath(output))
    output_fd = history_fd = attempt_fd = -1
    try:
        output_fd = _open_existing_directory(output)
        history_fd = _open_child_directory(output_fd, "after-evidence-history")
        attempt_fd = _open_child_directory(history_fd, "attempt-1")
    except BaseException as error:
        error_sink.append(BenchError(f"unsafe history parent: {error}"))
    finally:
        _silent_close(history_fd)
    if attempt_fd < 0:
        _silent_close(output_fd)
        return
    try:
        try:
            entries = sorted(os.listdir(output_fd))
        except BaseException as error:
            error_sink.append(error)
            entries = []
        for name in entries:
            if not (
                name in {
                    "harness-manifest-after.json",
                    "acceptance-evidence-after.json",
                    "hashes-after.json",
                }
                or name.startswith("provenance-evidence-after-")
            ):
                continue
            # Every candidate is independent: encoding, observation, and read
            # faults are recorded without skipping any later evidence file.
            try:
                _preserve_after_entry(
                    output, output_fd, attempt_fd, name, error_sink
                )
            except BaseException as error:
                error_sink.append(
                    BenchError(f"could not preserve first-pass after-evidence {name}: {error}")
                )
    finally:
        _silent_close(output_fd)
        _silent_close(attempt_fd)


def _write_finalization_errors(output: Path, errors: list[BaseException]) -> None:
    write_json(output / "finalization-errors.json", {
        "errors": [
            {"type": type(error).__name__, "error": str(error)} for error in errors
        ]
    })


def _retry_operation(
    errors: list[BaseException], operation: Callable[..., Any], *args: Any
) -> bool:
    for _attempt in range(2):
        try:
            operation(*args)
            return True
        except BaseException as error:
            errors.append(error)
    return False


def _quarantine_file(path: Path, directory: Path) -> None:
    directory.mkdir(parents=True, exist_ok=True)
    path.replace(directory / f"{path.name}.pre-fallback")


def _quarantine_if_exists(path: Path, directory: Path) -> None:
    if path.exists():
        _quarantine_file(path, directory)


def _fallback_final_records(
    config: CompareConfig,
    identity_kind: str,
    semantic: dict[str, Any],
    summaries: dict[str, Any],
    errors: list[BaseException],
) -> None:
    output = config.output_dir

    def status() -> dict[str, Any]:
        return {
            "decision": "EVIDENCE_FAILURE",
            "errors": [str(error) for error in errors],
        }

    # Establish authoritative failure status before touching earlier records.
    _retry_operation(errors, write_json, output / "final-status.json", status())
    for name in ("summary.json", "report.md", "artifact-manifest.json"):
        _retry_operation(
            errors, _quarantine_if_exists, output / name, output / "quarantine"
        )
    _retry_operation(errors, write_json, output / "summary.json", {
        "decision": "EVIDENCE_FAILURE",
        "mode": config.mode,
        "identity_class": identity_kind,
        "semantic_report": "semantic-report.json" if semantic else None,
        "fixed_node_scope": semantic.get("fixed_node_scope"),
        "actual_total_nodes_consumed": None,
        "finalization_errors": [str(error) for error in errors],
        "workloads": summaries,
    })
    _retry_operation(
        errors,
        lambda path, text: path.write_text(text),
        output / "report.md",
        "# Benchmark comparison report\n\n- Decision: **EVIDENCE_FAILURE**\n"
        f"- Finalization errors: {errors}\n",
    )
    _retry_operation(errors, _write_finalization_errors, output, errors)
    _retry_operation(errors, write_json, output / "final-status.json", status())
    _retry_operation(errors, write_artifact_manifest, output)
    # Record any artifact errors, then make one final artifact attempt after that write.
    _retry_operation(errors, write_json, output / "final-status.json", status())
    _retry_operation(errors, write_artifact_manifest, output)


def run_comparison(config: CompareConfig) -> str:
    config.validate()
    if config.output_dir.exists():
        raise BenchError(f"output directory already exists; choose a fresh isolated directory: {config.output_dir}")
    config.output_dir.mkdir(parents=True)
    stage = "machine/identity"
    identities: dict[str, ExecutableIdentity] = {}
    identity_kind = "unknown"
    semantic: dict[str, Any] = {}
    summaries: dict[str, Any] = {}
    harness: dict[str, Any] | None = None
    decision = "ERROR"
    failure: BaseException | None = None
    finalization_errors: list[BaseException] = []
    try:
        write_json(config.output_dir / "config.json", config.to_dict())
        harness = write_harness_manifest(config.root, config.output_dir)
        machine_evidence(
            config.output_dir, config.require_quiet and not config.semantic_only
        )
        tool_versions(config.output_dir)
        _prepare_identities(config, identities)
        identity_kind = require_identity_permission(
            identities["base"], identities["candidate"], config.allow_identical
        )
        write_identities(config.output_dir / "identities.json", identities, identity_kind)
        if config.mode == "acceptance" and identity_kind == "unverified-provenance":
            raise InconclusiveMeasurement(
                "acceptance requires verified source provenance for distinct binaries"
            )
        if config.mode == "acceptance":
            validate_acceptance_identities(config, identities, identity_kind)
        base_fens = _fens_for_identity(config, identities["base"])
        candidate_fens = _fens_for_identity(config, identities["candidate"])
        if base_fens != candidate_fens:
            raise BenchError("base and candidate BENCH_FENS differ")
        stage = "semantic"
        semantic, references = semantic_phase(config, identities, base_fens)
        stage = "timing"
        invalid_timing = {
            side: value["search_only_nps_status"]
            for side, value in semantic["long_timing"].items()
            if value["search_only_nps_status"] != "OK"
        }
        if invalid_timing:
            raise InconclusiveMeasurement(
                f"semantic reference long timing is not usable: {invalid_timing}"
            )
        if config.semantic_only:
            decision = overall_decision(config.mode, identity_kind, {}, True)
        else:
            summaries = timing_phase(
                config, identities, base_fens, identity_kind,
                semantic["long_nodes"]["base"], references, summaries=summaries,
            )
            decision = overall_decision(config.mode, identity_kind, summaries, False)
    except AcceptanceEvidenceError as error:
        failure = error
        finalization_errors.extend(error.errors)
        decision = "EVIDENCE_FAILURE"
        try:
            write_json(config.output_dir / "failure.json", {
                "stage": stage, "error": str(error), "error_type": type(error).__name__,
            })
        except BaseException as write_error:
            finalization_errors.extend([error, write_error])
            failure = BenchError(f"{error}; failure logging also failed: {write_error}")
    except InconclusiveMeasurement as error:
        decision = overall_decision(
            config.mode, identity_kind, summaries, False,
            measurement_inconclusive=True,
        )
        try:
            write_json(config.output_dir / "failure.json", {
                "stage": stage, "error": str(error), "error_type": type(error).__name__,
            })
        except BaseException as write_error:
            finalization_errors.extend([error, write_error])
            failure = BenchError(f"{error}; failure logging also failed: {write_error}")
            decision = "EVIDENCE_FAILURE"
    except BaseException as error:
        failure = error
        decision = "ERROR"
        try:
            write_json(config.output_dir / "failure.json", {
                "stage": stage, "error": str(error), "error_type": type(error).__name__,
            })
        except BaseException as write_error:
            finalization_errors.extend([error, write_error])
            failure = BenchError(f"{error}; failure logging also failed: {write_error}")
            decision = "EVIDENCE_FAILURE"

    try:
        after_operations = tuple(
            _after_evidence_operations(config, identities, harness, finalization_errors)
        )
    except BaseException as error:
        finalization_errors.append(BenchError(f"after-evidence operation factory aborted: {error}"))
        after_operations = ()
    try:
        _collect_after_evidence(
            config, identities, harness,
            error_sink=finalization_errors, operations=after_operations,
        )
    except BaseException as error:
        finalization_errors.append(BenchError(f"after-evidence collection aborted: {error}"))
        try:
            _preserve_after_attempt(config.output_dir, finalization_errors)
        except BaseException as preserve_error:
            finalization_errors.append(preserve_error)
        for operation in after_operations:
            try:
                result = operation()
                if isinstance(result, list) and result is not finalization_errors:
                    finalization_errors.extend(result)
            except BaseException as fallback_error:
                finalization_errors.append(
                    BenchError(f"after-evidence fallback operation aborted: {fallback_error}")
                )
    if finalization_errors:
        decision = "EVIDENCE_FAILURE"
        if failure is None:
            failure = BenchError(f"evidence finalization failed: {finalization_errors}")

    records_current = False
    for _attempt in range(3):
        record_failed = False
        try:
            if finalization_errors:
                _write_finalization_errors(config.output_dir, finalization_errors)
            _write_summary_and_report(
                config, identity_kind, semantic, summaries, decision, finalization_errors
            )
        except BaseException as error:
            record_failed = True
            finalization_errors.append(error)
            decision = "EVIDENCE_FAILURE"
            if failure is None:
                failure = error
        artifact_failed = False
        try:
            write_artifact_manifest(config.output_dir)
        except BaseException as error:
            artifact_failed = True
            finalization_errors.append(error)
            decision = "EVIDENCE_FAILURE"
            if failure is None:
                failure = error
        if not record_failed and not artifact_failed:
            records_current = True
            break

    if not records_current:
        decision = "EVIDENCE_FAILURE"
        try:
            _fallback_final_records(
                config, identity_kind, semantic, summaries, finalization_errors
            )
        except BaseException as error:
            finalization_errors.append(error)
            _retry_operation(
                finalization_errors,
                write_json,
                config.output_dir / "final-status.json",
                {
                    "decision": "EVIDENCE_FAILURE",
                    "errors": [str(item) for item in finalization_errors],
                },
            )
            _retry_operation(
                finalization_errors, write_artifact_manifest, config.output_dir
            )
    if finalization_errors:
        decision = "EVIDENCE_FAILURE"
        if failure is None:
            failure = BenchError(f"evidence finalization failed: {finalization_errors}")
    if failure is not None:
        if finalization_errors:
            raise BenchError(
                f"{failure}; finalization errors: {finalization_errors}"
            ) from failure
        raise failure
    return decision

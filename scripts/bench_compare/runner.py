"""Bounded process and UCI runners with executed-inode identity evidence."""

from __future__ import annotations

from copy import deepcopy
from dataclasses import dataclass
import hashlib
import json
import os
from pathlib import Path
import select
import stat
import subprocess
import time
from typing import Any, Callable, Iterable

from .acceptance_manifest import (
    ACCEPTANCE_MANIFEST_SHA256,
    AcceptanceManifestError,
    load_acceptance_manifest,
)
from .process import EXIT_TIMEOUT_SECONDS, reap_killed
from .core import (
    BenchError,
    InfoReport,
    PositionResult,
    parse_bestmove_line,
    parse_info_line,
)
from .rootdraw import (
    ROOT_DRAW_REASON,
    RootDrawEvidenceError,
    _exact_engine_depth_command,
    _independent_sparse_board,
    _legal_sparse_move,
    _root_draw_report_signature,
)


_IO_TIMEOUT_SECONDS = 2.0
_PROC_OPEN_FLAGS = os.O_RDONLY | os.O_NONBLOCK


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


def _hash_descriptor(descriptor: int) -> dict[str, Any]:
    before = os.fstat(descriptor)
    if not stat.S_ISREG(before.st_mode):
        raise BenchError("executable identity descriptor is not a regular file")
    digest = hashlib.sha256()
    offset = 0
    while True:
        chunk = os.pread(descriptor, 1024 * 1024, offset)
        if not chunk:
            break
        digest.update(chunk)
        offset += len(chunk)
    after = os.fstat(descriptor)
    if _identity(before) != _identity(after):
        raise BenchError("executable descriptor changed while being hashed")
    return {
        "sha256": digest.hexdigest(),
        "device": before.st_dev,
        "inode": before.st_ino,
        "mode": before.st_mode,
        "size": before.st_size,
        "mtime_ns": before.st_mtime_ns,
        "ctime_ns": before.st_ctime_ns,
        "nlink": before.st_nlink,
    }


def _same_file(left: dict[str, Any], right: dict[str, Any]) -> bool:
    return all(
        left[field] == right[field]
        for field in (
            "sha256",
            "device",
            "inode",
            "mode",
            "size",
            "mtime_ns",
            "ctime_ns",
            "nlink",
        )
    )


def _canonical_digest(value: Any) -> str:
    encoded = json.dumps(value, sort_keys=True, separators=(",", ":")).encode("utf-8")
    return hashlib.sha256(encoded).hexdigest()


class UciConnection:
    """A binary, unbuffered UCI connection with executed-descriptor identity."""

    def __init__(
        self,
        executable: Path,
        transcript_path: Path,
        stderr_path: Path,
        expected_sha256: str | None = None,
        root: Path | None = None,
    ):
        self.executable = executable
        self.transcript_path = transcript_path
        self.stderr_path = stderr_path
        self.transcript_path.parent.mkdir(parents=True, exist_ok=True)
        self.stderr_path.parent.mkdir(parents=True, exist_ok=True)
        self._transcript = self.transcript_path.open("w", encoding="utf-8")
        try:
            self._stderr = self.stderr_path.open("wb")
        except BaseException:
            self._transcript.close()
            raise
        self._buffer = bytearray()
        self._closed = False
        self._executable_fd = -1
        self._descriptor_before: dict[str, Any] | None = None
        self._descriptor_after: dict[str, Any] | None = None
        self._process_before: dict[str, Any] | None = None
        self._process_after: dict[str, Any] | None = None
        self._executable_kind = "unknown"
        self.root_draw_identity: dict[str, Any] = {
            "verified": False,
            "reason": "no accepted-root verification requested",
        }
        self.run_evidence: dict[str, Any] = {}
        try:
            self._open_and_verify_executable(expected_sha256, root)
            descriptor_path = f"/proc/self/fd/{self._executable_fd}"
            self.process = subprocess.Popen(
                [str(executable)],
                executable=descriptor_path,
                pass_fds=(self._executable_fd,),
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                stderr=self._stderr,
                bufsize=0,
                start_new_session=True,
            )
            if self.process.stdin is None or self.process.stdout is None:
                raise BenchError(f"could not open UCI pipes for {executable}")
            self._stdin = self.process.stdin
            self._stdout = self.process.stdout
            os.set_blocking(self._stdin.fileno(), False)
            self._process_before = self._verify_process_identity()
            self._record("START", f"{executable} via {descriptor_path}")
        except BaseException as error:
            cleanup_errors: list[BaseException] = []
            process = getattr(self, "process", None)
            if process is not None:
                try:
                    reap_killed(process)
                except BaseException as cleanup_error:
                    cleanup_errors.append(cleanup_error)
            handles = [
                getattr(self, "_stdin", None),
                getattr(self, "_stdout", None),
                self._transcript,
                self._stderr,
            ]
            for handle in handles:
                if handle is None:
                    continue
                try:
                    if not handle.closed:
                        handle.close()
                except BaseException as cleanup_error:
                    cleanup_errors.append(cleanup_error)
            try:
                self._close_executable_descriptor()
            except BaseException as cleanup_error:
                cleanup_errors.append(cleanup_error)
            self._closed = True
            raise BenchError(
                f"UCI initialization failed for {executable}: {error}; "
                f"cleanup errors={cleanup_errors}"
            ) from error

    def _close_executable_descriptor(self) -> None:
        if self._executable_fd >= 0:
            descriptor = self._executable_fd
            self._executable_fd = -1
            os.close(descriptor)

    def _open_and_verify_executable(
        self, expected_sha256: str | None, root: Path | None
    ) -> None:
        self._executable_fd = os.open(
            self.executable, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK
        )
        mode = os.fstat(self._executable_fd).st_mode
        if not stat.S_ISREG(mode) or mode & 0o111 == 0:
            raise BenchError(f"UCI executable is not a regular executable file: {self.executable}")
        descriptor = _hash_descriptor(self._executable_fd)
        if expected_sha256 is not None and descriptor["sha256"] != expected_sha256:
            raise BenchError(
                "UCI executable descriptor SHA256 does not match the supplied identity: "
                f"actual={descriptor['sha256']} supplied={expected_sha256}"
            )
        self._descriptor_before = descriptor
        self._executable_kind = (
            "script" if os.pread(self._executable_fd, 2, 0) == b"#!" else "elf"
        )
        identity: dict[str, Any] = {
            "verified": False,
            "executable": str(self.executable),
            "executable_sha256": descriptor["sha256"],
            "executable_kind": self._executable_kind,
            "descriptor_device": descriptor["device"],
            "descriptor_inode": descriptor["inode"],
        }
        if root is not None:
            manifest_path = root / "scripts/bench_compare/acceptance-v1.json"
            try:
                manifest, manifest_sha = load_acceptance_manifest(
                    manifest_path, expected_sha256=ACCEPTANCE_MANIFEST_SHA256
                )
            except AcceptanceManifestError as error:
                raise BenchError(str(error)) from error
            accepted = manifest["accepted_base"]
            hash_matches = descriptor["sha256"] == accepted["binary_sha256"]
            verified = hash_matches and self._executable_kind == "elf"
            reason = (
                "exact pinned accepted-base ELF descriptor; byte-identical control only"
                if verified
                else (
                    "accepted-hash non-ELF descriptor is not exemption-eligible"
                    if hash_matches
                    else "descriptor is not the pinned accepted base; exemption disabled"
                )
            )
            identity.update({
                "verified": verified,
                "reason": reason,
                "scope": "accepted-base executed-descriptor identity only; no candidate inheritance",
                "root": str(root.resolve()),
                "manifest_path": str(manifest_path.absolute()),
                "manifest_sha256": manifest_sha,
                "expected_manifest_sha256": ACCEPTANCE_MANIFEST_SHA256,
                "accepted_binary_sha256": accepted["binary_sha256"],
                "engine_source_sha256": accepted["engine_source_sha256"],
            })
        self.root_draw_identity = identity

    def _verify_process_identity(self) -> dict[str, Any]:
        if self._descriptor_before is None or self._executable_fd < 0:
            raise BenchError("executable descriptor identity is unavailable")
        process = getattr(self, "process", None)
        if process is None or process.poll() is not None:
            raise BenchError("UCI process exited before executed-identity verification")
        descriptor_now = _hash_descriptor(self._executable_fd)
        if not _same_file(descriptor_now, self._descriptor_before):
            raise BenchError("parent executable descriptor changed during UCI capture")
        child_descriptor_fd = os.open(
            f"/proc/{process.pid}/fd/{self._executable_fd}", _PROC_OPEN_FLAGS
        )
        try:
            child_descriptor = _hash_descriptor(child_descriptor_fd)
        finally:
            os.close(child_descriptor_fd)
        if not _same_file(child_descriptor, self._descriptor_before):
            raise BenchError("spawned process descriptor does not match the verified executable")
        process_exe_fd = os.open(f"/proc/{process.pid}/exe", _PROC_OPEN_FLAGS)
        try:
            process_exe = _hash_descriptor(process_exe_fd)
        finally:
            os.close(process_exe_fd)
        if self._executable_kind == "elf" and not _same_file(
            process_exe, self._descriptor_before
        ):
            raise BenchError("spawned ELF /proc/exe does not match the verified executable")
        if (
            self._executable_kind == "elf"
            and self._process_before is not None
            and not _same_file(process_exe, self._process_before["proc_exe"])
        ):
            raise BenchError("spawned ELF executable changed during UCI capture")
        # A shebang may legitimately transition /usr/bin/env -> python after
        # Popen returns. Its inherited script descriptor is still compared on
        # every call; scripts are never eligible for the accepted-ELF exemption.
        return {
            "pid": process.pid,
            "executable_kind": self._executable_kind,
            "child_descriptor": child_descriptor,
            "proc_exe": process_exe,
            "parent_descriptor_revalidated": descriptor_now,
        }

    def _record(self, direction: str, text: str) -> None:
        self._transcript.write(f"{direction} {text}\n")
        self._transcript.flush()

    def send(self, line: str, timeout_seconds: float = _IO_TIMEOUT_SECONDS) -> None:
        if self._closed:
            raise BenchError("UCI connection is closed")
        if type(line) is not str:
            raise BenchError("UCI commands must use exact built-in str, not subclasses")
        self._record(">", line)
        data = line.encode("utf-8") + b"\n"
        deadline = time.monotonic() + timeout_seconds
        view = memoryview(data)
        while view:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise BenchError(f"timed out writing UCI input to {self.executable}")
            try:
                _, writable, _ = select.select([], [self._stdin], [], remaining)
                if not writable:
                    raise BenchError(f"timed out writing UCI input to {self.executable}")
                written = os.write(self._stdin.fileno(), view)
                view = view[written:]
            except BlockingIOError:
                continue
            except (BrokenPipeError, OSError) as error:
                raise BenchError(
                    f"UCI engine {self.executable} stopped accepting input: {error}"
                ) from error

    def read_line(self, timeout_seconds: float) -> str:
        deadline = time.monotonic() + timeout_seconds
        while True:
            newline = self._buffer.find(b"\n")
            if newline >= 0:
                raw = bytes(self._buffer[:newline])
                del self._buffer[: newline + 1]
                try:
                    line = raw.rstrip(b"\r").decode("utf-8", errors="strict")
                except UnicodeDecodeError as error:
                    raise BenchError(f"non-UTF-8 UCI output from {self.executable}") from error
                self._record("<", line)
                return line
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise BenchError(f"timed out waiting for UCI output from {self.executable}")
            ready, _, _ = select.select([self._stdout], [], [], remaining)
            if not ready:
                raise BenchError(f"timed out waiting for UCI output from {self.executable}")
            chunk = os.read(self._stdout.fileno(), 65_536)
            if not chunk:
                raise BenchError(
                    f"UCI engine {self.executable} closed output; "
                    f"stderr={self.stderr_path.read_text(errors='replace')!r}"
                )
            self._buffer.extend(chunk)

    def read_until(self, terminal: str, timeout_seconds: float) -> list[str]:
        deadline = time.monotonic() + timeout_seconds
        lines: list[str] = []
        while True:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise BenchError(f"timed out waiting for {terminal!r} from {self.executable}")
            line = self.read_line(remaining)
            if not line:
                continue
            lines.append(line)
            if line == terminal or line.startswith(terminal + " "):
                return lines

    def handshake(self, timeout_seconds: float) -> list[str]:
        lines: list[str] = []
        self.send("uci", timeout_seconds)
        lines.extend(self.read_until("uciok", timeout_seconds))
        self.send("setoption name Hash value 16", timeout_seconds)
        self.send("setoption name Threads value 1", timeout_seconds)
        self.send("isready", timeout_seconds)
        lines.extend(self.read_until("readyok", timeout_seconds))
        return lines

    def run_position(
        self,
        index: int,
        fen: str,
        go_command: str,
        timeout_seconds: float,
    ) -> PositionResult:
        if type(index) is not int or type(fen) is not str or type(go_command) is not str:
            raise BenchError(
                "UCI position index/FEN/command must use exact built-in int/str types"
            )
        clear_started = time.perf_counter_ns()
        clear_deadline = time.monotonic() + timeout_seconds
        self.send("ucinewgame", timeout_seconds)
        self.send("isready", max(0.001, clear_deadline - time.monotonic()))
        self.read_until("readyok", max(0.001, clear_deadline - time.monotonic()))
        clear_wall_ns = time.perf_counter_ns() - clear_started

        search_started = time.perf_counter_ns()
        deadline = time.monotonic() + timeout_seconds
        self.send(f"position fen {fen}", max(0.001, deadline - time.monotonic()))
        self.send(go_command, max(0.001, deadline - time.monotonic()))
        reports: list[InfoReport] = []
        raw_lines: list[str] = []
        bestmove: str | None = None
        while bestmove is None:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise BenchError(f"timed out during {go_command!r} at FEN index {index}")
            line = self.read_line(remaining)
            if not line:
                continue
            raw_lines.append(line)
            if line.startswith("info depth "):
                reports.append(parse_info_line(line))
            elif line.startswith("bestmove "):
                bestmove = parse_bestmove_line(line)
            elif line.startswith("info string error"):
                raise BenchError(f"UCI position error at index {index}: {line}")
        search_wall_ns = time.perf_counter_ns() - search_started
        if not reports:
            raise BenchError(f"missing completed UCI iteration at FEN index {index}")
        if bestmove == "0000":
            raise BenchError(f"unexpected null bestmove at bench FEN index {index}")
        return PositionResult(
            index=index,
            fen=fen,
            reports=tuple(reports),
            bestmove=bestmove,
            clear_wall_ns=clear_wall_ns,
            search_wall_ns=search_wall_ns,
            raw_lines=tuple(raw_lines),
            commanded_go=go_command,
        )

    def _terminate_and_reap(self) -> None:
        reap_killed(self.process)

    def close(self) -> dict[str, Any]:
        if self._closed:
            return self.run_evidence
        failure: BaseException | None = None
        returncode: int | None = None
        try:
            self._process_after = self._verify_process_identity()
            self.send("quit", _IO_TIMEOUT_SECONDS)
            self._stdin.close()
            returncode = self.process.wait(timeout=EXIT_TIMEOUT_SECONDS)
            # Normal quit is not proof that the whole process group exited.
            self._terminate_and_reap()
            descriptor_after = _hash_descriptor(self._executable_fd)
            if self._descriptor_before is None or not _same_file(
                descriptor_after, self._descriptor_before
            ):
                raise BenchError("executable descriptor changed after UCI capture")
            self._descriptor_after = descriptor_after
        except BaseException as error:
            failure = error
            try:
                self._terminate_and_reap()
            except BaseException as cleanup_error:
                failure = BenchError(f"{error}; cleanup also failed: {cleanup_error}")
        try:
            self._finish_files()
        except BaseException as error:
            if failure is None:
                failure = error
        if failure is not None:
            if isinstance(failure, BenchError):
                raise failure
            raise BenchError(f"UCI close failed for {self.executable}: {failure}") from failure
        if returncode != 0:
            raise BenchError(f"UCI engine {self.executable} exited {returncode} after quit")
        self.run_evidence = {
            "executed_identity_verified": True,
            "descriptor_before": deepcopy(self._descriptor_before),
            "descriptor_after": deepcopy(self._descriptor_after),
            "process_before": deepcopy(self._process_before),
            "process_after": deepcopy(self._process_after),
        }
        self.root_draw_identity = deepcopy(self.root_draw_identity)
        self.root_draw_identity["executed_identity_verified"] = True
        self.root_draw_identity["executed_run_evidence"] = deepcopy(self.run_evidence)
        return self.run_evidence

    def abort(self) -> None:
        if self._closed:
            return
        failure: BaseException | None = None
        try:
            self._terminate_and_reap()
        except BaseException as error:
            failure = error
        try:
            self._finish_files()
        except BaseException as error:
            if failure is None:
                failure = error
        if failure is not None:
            raise BenchError(f"UCI abort failed for {self.executable}: {failure}") from failure

    def _finish_files(self) -> None:
        if self._closed:
            return
        self._record("END", f"returncode={self.process.poll()}")
        self._closed = True
        errors: list[BaseException] = []
        for handle in (self._stdin, self._stdout, self._transcript, self._stderr):
            try:
                if not handle.closed:
                    handle.close()
            except BaseException as error:
                errors.append(error)
        try:
            self._close_executable_descriptor()
        except BaseException as error:
            errors.append(error)
        if errors:
            raise BenchError(f"failed closing UCI files for {self.executable}: {errors}")


@dataclass(frozen=True)
class WorkloadResult:
    executable: Path
    executable_sha256: str
    positions: tuple[PositionResult, ...]
    handshake_lines: tuple[str, ...]
    wall_ns: int
    transcript_path: Path
    stderr_path: Path
    report: dict[str, Any]

    def to_dict(self, include_raw: bool = True) -> dict[str, Any]:
        """Serialize runner-produced evidence; never classify caller objects here."""
        result = deepcopy(self.report)
        if not include_raw:
            result.pop("raw_positions", None)
            result.pop("canonical_positions", None)
        return result


def _indexed_fens(fens: Iterable[str | tuple[int, str]]) -> list[tuple[int, str]]:
    indexed: list[tuple[int, str]] = []
    for default_index, item in enumerate(fens):
        if type(item) is str:
            index, fen = default_index, item
        elif type(item) is tuple:
            try:
                index, fen = item
            except (TypeError, ValueError) as error:
                raise BenchError(f"invalid indexed FEN entry: {item!r}") from error
        else:
            raise BenchError(
                "FEN entries must be exact built-in str or tuple[int, str], not subclasses"
            )
        if type(index) is not int or index < 0 or type(fen) is not str:
            raise BenchError(f"invalid exact-built-in FEN index/text: {index!r} {fen!r}")
        indexed.append((index, fen))
    indices = [index for index, _fen in indexed]
    if len(set(indices)) != len(indices):
        raise BenchError(f"duplicate FEN indices: {indices}")
    return indexed


def run_uci_workload(
    executable: Path,
    executable_sha256: str,
    fens: Iterable[str | tuple[int, str]],
    go_for_index: Callable[[int], str],
    timeout_seconds: float,
    transcript_path: Path,
    stderr_path: Path,
    root: Path | None = None,
) -> WorkloadResult:
    indexed = _indexed_fens(fens)
    connection = UciConnection(
        executable,
        transcript_path,
        stderr_path,
        expected_sha256=executable_sha256,
        root=root,
    )
    started = time.perf_counter_ns()
    try:
        handshake = connection.handshake(timeout_seconds)
        positions = [
            connection.run_position(index, fen, go_for_index(index), timeout_seconds)
            for index, fen in indexed
        ]
        run_evidence = connection.close()
    except BaseException as error:
        try:
            connection.abort()
        except BaseException as cleanup_error:
            raise BenchError(f"{error}; UCI cleanup also failed: {cleanup_error}") from error
        raise
    wall_ns = time.perf_counter_ns() - started

    # This canonical list is the sole input to both the workload digest and the
    # pure root-draw classifier. No caller object or proxy method is consulted.
    canonical = [position.canonical() for position in positions]
    workload_digest = _canonical_digest(canonical)
    identity = deepcopy(connection.root_draw_identity)
    identity["workload_positions_sha256"] = workload_digest
    identity["classification_payload"] = "exact canonical list hashed above"
    def classify_canonical() -> dict[int, str]:
        """Runner-local final classification; no module-level exemption API exists."""
        classified: dict[int, str] = {}
        for item in canonical:
            reports = item["reports"]
            if len(reports) != 1 or not _root_draw_report_signature(reports[0]):
                continue
            if not _exact_engine_depth_command(item["commanded_go"]):
                continue
            sparse = _independent_sparse_board(item["fen"])
            if sparse is None:
                continue
            board, side = sparse
            bestmove = item["bestmove"]
            if tuple(reports[0]["pv"]) != (bestmove,) or not _legal_sparse_move(
                board, side, bestmove
            ):
                continue
            classified[item["index"]] = ROOT_DRAW_REASON
        return classified

    try:
        exemptions = (
            classify_canonical()
            if identity["verified"] and run_evidence["executed_identity_verified"]
            else {}
        )
    except RootDrawEvidenceError as error:
        raise BenchError(str(error)) from error

    def build_report() -> dict[str, Any]:
        semantics = [deepcopy(item["semantic"]) for item in canonical]
        timings = [deepcopy(item["timing"]) for item in canonical]
        raw_positions = [deepcopy(item["raw"]) for item in canonical]
        clear = sum(item["clear_wall_ns"] for item in canonical)
        external_search = sum(item["search_wall_ns"] for item in canonical)
        unfiltered_reported = sum(
            item["reports"][-1]["time_ms"] * 1_000_000
            for item in canonical
            if item["reports"]
        )
        reported_search = sum(
            item["reports"][-1]["time_ms"] * 1_000_000
            for item in canonical
            if item["reports"] and item["index"] not in exemptions
        )
        zero_time: list[int] = []
        nonpositive_nodes: list[int] = []
        implausible: list[dict[str, Any]] = []
        residuals: dict[str, int] = {}
        included: list[int] = []
        nodes = 0
        primary_nodes = 0
        for item in canonical:
            if not item["reports"]:
                implausible.append({"index": item["index"], "reason": "missing final report"})
                continue
            final = item["reports"][-1]
            nodes += final["nodes"]
            if item["index"] not in exemptions:
                primary_nodes += final["nodes"]
            reported_ns = final["time_ms"] * 1_000_000
            residual_ns = item["search_wall_ns"] - reported_ns
            residuals[str(item["index"])] = residual_ns
            if item["index"] not in exemptions:
                included.append(item["index"])
                if final["time_ms"] <= 0:
                    zero_time.append(item["index"])
                if final["nodes"] <= 0:
                    nonpositive_nodes.append(item["index"])
            if item["search_wall_ns"] <= 0 or residual_ns < -1_000_000:
                implausible.append({
                    "index": item["index"],
                    "reason": "nonpositive external time or residual below -1ms",
                    "external_search_wall_ns": item["search_wall_ns"],
                    "reported_final_time_ms": final["time_ms"],
                    "residual_ns": residual_ns,
                })
        if not canonical:
            status = "INCONCLUSIVE_NO_POSITIONS"
        elif zero_time:
            status = "INCONCLUSIVE_ZERO_TIME"
        elif nonpositive_nodes:
            status = "INCONCLUSIVE_NONPOSITIVE_NODES"
        elif implausible:
            status = "INCONCLUSIVE_IMPLAUSIBLE_TIME"
        elif not included:
            status = "INCONCLUSIVE_NO_SEARCHED_POSITIONS"
        else:
            status = "OK"
        validity: dict[str, Any] = {
            "status": status,
            "zero_time_indices": zero_time,
            "nonpositive_node_indices": nonpositive_nodes,
            "implausible_positions": implausible,
            "external_minus_reported_ns_by_index": residuals,
            "rounding_tolerance_ns": 1_000_000,
            "nps_included_indices": included,
            "nps_excluded_root_draw_indices": sorted(exemptions),
            "nps_exemptions": {
                str(index): reason for index, reason in sorted(exemptions.items())
            },
            "root_draw_identity": deepcopy(identity),
            "rule": "Only canonical insufficient-material depth-zero reports captured from the verified accepted-base executed descriptor are excluded; manual/public/unaccepted contexts retain original validity gates.",
        }
        timing = {
            "clear_wall_ns": clear,
            "external_search_wall_ns": external_search,
            "reported_search_ns": reported_search,
            "unfiltered_reported_search_ns": unfiltered_reported,
            "ipc_parse_and_rounding_ns": external_search - reported_search,
            "nps_excluded_root_draw_indices": sorted(exemptions),
            "root_draw_identity": deepcopy(identity),
        }
        primary_valid = status == "OK" and reported_search > 0 and primary_nodes > 0
        return {
            "executable": str(executable),
            "executable_sha256": executable_sha256,
            "root_draw_identity": deepcopy(identity),
            "executed_run_evidence": deepcopy(run_evidence),
            "wall_ns": wall_ns,
            "nodes": nodes,
            "primary_nodes": primary_nodes,
            "primary_nps_included_indices": included,
            "primary_nps_excluded_root_draw_indices": sorted(exemptions),
            "primary_nps_exemptions": {
                str(index): reason for index, reason in sorted(exemptions.items())
            },
            "semantic_sha256": _canonical_digest(semantics),
            "search_only_nps": (
                primary_nodes * 1_000_000_000 / reported_search
                if primary_valid
                else None
            ),
            "search_only_nps_status": status,
            "timing_validity": validity,
            "external_search_nps": (
                nodes * 1_000_000_000 / external_search if external_search > 0 else None
            ),
            "end_to_end_nps": nodes * 1_000_000_000 / wall_ns if wall_ns > 0 else None,
            "other_end_to_end_ns": wall_ns - clear - external_search,
            "timing": timing,
            "handshake_lines": list(handshake),
            "transcript_path": str(transcript_path),
            "stderr_path": str(stderr_path),
            "positions": timings,
            "semantics": semantics,
            "raw_positions": raw_positions,
            "canonical_positions": deepcopy(canonical),
        }

    return WorkloadResult(
        executable=executable,
        executable_sha256=executable_sha256,
        positions=tuple(positions),
        handshake_lines=tuple(handshake),
        wall_ns=wall_ns,
        transcript_path=transcript_path,
        stderr_path=stderr_path,
        report=build_report(),
    )

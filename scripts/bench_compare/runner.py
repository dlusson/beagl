"""Bounded process and UCI runners for benchmark comparisons."""

from __future__ import annotations

from dataclasses import dataclass
import os
from pathlib import Path
import select
import subprocess
import time
from typing import Any, Callable, Iterable

from .process import EXIT_TIMEOUT_SECONDS, reap_killed
from .core import (
    BenchError,
    InfoReport,
    PositionResult,
    parse_bestmove_line,
    parse_info_line,
    semantic_digest,
    timing_validity,
    workload_nodes,
    workload_timing,
)


_IO_TIMEOUT_SECONDS = 2.0


class UciConnection:
    """A binary, unbuffered UCI connection with deadlines and live transcript."""

    def __init__(self, executable: Path, transcript_path: Path, stderr_path: Path):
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
        try:
            self.process = subprocess.Popen(
                [str(executable)],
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
            self._record("START", str(executable))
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
            self._closed = True
            raise BenchError(
                f"UCI initialization failed for {executable}: {error}; "
                f"cleanup errors={cleanup_errors}"
            ) from error

    def _record(self, direction: str, text: str) -> None:
        self._transcript.write(f"{direction} {text}\n")
        self._transcript.flush()

    def send(self, line: str, timeout_seconds: float = _IO_TIMEOUT_SECONDS) -> None:
        if self._closed:
            raise BenchError("UCI connection is closed")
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

    def close(self) -> None:
        if self._closed:
            return
        failure: BaseException | None = None
        returncode: int | None = None
        try:
            self.send("quit", _IO_TIMEOUT_SECONDS)
            self._stdin.close()
            returncode = self.process.wait(timeout=EXIT_TIMEOUT_SECONDS)
            # Normal quit is not proof that the whole process group exited.
            # Kill/reap residual grandchildren even when all UCI pipes close.
            self._terminate_and_reap()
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

    def to_dict(self, include_raw: bool = True) -> dict[str, Any]:
        timing = workload_timing(self.positions)
        validity = timing_validity(self.positions)
        nodes = workload_nodes(self.positions)
        derived_reported_ns = timing["reported_search_ns"]
        external_search_ns = timing["external_search_wall_ns"]
        other_ns = self.wall_ns - timing["clear_wall_ns"] - external_search_ns
        primary_valid = validity["status"] == "OK" and derived_reported_ns > 0
        result: dict[str, Any] = {
            "executable": str(self.executable),
            "executable_sha256": self.executable_sha256,
            "wall_ns": self.wall_ns,
            "nodes": nodes,
            "semantic_sha256": semantic_digest(self.positions),
            "search_only_nps": (
                nodes * 1_000_000_000 / derived_reported_ns if primary_valid else None
            ),
            "search_only_nps_status": validity["status"],
            "timing_validity": validity,
            "external_search_nps": (
                nodes * 1_000_000_000 / external_search_ns if external_search_ns > 0 else None
            ),
            "end_to_end_nps": nodes * 1_000_000_000 / self.wall_ns if self.wall_ns > 0 else None,
            "other_end_to_end_ns": other_ns,
            "timing": timing,
            "handshake_lines": list(self.handshake_lines),
            "transcript_path": str(self.transcript_path),
            "stderr_path": str(self.stderr_path),
            "positions": [position.timing() for position in self.positions],
            "semantics": [position.semantic() for position in self.positions],
        }
        if include_raw:
            result["raw_positions"] = [position.raw() for position in self.positions]
        return result


def _indexed_fens(fens: Iterable[str | tuple[int, str]]) -> list[tuple[int, str]]:
    indexed: list[tuple[int, str]] = []
    for default_index, item in enumerate(fens):
        if isinstance(item, str):
            index, fen = default_index, item
        else:
            try:
                index, fen = item
            except (TypeError, ValueError) as error:
                raise BenchError(f"invalid indexed FEN entry: {item!r}") from error
        if not isinstance(index, int) or isinstance(index, bool) or index < 0:
            raise BenchError(f"invalid FEN index: {index!r}")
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
) -> WorkloadResult:
    indexed = _indexed_fens(fens)
    started = time.perf_counter_ns()
    connection = UciConnection(executable, transcript_path, stderr_path)
    try:
        handshake = connection.handshake(timeout_seconds)
        positions = [
            connection.run_position(index, fen, go_for_index(index), timeout_seconds)
            for index, fen in indexed
        ]
        connection.close()
    except BaseException as error:
        try:
            connection.abort()
        except BaseException as cleanup_error:
            raise BenchError(f"{error}; UCI cleanup also failed: {cleanup_error}") from error
        raise
    wall_ns = time.perf_counter_ns() - started
    return WorkloadResult(
        executable=executable,
        executable_sha256=executable_sha256,
        positions=tuple(positions),
        handshake_lines=tuple(handshake),
        wall_ns=wall_ns,
        transcript_path=transcript_path,
        stderr_path=stderr_path,
    )

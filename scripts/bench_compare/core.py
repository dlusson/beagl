"""Strict parsing and semantic comparison for Beagl benchmark tooling."""

from __future__ import annotations

from dataclasses import dataclass
import hashlib
import json
import os
from pathlib import Path
import re
import stat
from typing import Any, Iterable
import uuid

class BenchError(RuntimeError):
    """An input, process, parse, identity, or parity failure."""


class InconclusiveMeasurement(BenchError):
    """A measurement-validity failure that must never become a speed claim."""


_OFFICIAL_RE = re.compile(r"([1-9][0-9]*) nodes ([1-9][0-9]*) nps")
_INFO_RE = re.compile(
    r"info depth ([0-9]+) seldepth ([0-9]+) score (cp|mate) (-?[0-9]+) "
    r"nodes ([0-9]+) time ([0-9]+) nps ([0-9]+)(?: pv (.*))?"
)
_BESTMOVE_RE = re.compile(r"bestmove ([a-h][1-8][a-h][1-8][nbrq]?|0000)")
_RUST_STRING_RE = re.compile(r'"([^"\\]*(?:\\.[^"\\]*)*)"')


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def write_json(path: Path, value: Any) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value, indent=2, sort_keys=True) + "\n")


def _directory_identity(value: os.stat_result) -> tuple[int, int]:
    return value.st_dev, value.st_ino


def _cleanup_detail(errors: list[BaseException]) -> str:
    return "; ".join(f"{type(error).__name__}: {error}" for error in errors)


def _cleanup_aggregate(primary: BaseException, errors: list[BaseException]) -> BenchError:
    return BenchError(
        f"primary {type(primary).__name__}: {primary}; "
        f"cleanup failures: {_cleanup_detail(errors)}"
    )


def open_directory_nofollow(path: Path, *, create: bool = False) -> int:
    """Open every absolute directory component without following symlinks."""
    absolute = Path(os.path.abspath(path))
    fd = os.open(absolute.anchor, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    retired_fd = -1
    try:
        for part in absolute.parts[1:]:
            try:
                next_fd = os.open(
                    part, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=fd
                )
            except FileNotFoundError:
                if not create:
                    raise
                os.mkdir(part, dir_fd=fd)
                next_fd = os.open(
                    part, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=fd
                )
            previous_fd = fd
            fd = next_fd
            retired_fd = previous_fd
            os.close(previous_fd)
            retired_fd = -1
        return fd
    except BaseException as primary:
        cleanup_errors: list[BaseException] = []
        observed: set[int] = set()
        for descriptor in (fd, retired_fd):
            if descriptor >= 0 and descriptor not in observed:
                observed.add(descriptor)
                try:
                    os.close(descriptor)
                except BaseException as cleanup:
                    cleanup_errors.append(cleanup)
        if cleanup_errors:
            raise _cleanup_aggregate(primary, cleanup_errors) from primary
        raise


def _cleanup_atomic_write(
    parent_fd: int, fd: int, reopened_parent_fd: int, temporary: str | None
) -> list[BaseException]:
    errors: list[BaseException] = []
    for label, descriptor in (
        ("temporary file", fd),
        ("reopened parent", reopened_parent_fd),
    ):
        if descriptor >= 0:
            try:
                os.close(descriptor)
            except BaseException as error:
                errors.append(BenchError(f"could not close {label}: {error}"))
    if temporary is not None:
        try:
            os.unlink(temporary, dir_fd=parent_fd)
        except FileNotFoundError:
            pass
        except BaseException as error:
            errors.append(BenchError(f"could not unlink temporary file: {error}"))
    try:
        os.close(parent_fd)
    except BaseException as error:
        errors.append(BenchError(f"could not close parent: {error}"))
    return errors


def write_bytes_nofollow(path: Path, data: bytes) -> None:
    """Atomically replace path with a regular file, never following destination links."""
    path = Path(os.path.abspath(path))
    parent_fd = open_directory_nofollow(path.parent, create=True)
    temporary = f".{path.name}.{uuid.uuid4().hex}.tmp"
    fd = reopened_parent_fd = -1
    replace_attempted = False
    try:
        parent_before = os.fstat(parent_fd)
        fd = os.open(
            temporary,
            os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW,
            0o600,
            dir_fd=parent_fd,
        )
        view = memoryview(data)
        while view:
            written = os.write(fd, view)
            if written <= 0:
                raise OSError(f"short atomic write for {path}")
            view = view[written:]
        os.fsync(fd)
        os.close(fd)
        fd = -1
        # Once replacement is attempted, its result can be ambiguous. Never
        # unlink the source pathname afterward: a new entrant may own it.
        replace_attempted = True
        os.replace(
            temporary, path.name, src_dir_fd=parent_fd, dst_dir_fd=parent_fd
        )
        mode = os.stat(path.name, dir_fd=parent_fd, follow_symlinks=False).st_mode
        if not stat.S_ISREG(mode):
            raise BenchError(f"atomic destination is not regular: {path}")
        # The dirfd remains stable if its absolute parent is renamed. Reopen
        # the absolute parent and compare identity before reporting success.
        reopened_parent_fd = open_directory_nofollow(path.parent)
        if _directory_identity(parent_before) != _directory_identity(
            os.fstat(reopened_parent_fd)
        ):
            raise BenchError(f"atomic-write parent changed during replacement: {path}")
        os.close(reopened_parent_fd)
        reopened_parent_fd = -1
    except BaseException as primary:
        cleanup_errors = _cleanup_atomic_write(
            parent_fd, fd, reopened_parent_fd, None if replace_attempted else temporary
        )
        if cleanup_errors:
            raise _cleanup_aggregate(primary, cleanup_errors) from primary
        raise
    else:
        cleanup_errors = _cleanup_atomic_write(
            parent_fd, fd, reopened_parent_fd, None if replace_attempted else temporary
        )
        if cleanup_errors:
            raise BenchError(
                f"atomic-write cleanup failures: {_cleanup_detail(cleanup_errors)}"
            )


def write_json_nofollow(path: Path, value: Any) -> None:
    write_bytes_nofollow(
        path, (json.dumps(value, indent=2, sort_keys=True) + "\n").encode()
    )


@dataclass(frozen=True)
class OfficialOutput:
    nodes: int
    nps: int
    raw: str


def parse_official_output(text: str) -> OfficialOutput:
    lines = text.splitlines()
    if len(lines) != 1:
        raise BenchError(f"official bench must emit exactly one line, got {len(lines)}")
    match = _OFFICIAL_RE.fullmatch(lines[0].strip())
    if match is None:
        raise BenchError(f"malformed official bench output: {lines[0]!r}")
    return OfficialOutput(int(match.group(1)), int(match.group(2)), text)


@dataclass(frozen=True)
class InfoReport:
    depth: int
    seldepth: int
    score_kind: str
    score_value: int
    nodes: int
    time_ms: int
    nps: int
    pv: tuple[str, ...]
    raw: str

    def __post_init__(self) -> None:
        integer_fields = ("depth", "seldepth", "score_value", "nodes", "time_ms", "nps")
        if any(type(getattr(self, field)) is not int for field in integer_fields):
            raise BenchError("InfoReport integer fields must use exact built-in int")
        if type(self.score_kind) is not str or type(self.raw) is not str:
            raise BenchError("InfoReport text fields must use exact built-in str")
        if type(self.pv) is not tuple or any(type(move) is not str for move in self.pv):
            raise BenchError("InfoReport PV must be a tuple of exact built-in str")

    def semantic(self) -> dict[str, Any]:
        return {
            "depth": self.depth,
            "seldepth": self.seldepth,
            "score": [self.score_kind, self.score_value],
            "nodes": self.nodes,
            "pv": list(self.pv),
        }


def parse_info_line(line: str) -> InfoReport:
    match = _INFO_RE.fullmatch(line)
    if match is None:
        raise BenchError(f"malformed UCI info line: {line!r}")
    pv_text = match.group(8)
    pv = tuple(pv_text.split()) if pv_text else ()
    if any(not re.fullmatch(r"[a-h][1-8][a-h][1-8][nbrq]?", move) for move in pv):
        raise BenchError(f"malformed PV in UCI info line: {line!r}")
    return InfoReport(
        depth=int(match.group(1)),
        seldepth=int(match.group(2)),
        score_kind=match.group(3),
        score_value=int(match.group(4)),
        nodes=int(match.group(5)),
        time_ms=int(match.group(6)),
        nps=int(match.group(7)),
        pv=pv,
        raw=line,
    )


def parse_bestmove_line(line: str) -> str:
    match = _BESTMOVE_RE.fullmatch(line)
    if match is None:
        raise BenchError(f"malformed UCI bestmove line: {line!r}")
    return match.group(1)


@dataclass(frozen=True)
class PositionResult:
    index: int
    fen: str
    reports: tuple[InfoReport, ...]
    bestmove: str
    clear_wall_ns: int
    search_wall_ns: int
    raw_lines: tuple[str, ...]
    commanded_go: str

    def __post_init__(self) -> None:
        if type(self.index) is not int:
            raise BenchError("PositionResult index must use exact built-in int")
        if any(
            type(getattr(self, field)) is not int
            for field in ("clear_wall_ns", "search_wall_ns")
        ):
            raise BenchError("PositionResult wall times must use exact built-in int")
        if any(
            type(getattr(self, field)) is not str
            for field in ("fen", "bestmove", "commanded_go")
        ):
            raise BenchError("PositionResult text fields must use exact built-in str")
        if type(self.reports) is not tuple or any(
            type(report) is not InfoReport for report in self.reports
        ):
            raise BenchError("PositionResult reports must be a tuple of exact InfoReport")
        if type(self.raw_lines) is not tuple or any(
            type(line) is not str for line in self.raw_lines
        ):
            raise BenchError("PositionResult raw lines must be a tuple of exact built-in str")

    def semantic(self) -> dict[str, Any]:
        return {
            "index": self.index,
            "fen": self.fen,
            "reports": [report.semantic() for report in self.reports],
            "bestmove": self.bestmove,
        }

    def timing(self) -> dict[str, Any]:
        final = self.reports[-1] if self.reports else None
        return {
            "index": self.index,
            "clear_wall_ns": self.clear_wall_ns,
            "search_wall_ns": self.search_wall_ns,
            "reported_final_time_ms": final.time_ms if final else None,
            "reported_final_nodes": final.nodes if final else None,
            "commanded_go": self.commanded_go,
        }

    def raw(self) -> dict[str, Any]:
        return {
            "index": self.index,
            "fen": self.fen,
            "commanded_go": self.commanded_go,
            "clear_wall_ns": self.clear_wall_ns,
            "search_wall_ns": self.search_wall_ns,
            "lines": list(self.raw_lines),
        }

    def canonical(self) -> dict[str, Any]:
        """Return the single direct-attribute payload used for digest/classification."""
        reports = [
            {
                "depth": report.depth,
                "seldepth": report.seldepth,
                "score_kind": report.score_kind,
                "score_value": report.score_value,
                "nodes": report.nodes,
                "time_ms": report.time_ms,
                "nps": report.nps,
                "pv": list(report.pv),
                "raw": report.raw,
            }
            for report in self.reports
        ]
        final = reports[-1] if reports else None
        semantic = {
            "index": self.index,
            "fen": self.fen,
            "reports": [
                {
                    "depth": report["depth"],
                    "seldepth": report["seldepth"],
                    "score": [report["score_kind"], report["score_value"]],
                    "nodes": report["nodes"],
                    "pv": list(report["pv"]),
                }
                for report in reports
            ],
            "bestmove": self.bestmove,
        }
        timing = {
            "index": self.index,
            "clear_wall_ns": self.clear_wall_ns,
            "search_wall_ns": self.search_wall_ns,
            "reported_final_time_ms": final["time_ms"] if final else None,
            "reported_final_nodes": final["nodes"] if final else None,
            "commanded_go": self.commanded_go,
        }
        raw = {
            "index": self.index,
            "fen": self.fen,
            "commanded_go": self.commanded_go,
            "clear_wall_ns": self.clear_wall_ns,
            "search_wall_ns": self.search_wall_ns,
            "lines": list(self.raw_lines),
        }
        return {
            "index": self.index,
            "fen": self.fen,
            "commanded_go": self.commanded_go,
            "bestmove": self.bestmove,
            "clear_wall_ns": self.clear_wall_ns,
            "search_wall_ns": self.search_wall_ns,
            "raw_lines": list(self.raw_lines),
            "reports": reports,
            "semantic": semantic,
            "timing": timing,
            "raw": raw,
        }


def compare_position_results(
    base: Iterable[PositionResult], candidate: Iterable[PositionResult]
) -> list[dict[str, Any]]:
    base_list = list(base)
    candidate_list = list(candidate)
    mismatches: list[dict[str, Any]] = []
    if len(base_list) != len(candidate_list):
        return [{
            "kind": "position_count",
            "base": len(base_list),
            "candidate": len(candidate_list),
        }]
    for position_number, (left, right) in enumerate(zip(base_list, candidate_list)):
        if left.fen != right.fen or left.index != right.index:
            mismatches.append({
                "kind": "position_identity",
                "index": position_number,
                "base": [left.index, left.fen],
                "candidate": [right.index, right.fen],
            })
            continue
        index = left.index
        if left.bestmove != right.bestmove:
            mismatches.append({
                "kind": "bestmove",
                "index": index,
                "fen": left.fen,
                "base": left.bestmove,
                "candidate": right.bestmove,
            })
        if len(left.reports) != len(right.reports):
            mismatches.append({
                "kind": "iteration_count",
                "index": index,
                "fen": left.fen,
                "base": len(left.reports),
                "candidate": len(right.reports),
            })
        for iteration, (a, b) in enumerate(zip(left.reports, right.reports)):
            if a.semantic() != b.semantic():
                mismatches.append({
                    "kind": "iteration_semantics",
                    "index": index,
                    "iteration": iteration,
                    "fen": left.fen,
                    "base": a.semantic(),
                    "candidate": b.semantic(),
                })
    return mismatches


def semantic_digest(positions: Iterable[PositionResult]) -> str:
    payload = [position.semantic() for position in positions]
    encoded = json.dumps(payload, sort_keys=True, separators=(",", ":")).encode("utf-8")
    return hashlib.sha256(encoded).hexdigest()


def extract_bench_fens(source_text: str) -> list[str]:
    match = re.search(
        r"pub const BENCH_FENS:\s*\[&str;\s*[0-9]+\]\s*=\s*\[(.*?)\];",
        source_text,
        re.S,
    )
    if match is None:
        raise BenchError("could not locate BENCH_FENS in engine bench.rs")
    fens = [json.loads('"' + item + '"') for item in _RUST_STRING_RE.findall(match.group(1))]
    if len(fens) != 40:
        raise BenchError(f"expected 40 bench FENs, found {len(fens)}")
    if len(set(fens)) != len(fens):
        raise BenchError("bench FENs are not unique")
    for fen in fens:
        if len(fen.split()) != 6:
            raise BenchError(f"invalid six-field bench FEN: {fen}")
    return fens


def load_bench_fens(path: Path) -> list[str]:
    return extract_bench_fens(path.read_text())


def workload_nodes(positions: Iterable[PositionResult]) -> int:
    total = 0
    for position in positions:
        if not position.reports:
            raise BenchError(f"missing completed iteration for FEN index {position.index}")
        total += position.reports[-1].nodes
    return total


def workload_timing(positions: Iterable[PositionResult]) -> dict[str, int]:
    items = list(positions)
    clear = sum(item.clear_wall_ns for item in items)
    external_search = sum(item.search_wall_ns for item in items)
    reported_search = sum(
        item.reports[-1].time_ms * 1_000_000 for item in items if item.reports
    )
    return {
        "clear_wall_ns": clear,
        "external_search_wall_ns": external_search,
        "reported_search_ns": reported_search,
        "ipc_parse_and_rounding_ns": external_search - reported_search,
    }


def timing_validity(positions: Iterable[PositionResult]) -> dict[str, Any]:
    """Validate the registered engine-reported search-time metric per position."""
    items = list(positions)
    zero_time: list[int] = []
    nonpositive_nodes: list[int] = []
    implausible: list[dict[str, Any]] = []
    residuals: dict[str, int] = {}
    for item in items:
        if not item.reports:
            implausible.append({"index": item.index, "reason": "missing final report"})
            continue
        final = item.reports[-1]
        reported_ns = final.time_ms * 1_000_000
        residual_ns = item.search_wall_ns - reported_ns
        residuals[str(item.index)] = residual_ns
        if final.time_ms <= 0:
            zero_time.append(item.index)
        if final.nodes <= 0:
            nonpositive_nodes.append(item.index)
        # UCI milliseconds are rounded; allow one millisecond of negative residual,
        # but never accept an externally impossible search interval.
        if item.search_wall_ns <= 0 or residual_ns < -1_000_000:
            implausible.append({
                "index": item.index,
                "reason": "nonpositive external time or residual below -1ms",
                "external_search_wall_ns": item.search_wall_ns,
                "reported_final_time_ms": final.time_ms,
                "residual_ns": residual_ns,
            })
    if not items:
        status = "INCONCLUSIVE_NO_POSITIONS"
    elif zero_time:
        status = "INCONCLUSIVE_ZERO_TIME"
    elif nonpositive_nodes:
        status = "INCONCLUSIVE_NONPOSITIVE_NODES"
    elif implausible:
        status = "INCONCLUSIVE_IMPLAUSIBLE_TIME"
    else:
        status = "OK"
    return {
        "status": status,
        "zero_time_indices": zero_time,
        "nonpositive_node_indices": nonpositive_nodes,
        "implausible_positions": implausible,
        "external_minus_reported_ns_by_index": residuals,
        "rounding_tolerance_ns": 1_000_000,
    }

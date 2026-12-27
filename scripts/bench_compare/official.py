"""Bounded official `engine bench` process runner."""

from __future__ import annotations

from dataclasses import dataclass
from pathlib import Path
import subprocess
import time
from typing import Any

from .core import BenchError, parse_official_output
from .process import drain_killed, reap_killed


@dataclass(frozen=True)
class OfficialSample:
    nodes: int
    nps: int
    wall_ns: int
    derived_reported_ns: int
    external_minus_derived_ns: int
    command: tuple[str, ...]
    returncode: int
    stdout: str
    stderr: str

    def to_dict(self) -> dict[str, Any]:
        return {
            "nodes": self.nodes,
            "nps": self.nps,
            "wall_ns": self.wall_ns,
            "derived_reported_ns": self.derived_reported_ns,
            "external_minus_derived_ns": self.external_minus_derived_ns,
            "command": list(self.command),
            "returncode": self.returncode,
            "stdout": self.stdout,
            "stderr": self.stderr,
        }


def _official_log(
    path: Path | None,
    command: tuple[str, ...],
    returncode: int | None,
    wall_ns: int | None,
    stdout: str,
    stderr: str,
    error: BaseException | None = None,
) -> None:
    if path is None:
        return
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(
        f"command={command}\nreturncode={returncode}\nwall_ns={wall_ns}\n"
        f"error={error}\n--- stdout ---\n{stdout}--- stderr ---\n{stderr}"
    )


def run_official(
    executable: Path,
    depth: int,
    timeout_seconds: float,
    log_path: Path | None = None,
) -> OfficialSample:
    command = (str(executable), "bench", str(depth))
    started = time.perf_counter_ns()
    process: subprocess.Popen[str] | None = None
    try:
        process = subprocess.Popen(
            command,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            start_new_session=True,
        )
        stdout, stderr = process.communicate(timeout=timeout_seconds)
    except subprocess.TimeoutExpired as error:
        assert process is not None
        reap_killed(process)
        stdout, stderr = drain_killed(process)
        wall_ns = time.perf_counter_ns() - started
        _official_log(log_path, command, process.returncode, wall_ns, stdout, stderr, error)
        raise BenchError(f"official bench timed out for {executable}") from error
    except OSError as error:
        if process is not None:
            reap_killed(process)
            stdout, stderr = drain_killed(process)
        else:
            stdout, stderr = "", ""
        wall_ns = time.perf_counter_ns() - started
        _official_log(
            log_path, command, process.returncode if process is not None else None,
            wall_ns, stdout, stderr, error,
        )
        raise BenchError(f"official bench process failed for {executable}: {error}") from error
    except BaseException as error:
        if process is not None:
            reap_killed(process)
            stdout, stderr = drain_killed(process)
        else:
            stdout, stderr = "", ""
        wall_ns = time.perf_counter_ns() - started
        _official_log(
            log_path, command, process.returncode if process is not None else None,
            wall_ns, stdout, stderr, error,
        )
        raise
    # communicate() can return successfully while a grandchild with closed or
    # DEVNULL pipes survives. Clean the group before parsing or returning any
    # apparently valid official sample.
    cleanup_failure: BaseException | None = None
    assert process is not None
    try:
        reap_killed(process)
    except BaseException as error:
        cleanup_failure = error
    wall_ns = time.perf_counter_ns() - started
    _official_log(
        log_path, command, process.returncode, wall_ns, stdout, stderr, cleanup_failure
    )
    if cleanup_failure is not None:
        raise cleanup_failure
    if process.returncode != 0:
        raise BenchError(
            f"official bench exited {process.returncode} for {executable}: "
            f"{stderr.strip() or stdout.strip()}"
        )
    parsed = parse_official_output(stdout)
    derived_reported_ns = int(parsed.nodes * 1_000_000_000 / parsed.nps)
    return OfficialSample(
        nodes=parsed.nodes,
        nps=parsed.nps,
        wall_ns=wall_ns,
        derived_reported_ns=derived_reported_ns,
        external_minus_derived_ns=wall_ns - derived_reported_ns,
        command=command,
        returncode=process.returncode,
        stdout=stdout,
        stderr=stderr,
    )

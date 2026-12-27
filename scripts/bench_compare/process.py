"""Bounded subprocesses in isolated process groups."""

from __future__ import annotations

import os
from pathlib import Path
import signal
import subprocess
from typing import Any

from .core import BenchError


EXIT_TIMEOUT_SECONDS = 2.0


def kill_group(process: subprocess.Popen[Any]) -> None:
    # The leader may have exited while grandchildren still hold the group/pipes.
    try:
        os.killpg(process.pid, signal.SIGKILL)
    except ProcessLookupError:
        return
    except OSError as error:
        try:
            if process.poll() is None:
                process.kill()
        except ProcessLookupError:
            pass
        except OSError as kill_error:
            raise BenchError(f"could not kill process {process.pid}: {kill_error}") from kill_error
        raise BenchError(f"could not kill process group {process.pid}: {error}") from error


def reap_killed(process: subprocess.Popen[Any]) -> None:
    kill_group(process)
    try:
        process.wait(timeout=EXIT_TIMEOUT_SECONDS)
    except subprocess.TimeoutExpired as error:
        raise BenchError(f"process {process.pid} did not reap after SIGKILL") from error


def drain_killed(process: subprocess.Popen[Any]) -> tuple[Any, Any]:
    """Drain pipes after a group kill without an unbounded final wait."""
    try:
        return process.communicate(timeout=EXIT_TIMEOUT_SECONDS)
    except subprocess.TimeoutExpired as error:
        for stream in (process.stdin, process.stdout, process.stderr):
            if stream is not None and not stream.closed:
                stream.close()
        raise BenchError(
            f"pipe drain for process group {process.pid} exceeded "
            f"{EXIT_TIMEOUT_SECONDS}s after SIGKILL"
        ) from error


def run_bounded(
    command: list[str] | tuple[str, ...],
    timeout_seconds: float,
    *,
    env: dict[str, str] | None = None,
    log_path: Path | None = None,
    text: bool = True,
    cwd: Path | None = None,
) -> subprocess.CompletedProcess[Any]:
    """Run a command with a deadline and kill its whole group on timeout."""
    if timeout_seconds <= 0:
        raise BenchError("subprocess timeout must be positive")
    log_handle = None
    try:
        if log_path is not None:
            log_path.parent.mkdir(parents=True, exist_ok=True)
            log_handle = log_path.open("w")
        process = subprocess.Popen(
            command,
            stdin=subprocess.DEVNULL,
            stdout=log_handle if log_handle is not None else subprocess.PIPE,
            stderr=subprocess.STDOUT if log_handle is not None else subprocess.PIPE,
            text=text,
            env=env,
            cwd=cwd,
            start_new_session=True,
        )
    except OSError as error:
        if log_handle is not None:
            log_handle.write(f"START ERROR: {error}\n")
            log_handle.close()
        raise BenchError(f"could not start {command}: {error}") from error
    try:
        stdout, stderr = process.communicate(timeout=timeout_seconds)
    except subprocess.TimeoutExpired as error:
        reap_killed(process)
        stdout, stderr = drain_killed(process)
        if log_handle is not None:
            log_handle.write(f"\nTIMEOUT after {timeout_seconds} seconds\n")
            log_handle.flush()
        raise BenchError(f"command timed out after {timeout_seconds}s: {command}") from error
    except BaseException:
        reap_killed(process)
        drain_killed(process)
        raise
    else:
        # A leader can exit zero while detached grandchildren keep running with
        # closed/DEVNULL pipes. Every leader exit therefore ends with a bounded
        # process-group cleanup, not only timeout/exception paths.
        try:
            reap_killed(process)
        except BaseException as error:
            if log_handle is not None:
                log_handle.write(f"\nCLEANUP ERROR: {error}\n")
                log_handle.flush()
            raise
    finally:
        if log_handle is not None:
            log_handle.close()
    return subprocess.CompletedProcess(command, process.returncode, stdout, stderr)

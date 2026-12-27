"""Comparison configuration and non-bypassable acceptance protocol."""

from __future__ import annotations

from dataclasses import dataclass
from pathlib import Path
from typing import Any

from .core import BenchError
from .stats import parse_seed


LONG_INDICES = (0, 1, 10, 11, 20, 25, 30, 34, 35, 36, 37, 38)
ACCEPTANCE_SEED = "0xA17E2026"
ACCEPTANCE_BOOTSTRAP_SEED = "0xB007A11"


@dataclass(frozen=True)
class CompareConfig:
    root: Path
    output_dir: Path
    base_ref: str | None = None
    candidate_ref: str | None = None
    base_binary: Path | None = None
    candidate_binary: Path | None = None
    base_provenance: Path | None = None
    candidate_provenance: Path | None = None
    depth: int = 4
    long_depth: int = 6
    long_indices: tuple[int, ...] = LONG_INDICES
    samples: int = 24
    warmups: int = 2
    seed: str | int = ACCEPTANCE_SEED
    bootstrap_seed: str | int = ACCEPTANCE_BOOTSTRAP_SEED
    bootstrap_resamples: int = 10_000
    fixed_nodes: int = 50_000
    expected_official_nodes: int | None = 596_579
    timeout_seconds: float = 120.0
    build_timeout_seconds: float = 1800.0
    quiet_cooldown_seconds: float = 60.0
    allow_identical: bool = False
    semantic_only: bool = False
    require_quiet: bool = True
    mode: str = "diagnostic"
    invocation: tuple[str, ...] = ()

    def validate(self) -> None:
        if (self.base_ref is None) == (self.base_binary is None):
            raise BenchError("choose exactly one base ref or base binary")
        if (self.candidate_ref is None) == (self.candidate_binary is None):
            raise BenchError("choose exactly one candidate ref or candidate binary")
        if self.base_provenance is not None and self.base_binary is None:
            raise BenchError("base provenance requires a base frozen binary")
        if self.candidate_provenance is not None and self.candidate_binary is None:
            raise BenchError("candidate provenance requires a candidate frozen binary")
        for label, depth in (("depth", self.depth), ("long_depth", self.long_depth)):
            if type(depth) is not int or not 1 <= depth <= 0xFFFFFFFF:
                raise BenchError(f"{label} must be an integer in 1..=4294967295 (engine u32)")
        if type(self.fixed_nodes) is not int or not 1 <= self.fixed_nodes <= 0xFFFFFFFFFFFFFFFF:
            raise BenchError("fixed-node budget must be an integer in 1..=18446744073709551615 (engine u64)")
        if self.samples <= 0 or self.samples % 2 or self.warmups < 0:
            raise BenchError("samples must be positive and even; warmups nonnegative")
        if self.bootstrap_resamples <= 0:
            raise BenchError("bootstrap resamples must be positive")
        if (
            self.timeout_seconds <= 0
            or self.build_timeout_seconds <= 0
            or self.quiet_cooldown_seconds < 0
        ):
            raise BenchError("timeouts must be positive and cooldown nonnegative")
        if self.expected_official_nodes is not None and self.expected_official_nodes <= 0:
            raise BenchError("expected official nodes must be positive when supplied")
        if not self.long_indices or any(index < 0 for index in self.long_indices):
            raise BenchError("long-workload indices must be nonempty and nonnegative")
        if len(set(self.long_indices)) != len(self.long_indices):
            raise BenchError("long-workload indices must be unique")
        parse_seed(self.seed)
        parse_seed(self.bootstrap_seed)
        if self.mode not in {"diagnostic", "acceptance"}:
            raise BenchError(f"unknown comparison mode: {self.mode}")
        if self.mode == "acceptance":
            self._validate_acceptance()

    def _validate_acceptance(self) -> None:
        expected: dict[str, Any] = {
            "depth": 4,
            "long_depth": 6,
            "long_indices": LONG_INDICES,
            "samples": 24,
            "warmups": 2,
            "bootstrap_resamples": 10_000,
            "fixed_nodes": 50_000,
            "expected_official_nodes": 596_579,
            "quiet_cooldown_seconds": 60.0,
            "semantic_only": False,
            "require_quiet": True,
        }
        for field, value in expected.items():
            if getattr(self, field) != value:
                raise BenchError(
                    f"acceptance mode requires {field}={value!r}, got {getattr(self, field)!r}"
                )
        if parse_seed(self.seed) != parse_seed(ACCEPTANCE_SEED):
            raise BenchError(f"acceptance mode requires order seed {ACCEPTANCE_SEED}")
        if parse_seed(self.bootstrap_seed) != parse_seed(ACCEPTANCE_BOOTSTRAP_SEED):
            raise BenchError(
                f"acceptance mode requires bootstrap seed {ACCEPTANCE_BOOTSTRAP_SEED}"
            )

    def to_dict(self) -> dict[str, Any]:
        return {
            "root": str(self.root),
            "output_dir": str(self.output_dir),
            "base_ref": self.base_ref,
            "candidate_ref": self.candidate_ref,
            "base_binary": str(self.base_binary) if self.base_binary else None,
            "candidate_binary": str(self.candidate_binary) if self.candidate_binary else None,
            "base_provenance": str(self.base_provenance) if self.base_provenance else None,
            "candidate_provenance": (
                str(self.candidate_provenance) if self.candidate_provenance else None
            ),
            "depth": self.depth,
            "long_depth": self.long_depth,
            "long_indices": list(self.long_indices),
            "samples": self.samples,
            "warmups": self.warmups,
            "seed": str(self.seed),
            "bootstrap_seed": str(self.bootstrap_seed),
            "bootstrap_resamples": self.bootstrap_resamples,
            "fixed_nodes": self.fixed_nodes,
            "expected_official_nodes": self.expected_official_nodes,
            "timeout_seconds": self.timeout_seconds,
            "build_timeout_seconds": self.build_timeout_seconds,
            "quiet_cooldown_seconds": self.quiet_cooldown_seconds,
            "allow_identical": self.allow_identical,
            "semantic_only": self.semantic_only,
            "require_quiet": self.require_quiet,
            "mode": self.mode,
            "invocation": list(self.invocation),
        }

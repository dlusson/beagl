#!/usr/bin/env python3
"""One-command, fail-closed Beagl benchmark comparison (Part I Phase A)."""

from __future__ import annotations

import argparse
from dataclasses import replace
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import sys

from bench_compare.core import BenchError
from bench_compare.workflow import CompareConfig, run_comparison


def _env_bool(name: str, default: bool = False) -> bool:
    value = os.environ.get(name)
    if value is None:
        return default
    return value.strip().lower() in {"1", "true", "yes", "on"}


def _env_int(name: str, default: int) -> int:
    return int(os.environ.get(name, str(default)), 0)


def _expected_nodes() -> int | None:
    value = os.environ.get("EXPECTED_NODES")
    if value is None:
        return 596_579
    if not value.strip():
        raise BenchError("empty EXPECTED_NODES is invalid; use explicit --no-expected-nodes for diagnostics")
    return int(value, 0)


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description=(
            "Compare refs or frozen binaries with strict semantic parity and seeded paired timing. "
            "Legacy: compare_bench.py BASE_REF CANDIDATE_REF [DEPTH]."
        )
    )
    parser.add_argument("legacy", nargs="*", help=argparse.SUPPRESS)
    parser.add_argument("--base-ref")
    parser.add_argument("--candidate-ref")
    parser.add_argument("--base-binary", type=Path)
    parser.add_argument("--candidate-binary", type=Path)
    parser.add_argument("--base-provenance", type=Path)
    parser.add_argument("--candidate-provenance", type=Path)
    parser.add_argument("--depth", type=int, default=4)
    parser.add_argument("--long-depth", type=int, default=_env_int("LONG_DEPTH", 6))
    parser.add_argument(
        "--long-indices",
        default=os.environ.get(
            "LONG_INDICES", "0,1,10,11,20,25,30,34,35,36,37,38"
        ),
        help="comma-separated BENCH_FENS indices for the long UCI workload",
    )
    parser.add_argument("--samples", type=int, default=_env_int("SAMPLES", 24))
    parser.add_argument("--warmups", type=int, default=_env_int("WARMUPS", 2))
    parser.add_argument("--seed", default=os.environ.get("SEED", "0xA17E2026"))
    parser.add_argument("--bootstrap-seed", default=os.environ.get("BOOTSTRAP_SEED", "0xB007A11"))
    parser.add_argument(
        "--bootstrap-resamples",
        type=int,
        default=_env_int("BOOTSTRAP_RESAMPLES", 10_000),
    )
    parser.add_argument("--fixed-nodes", type=int, default=_env_int("FIXED_NODES", 50_000))
    expected = parser.add_mutually_exclusive_group()
    expected.add_argument("--expected-nodes", type=int, default=_expected_nodes())
    expected.add_argument(
        "--no-expected-nodes",
        action="store_true",
        help="diagnostic only: check parity without a fixed aggregate; acceptance rejects this",
    )
    parser.add_argument(
        "--timeout-seconds",
        type=float,
        default=float(os.environ.get("TIMEOUT_SECONDS", "120")),
    )
    parser.add_argument(
        "--build-timeout-seconds",
        type=float,
        default=float(os.environ.get("BUILD_TIMEOUT_SECONDS", "1800")),
    )
    parser.add_argument(
        "--quiet-cooldown-seconds",
        type=float,
        default=float(os.environ.get("QUIET_COOLDOWN_SECONDS", "60")),
    )
    parser.add_argument(
        "--acceptance",
        action="store_true",
        help="enforce the complete predeclared protocol; required for any speed/control verdict",
    )
    parser.add_argument("--output-dir", type=Path, default=Path(os.environ.get("OUTPUT_DIR", "")))
    parser.add_argument(
        "--allow-identical",
        action="store_true",
        default=_env_bool("ALLOW_IDENTICAL"),
        help="permit an explicit A/A or same-source build control; never an engine-gain claim",
    )
    parser.add_argument(
        "--semantic-only",
        action="store_true",
        default=_env_bool("SEMANTIC_ONLY"),
        help="diagnostic only: run parity without timed samples; acceptance rejects this",
    )
    parser.add_argument(
        "--no-quiet-check",
        action="store_true",
        help="diagnostic only: record but do not enforce quiet gates; acceptance rejects this",
    )
    return parser


def _config_from_args(parser: argparse.ArgumentParser, args: argparse.Namespace, root: Path) -> CompareConfig:
    base_ref = args.base_ref
    candidate_ref = args.candidate_ref
    depth = args.depth
    if args.legacy:
        if len(args.legacy) not in {2, 3}:
            parser.error("legacy usage is BASE_REF CANDIDATE_REF [DEPTH]")
        if base_ref is not None or candidate_ref is not None:
            parser.error("do not mix legacy refs with --base-ref/--candidate-ref")
        base_ref, candidate_ref = args.legacy[:2]
        if len(args.legacy) == 3:
            try:
                depth = int(args.legacy[2], 0)
            except ValueError as error:
                raise BenchError("legacy depth must be an integer") from error
    try:
        long_indices = tuple(
            int(item.strip(), 0) for item in args.long_indices.split(",") if item.strip()
        )
    except ValueError as error:
        raise BenchError("--long-indices must be a comma-separated list of integers") from error
    if args.output_dir == Path(""):
        stamp = datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%SZ")
        output_dir = root / "results" / "platform-first" / "01-bench-tools" / "runs" / f"{stamp}-{os.getpid()}"
    else:
        output_dir = args.output_dir
    if not output_dir.is_absolute():
        output_dir = root / output_dir
    return CompareConfig(
        root=root,
        output_dir=output_dir,
        base_ref=base_ref,
        candidate_ref=candidate_ref,
        base_binary=args.base_binary,
        candidate_binary=args.candidate_binary,
        base_provenance=args.base_provenance,
        candidate_provenance=args.candidate_provenance,
        depth=depth,
        long_depth=args.long_depth,
        long_indices=long_indices,
        samples=args.samples,
        warmups=args.warmups,
        seed=args.seed,
        bootstrap_seed=args.bootstrap_seed,
        bootstrap_resamples=args.bootstrap_resamples,
        fixed_nodes=args.fixed_nodes,
        expected_official_nodes=(
            None if args.no_expected_nodes else args.expected_nodes
        ),
        timeout_seconds=args.timeout_seconds,
        build_timeout_seconds=args.build_timeout_seconds,
        quiet_cooldown_seconds=args.quiet_cooldown_seconds,
        allow_identical=args.allow_identical,
        semantic_only=args.semantic_only,
        require_quiet=not args.no_quiet_check,
        mode="acceptance" if args.acceptance else "diagnostic",
    )


def exit_code_for_decision(decision: str) -> int:
    if decision in {"AA_CONTROL_COMPLETE", "PASS_SPEEDUP"}:
        return 0
    if decision in {"INCONCLUSIVE", "INCONCLUSIVE_PROVENANCE"}:
        return 3
    if decision.startswith("DIAGNOSTIC_"):
        return 10
    return 2


def main(argv: list[str] | None = None) -> int:
    root = Path(__file__).resolve().parent.parent
    raw_argv = list(sys.argv[1:] if argv is None else argv)
    try:
        parser = build_parser()
        args = parser.parse_args(raw_argv)
        if os.environ.get("ALLOW_NPS_REGRESSION") == "1":
            parser.error("ALLOW_NPS_REGRESSION=1 is not an acceptance gate; use diagnostic mode")
        config = _config_from_args(parser, args, root)
        config = replace(
            config, invocation=(str(Path(__file__).resolve()), *raw_argv)
        )
        decision = run_comparison(config)
    except BenchError as error:
        print(f"benchmark comparison ERROR: {error}", file=sys.stderr)
        return 1
    summary_path = config.output_dir / "summary.json"
    if summary_path.is_file():
        summary = json.loads(summary_path.read_text())
        for kind, workload in summary.get("workloads", {}).items():
            print(
                f"{kind} Main:   {workload['mean_a_nps']:.2f} mean NPS; "
                f"median paired B/A {workload['median_paired_b_over_a']:.6f}"
            )
            print(
                f"{kind} Candidate: {workload['mean_b_nps']:.2f} mean NPS; "
                f"95% interval {workload['bootstrap_95_interval']}"
            )
    print(f"Decision: {decision}")
    print(f"Report: {config.output_dir / 'report.md'}")
    return exit_code_for_decision(decision)


if __name__ == "__main__":
    raise SystemExit(main())

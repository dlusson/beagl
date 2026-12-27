"""Semantic-reference and paired-timing phases."""

from __future__ import annotations

import time
from typing import Any, Callable

from .config import CompareConfig
from .core import (
    BenchError,
    InconclusiveMeasurement,
    PositionResult,
    compare_position_results,
    semantic_digest,
    write_json,
)
from .evidence import (
    cpu_accounting,
    cpu_snapshot,
    machine_evidence,
    require_valid_cpu,
)
from .identity import ExecutableIdentity
from .official import OfficialSample, run_official
from .runner import WorkloadResult, run_uci_workload
from .stats import balanced_orders, summarize_pairs, speed_decision


IndexedFens = list[tuple[int, str]]
References = dict[str, tuple[PositionResult, ...]]


def _run_official(
    config: CompareConfig, side: str, identity: ExecutableIdentity, label: str
) -> OfficialSample:
    sample = run_official(
        identity.path,
        config.depth,
        config.timeout_seconds,
        config.output_dir / "raw" / f"{label}-{side}-official.log",
    )
    if (
        config.expected_official_nodes is not None
        and sample.nodes != config.expected_official_nodes
    ):
        raise BenchError(
            f"{label} {side} official nodes {sample.nodes} != expected "
            f"{config.expected_official_nodes}"
        )
    return sample


def _run_workload(
    config: CompareConfig,
    side: str,
    identity: ExecutableIdentity,
    fens: IndexedFens,
    go_for_index: Callable[[int], str],
    label: str,
) -> WorkloadResult:
    raw_dir = config.output_dir / "raw" / label
    result = run_uci_workload(
        identity.path,
        identity.sha256,
        fens,
        go_for_index,
        config.timeout_seconds,
        raw_dir / f"{side}.transcript.log",
        raw_dir / f"{side}.stderr.log",
        config.root,
    )
    write_json(raw_dir / f"{side}.json", result.to_dict(include_raw=True))
    return result


def _require_no_mismatches(mismatches: list[dict[str, Any]], label: str) -> None:
    if mismatches:
        raise BenchError(f"semantic mismatch in {label}: {mismatches[:4]}")


def semantic_phase(
    config: CompareConfig, identities: dict[str, ExecutableIdentity], fens: list[str]
) -> tuple[dict[str, Any], References]:
    if any(index >= len(fens) for index in config.long_indices):
        raise BenchError("long-workload index outside BENCH_FENS")
    indexed = list(enumerate(fens))
    long_indexed = [(index, fens[index]) for index in config.long_indices]
    official_samples: dict[str, OfficialSample] = {}
    official_workloads: dict[str, WorkloadResult] = {}
    long_workloads: dict[str, WorkloadResult] = {}
    for side, identity in identities.items():
        official_samples[side] = _run_official(config, side, identity, "semantic")
        official_workloads[side] = _run_workload(
            config, side, identity, indexed, lambda _index: f"go depth {config.depth}",
            "semantic-official",
        )
        long_workloads[side] = _run_workload(
            config, side, identity, long_indexed,
            lambda _index: f"go depth {config.long_depth}", "semantic-long",
        )
    if official_samples["base"].nodes != official_samples["candidate"].nodes:
        raise BenchError("official aggregate node mismatch")
    report: dict[str, Any] = {"official_samples": {}, "mismatches": {}}
    for side in identities:
        aggregate = official_samples[side].nodes
        uci_nodes = sum(
            position.reports[-1].nodes for position in official_workloads[side].positions
        )
        if aggregate != uci_nodes:
            raise BenchError(f"{side} official aggregate {aggregate} != UCI sum {uci_nodes}")
        report["official_samples"][side] = official_samples[side].to_dict()
    for label, workloads in (("official", official_workloads), ("long", long_workloads)):
        mismatches = compare_position_results(
            workloads["base"].positions, workloads["candidate"].positions
        )
        report["mismatches"][label] = mismatches
        _require_no_mismatches(mismatches, label)
    fixed: dict[str, list[WorkloadResult]] = {side: [] for side in identities}
    for side, identity in identities.items():
        for repeat in (1, 2):
            fixed[side].append(_run_workload(
                config, side, identity, indexed,
                lambda _index: f"go nodes {config.fixed_nodes}", f"semantic-fixed-{repeat}",
            ))
        _require_no_mismatches(
            compare_position_results(fixed[side][0].positions, fixed[side][1].positions),
            f"{side} fixed-node repeat determinism",
        )
    for repeat in (0, 1):
        _require_no_mismatches(
            compare_position_results(
                fixed["base"][repeat].positions, fixed["candidate"][repeat].positions
            ),
            f"fixed-node cross-binary repeat {repeat + 1}",
        )
    report["fixed_node_budget"] = config.fixed_nodes
    report["fixed_node_scope"] = (
        "Commanded-budget repeat determinism and cross-binary semantic parity only. "
        "Actual total nodes consumed are not exposed by this UCI interface and are not claimed."
    )
    report["actual_total_nodes_consumed"] = None
    report["long_nodes"] = {
        side: sum(position.reports[-1].nodes for position in workload.positions)
        for side, workload in long_workloads.items()
    }
    if report["long_nodes"]["base"] != report["long_nodes"]["candidate"]:
        raise BenchError("long workload node mismatch")
    report["long_timing"] = {}
    for side, workload in long_workloads.items():
        raw = workload.to_dict(include_raw=False)
        report["long_timing"][side] = {
            key: raw[key]
            for key in (
                "search_only_nps", "search_only_nps_status", "timing_validity",
                "semantic_sha256",
            )
        }
    report["semantic_sha256"] = {
        "official": {
            side: semantic_digest(workload.positions)
            for side, workload in official_workloads.items()
        },
        "long": {
            side: semantic_digest(workload.positions)
            for side, workload in long_workloads.items()
        },
        "fixed": {
            side: semantic_digest(workload[0].positions)
            for side, workload in fixed.items()
        },
    }
    references: References = {
        "official": official_workloads["base"].positions,
        "long": long_workloads["base"].positions,
        "fixed": fixed["base"][0].positions,
    }
    write_json(config.output_dir / "semantic-report.json", report)
    return report, references


def _timed_sample_unchecked(
    config: CompareConfig,
    kind: str,
    side: str,
    identity: ExecutableIdentity,
    fens: IndexedFens,
    long_fens: IndexedFens,
    label: str,
    expected_long_nodes: int,
    references: References,
) -> dict[str, Any]:
    if kind == "official":
        sample = _run_official(config, side, identity, label)
        companion = _run_workload(
            config, side, identity, fens, lambda _index: f"go depth {config.depth}",
            f"{label}-uci-companion",
        )
        _require_no_mismatches(
            compare_position_results(references["official"], companion.positions),
            f"{label} {side} official UCI companion",
        )
        companion_raw = companion.to_dict(include_raw=False)
        if companion_raw["nodes"] != sample.nodes:
            raise BenchError(f"{label} {side} official/companion node mismatch")
        return {
            "nodes": sample.nodes,
            "nps": sample.nps,
            "raw": sample.to_dict(),
            "semantic_sha256": companion_raw["semantic_sha256"],
            "companion": {
                "nodes": companion_raw["nodes"],
                "transcript_path": companion_raw["transcript_path"],
                "stderr_path": companion_raw["stderr_path"],
            },
        }
    workload = _run_workload(
        config, side, identity, long_fens,
        lambda _index: f"go depth {config.long_depth}", label,
    )
    raw = workload.to_dict(include_raw=True)
    _require_no_mismatches(
        compare_position_results(references["long"], workload.positions),
        f"{label} {side} long timed semantics",
    )
    if raw["nodes"] != expected_long_nodes:
        raise BenchError(f"{label} {side} long nodes {raw['nodes']} != {expected_long_nodes}")
    if raw["search_only_nps_status"] != "OK" or raw["search_only_nps"] is None:
        raise InconclusiveMeasurement(
            f"{label} {side} long primary timing is invalid: "
            f"{raw['search_only_nps_status']} {raw['timing_validity']}"
        )
    return {
        "nodes": raw["nodes"],
        "nps": raw["search_only_nps"],
        "raw": raw,
        "semantic_sha256": raw["semantic_sha256"],
    }


def _timed_sample(
    config: CompareConfig,
    kind: str,
    side: str,
    identity: ExecutableIdentity,
    fens: IndexedFens,
    long_fens: IndexedFens,
    label: str,
    expected_long_nodes: int,
    references: References,
) -> dict[str, Any]:
    machine_evidence(
        config.output_dir, config.require_quiet, f"machine-{label}-{side}-before.txt",
        enforce_load=False, inconclusive=True,
    )
    before = cpu_snapshot()
    failure: BaseException | None = None
    result: dict[str, Any] | None = None
    try:
        result = _timed_sample_unchecked(
            config, kind, side, identity, fens, long_fens, label,
            expected_long_nodes, references,
        )
    except BaseException as error:
        failure = error
    try:
        accounting = cpu_accounting(before, cpu_snapshot())
        write_json(
            config.output_dir / "raw" / f"{label}-{side}-cpu.json", accounting
        )
        machine_evidence(
            config.output_dir, config.require_quiet, f"machine-{label}-{side}-after.txt",
            enforce_load=False, inconclusive=True,
        )
    except BaseException as evidence_error:
        if failure is not None:
            error_type = (
                InconclusiveMeasurement
                if isinstance(failure, InconclusiveMeasurement)
                and isinstance(evidence_error, InconclusiveMeasurement)
                else BenchError
            )
            raise error_type(f"{failure}; timing evidence also failed: {evidence_error}") from failure
        raise
    if failure is not None:
        raise failure
    assert result is not None
    result["cpu_accounting"] = accounting
    require_valid_cpu(accounting, config.require_quiet, f"{label} {side}")
    return result


def timing_phase(
    config: CompareConfig,
    identities: dict[str, ExecutableIdentity],
    fens: list[str],
    identity_kind: str,
    long_nodes: int,
    references: References,
    *,
    summaries: dict[str, Any] | None = None,
) -> dict[str, Any]:
    # The caller owns this dictionary so a completed workload verdict survives
    # a later workload failure and can participate in final precedence.
    if summaries is None:
        summaries = {}
    indexed = list(enumerate(fens))
    long_indexed = [(index, fens[index]) for index in config.long_indices]
    cooldown = config.quiet_cooldown_seconds if config.require_quiet else 0.0
    if cooldown:
        time.sleep(cooldown)
    machine_evidence(
        config.output_dir, config.require_quiet, "machine-timing.txt",
        enforce_load=True, inconclusive=True,
    )
    orders = {
        kind: balanced_orders(config.samples, config.seed) for kind in ("official", "long")
    }
    write_json(config.output_dir / "orders.json", {
        "seed": str(config.seed), "orders": orders,
        "registered_before_recorded_pairs": True,
    })
    for kind in ("official", "long"):
        warmups: list[dict[str, Any]] = []
        for index in range(config.warmups):
            for side in ("base", "candidate"):
                sample = _timed_sample(
                    config, kind, side, identities[side], indexed, long_indexed,
                    f"warmup-{kind}-{index + 1}", long_nodes, references,
                )
                warmups.append({"warmup": index + 1, "side": side, **sample})
        write_json(config.output_dir / f"{kind}-warmups.json", warmups)
        samples: list[dict[str, Any]] = []
        sample_path = config.output_dir / f"{kind}-samples.json"
        for pair, order in enumerate(orders[kind], 1):
            machine_evidence(
                config.output_dir, config.require_quiet,
                f"machine-{kind}-pair-{pair:02d}.txt",
                enforce_load=False, inconclusive=True,
            )
            execution_order = ("base", "candidate") if order == "AB" else ("candidate", "base")
            executed: dict[str, dict[str, Any]] = {}
            for side in execution_order:
                executed[side] = _timed_sample(
                    config, kind, side, identities[side], indexed, long_indexed,
                    f"{kind}-pair-{pair:02d}", long_nodes, references,
                )
            a, b = executed["base"], executed["candidate"]
            if a["nodes"] != b["nodes"]:
                raise BenchError(f"{kind} pair {pair} node mismatch")
            if a["semantic_sha256"] != b["semantic_sha256"]:
                raise BenchError(f"{kind} pair {pair} semantic digest mismatch")
            samples.append({
                "pair": pair, "order": order, "execution_order": list(execution_order),
                "a_nodes": a["nodes"], "b_nodes": b["nodes"],
                "a_nps": a["nps"], "b_nps": b["nps"],
                "paired_b_over_a": b["nps"] / a["nps"],
                "a_semantic_sha256": a["semantic_sha256"],
                "b_semantic_sha256": b["semantic_sha256"],
                "base_raw": a, "candidate_raw": b,
            })
            write_json(sample_path, samples)
        summary = summarize_pairs(samples, config.bootstrap_resamples, config.bootstrap_seed)
        summary["decision"] = speed_decision(
            summary, identity_kind != "distinct", config.mode != "acceptance"
        )
        if identity_kind == "unverified-provenance" and config.mode == "acceptance":
            summary["decision"] = "PROVENANCE_CONTROL_ONLY"
        summary["primary_metric"] = (
            "unchanged engine bench reported NPS including existing overhead"
            if kind == "official"
            else "search-only NPS from positive, externally plausible final completed-iteration times"
        )
        summary["semantic_reference_sha256"] = semantic_digest(references[kind])
        summaries[kind] = summary
        write_json(config.output_dir / f"{kind}-summary.json", summary)
    if cooldown:
        time.sleep(cooldown)
    machine_evidence(
        config.output_dir, config.require_quiet, "machine-after.txt",
        enforce_load=True, inconclusive=True,
    )
    return summaries


def overall_decision(
    mode: str,
    identity_kind: str,
    summaries: dict[str, Any],
    semantic_only: bool,
    *,
    measurement_inconclusive: bool = False,
) -> str:
    if measurement_inconclusive:
        if mode == "diagnostic":
            return "DIAGNOSTIC_INCONCLUSIVE"
        if identity_kind == "unverified-provenance":
            return "INCONCLUSIVE_PROVENANCE"
        # A durable completed rejection is not erased by a later invalid
        # measurement. Correctness/evidence exceptions use a separate path and
        # remain ERROR/EVIDENCE_FAILURE rather than being downgraded here.
        if identity_kind == "distinct" and any(
            summary.get("decision") == "REJECT_SPEED_GATE"
            for summary in summaries.values()
        ):
            return "REJECT"
        return "INCONCLUSIVE"
    if mode == "diagnostic":
        return "DIAGNOSTIC_SEMANTIC_PASS" if semantic_only else "DIAGNOSTIC_TIMING_COMPLETE"
    if identity_kind == "unverified-provenance":
        return "INCONCLUSIVE_PROVENANCE"
    if identity_kind != "distinct":
        return "AA_CONTROL_COMPLETE"
    decisions = [summary["decision"] for summary in summaries.values()]
    if any(decision == "REJECT_SPEED_GATE" for decision in decisions):
        return "REJECT"
    if any(decision == "INCONCLUSIVE_INTERVAL_SPANS_1" for decision in decisions):
        return "INCONCLUSIVE"
    if len(decisions) == 2 and all(decision == "PASS_SPEEDUP" for decision in decisions):
        return "PASS_SPEEDUP"
    return "REJECT"

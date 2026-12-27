"""Conditional, evidence-scoped Markdown reports."""

from __future__ import annotations

import shlex
from typing import Any

from .config import CompareConfig


def markdown_report(
    config: CompareConfig,
    identity_kind: str,
    semantic: dict[str, Any],
    summaries: dict[str, Any],
    decision: str,
) -> str:
    lines = [
        "# Benchmark comparison report",
        "",
        f"- Decision: **{decision}**",
        f"- Mode: **{config.mode}**",
        f"- Identity class: **{identity_kind}**",
        f"- Official depth: {config.depth}; long depth: {config.long_depth}; fixed command: {config.fixed_nodes}",
        f"- Configured samples/warmups: {config.samples}/{config.warmups}; seed: {config.seed}",
    ]
    if semantic:
        mismatch_counts = {
            key: len(value) for key, value in semantic.get("mismatches", {}).items()
        }
        lines.append(f"- Semantic-phase mismatch counts: {mismatch_counts}")
        lines.append(f"- Fixed-node scope: {semantic.get('fixed_node_scope')}")
        lines.append(
            f"- Long primary-timing status: "
            f"{ {side: value['search_only_nps_status'] for side, value in semantic.get('long_timing', {}).items()} }"
        )
        for side, value in semantic.get("long_timing", {}).items():
            exemptions = value.get("timing_validity", {}).get("nps_exemptions", {})
            if exemptions:
                lines.append(
                    f"- Primary long NPS root-draw exclusions ({side}): {exemptions}. "
                    "They remain in semantic parity and total node counts."
                )
    if config.semantic_only:
        lines.extend([
            "",
            "**No timed samples, warmups, orders, or A/A characterization were produced.** "
            "Configured timing values are not evidence, and this diagnostic is not an acceptance verdict.",
        ])
    elif summaries:
        lines.extend([
            "",
            "| Workload | Primary metric | Median B/A | Mean A NPS | Mean B NPS | 95% interval | Decision |",
            "|---|---|---:|---:|---:|---:|---|",
        ])
        for kind, summary in summaries.items():
            interval = summary["bootstrap_95_interval"]
            lines.append(
                f"| {kind} | {summary['primary_metric']} | {summary['median_paired_b_over_a']:.6f} "
                f"| {summary['mean_a_nps']:.2f} | {summary['mean_b_nps']:.2f} "
                f"| [{interval[0]:.6f}, {interval[1]:.6f}] | {summary['decision']} |"
            )
    else:
        lines.extend([
            "",
            "**No complete timed-workload summaries exist. No speed claim is made.** "
            "See `failure.json` and retained raw evidence for the inconclusive measurement.",
        ])
    lines.extend([
        "",
        "Identical, same-source, and unverified-provenance comparisons are controls only, not engine-speed claims.",
        "Frozen current-worktree fields without a manifest are provenance context, not source proof.",
        "Official `derived_reported_ns` is nodes * 1e9 / reported NPS; `external_minus_derived_ns` is approximate, not direct clear/parse measurement.",
        "Fixed-node checks do not measure actual total budget consumption.",
        "Verified accepted-base executed-descriptor, canonical-capture root-draw exclusions affect only primary completed-search NPS; external/end-to-end metrics include all work and are not substitutes.",
        "The bootstrap interval is observational; a point-gate pass with an interval spanning 1 is inconclusive.",
        "",
        "## Reproduce",
        "",
        f"Exact recorded argv: `{shlex.join(config.invocation) if config.invocation else 'not recorded (direct API); use config.json'}`",
        "Use every value in `config.json` and choose a fresh `--output-dir`; stale directories are intentionally rejected.",
        "Harness/protocol hashes are in `harness-manifest.json` and `harness-manifest-after.json`; all artifact hashes are in `artifact-manifest.json`.",
        "No official engine bench source or output was modified by this tooling.",
        "",
    ])
    return "\n".join(lines)

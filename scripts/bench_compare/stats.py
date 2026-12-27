"""Deterministic paired-order generation and NPS statistics."""

from __future__ import annotations

import math
import random
import statistics
from typing import Any, Iterable

from .core import BenchError


def parse_seed(value: str | int) -> int:
    if isinstance(value, int):
        return value
    try:
        return int(value, 0)
    except ValueError as error:
        raise BenchError(f"invalid integer seed: {value!r}") from error


def balanced_orders(sample_count: int, seed: str | int) -> list[str]:
    if sample_count <= 0:
        raise BenchError("sample count must be positive")
    orders = ["AB"] * (sample_count // 2) + ["BA"] * (sample_count - sample_count // 2)
    random.Random(parse_seed(seed)).shuffle(orders)
    return orders


def _percentile(sorted_values: list[float], probability: float) -> float:
    if not sorted_values:
        raise BenchError("cannot compute a percentile of no samples")
    position = (len(sorted_values) - 1) * probability
    lower = math.floor(position)
    upper = math.ceil(position)
    if lower == upper:
        return sorted_values[lower]
    fraction = position - lower
    return sorted_values[lower] * (1.0 - fraction) + sorted_values[upper] * fraction


def _median(values: Iterable[float]) -> float:
    items = list(values)
    if not items:
        raise BenchError("missing paired samples")
    return float(statistics.median(items))


def bootstrap_median_interval(
    ratios: list[float],
    resamples: int,
    seed: str | int,
    confidence: float = 0.95,
) -> tuple[float, float]:
    if not ratios:
        raise BenchError("missing ratios for bootstrap")
    if resamples <= 0:
        raise BenchError("bootstrap resample count must be positive")
    if not 0.0 < confidence < 1.0:
        raise BenchError("confidence must be between zero and one")
    rng = random.Random(parse_seed(seed))
    count = len(ratios)
    medians = sorted(
        _median(ratios[rng.randrange(count)] for _ in range(count))
        for _ in range(resamples)
    )
    alpha = (1.0 - confidence) / 2.0
    return _percentile(medians, alpha), _percentile(medians, 1.0 - alpha)


def summarize_pairs(
    samples: Iterable[dict[str, Any]],
    bootstrap_resamples: int,
    bootstrap_seed: str | int,
) -> dict[str, Any]:
    items = list(samples)
    if not items:
        raise BenchError("missing paired samples")
    ratios: list[float] = []
    for expected_pair, sample in enumerate(items, 1):
        if sample.get("pair") != expected_pair:
            raise BenchError(f"missing or out-of-order pair {expected_pair}")
        if sample.get("a_nodes") != sample.get("b_nodes"):
            raise BenchError(f"node mismatch in pair {expected_pair}")
        a_nps = float(sample["a_nps"])
        b_nps = float(sample["b_nps"])
        if a_nps <= 0 or b_nps <= 0:
            raise BenchError(f"nonpositive NPS in pair {expected_pair}")
        ratios.append(b_nps / a_nps)
    a_values = [float(sample["a_nps"]) for sample in items]
    b_values = [float(sample["b_nps"]) for sample in items]
    ab_ratios = [ratio for ratio, sample in zip(ratios, items) if sample["order"] == "AB"]
    ba_ratios = [ratio for ratio, sample in zip(ratios, items) if sample["order"] == "BA"]
    midpoint = len(ratios) // 2
    low, high = bootstrap_median_interval(ratios, bootstrap_resamples, bootstrap_seed)
    sorted_ratios = sorted(ratios)
    return {
        "pairs": len(items),
        "median_paired_b_over_a": _median(ratios),
        "mean_a_nps": statistics.fmean(a_values),
        "mean_b_nps": statistics.fmean(b_values),
        "median_a_nps": statistics.median(a_values),
        "median_b_nps": statistics.median(b_values),
        "ratio_min": min(ratios),
        "ratio_max": max(ratios),
        "ratio_sample_stdev": statistics.stdev(ratios) if len(ratios) > 1 else 0.0,
        "ratio_iqr": _percentile(sorted_ratios, 0.75) - _percentile(sorted_ratios, 0.25),
        "ab_first_median_ratio": _median(ab_ratios) if ab_ratios else None,
        "ba_first_median_ratio": _median(ba_ratios) if ba_ratios else None,
        "first_half_mean_ratio": statistics.fmean(ratios[:midpoint]) if midpoint else None,
        "second_half_mean_ratio": statistics.fmean(ratios[midpoint:]) if midpoint < len(ratios) else None,
        "bootstrap_95_interval": [low, high],
        "bootstrap_resamples": bootstrap_resamples,
        "bootstrap_seed": str(bootstrap_seed),
        "interval_method": "percentile bootstrap of the median paired B/A ratio; linear percentile interpolation",
    }


def speed_decision(
    summary: dict[str, Any], identical_artifacts: bool, diagnostic: bool = False
) -> str:
    if diagnostic:
        return "DIAGNOSTIC_ONLY"
    if identical_artifacts:
        return "AA_CONTROL_ONLY"
    lower, upper = summary["bootstrap_95_interval"]
    point_gate = (
        summary["median_paired_b_over_a"] >= 1.0
        and summary["mean_b_nps"] >= summary["mean_a_nps"]
    )
    if point_gate and lower > 1.0:
        return "PASS_SPEEDUP"
    if point_gate and lower <= 1.0 <= upper:
        return "INCONCLUSIVE_INTERVAL_SPANS_1"
    return "REJECT_SPEED_GATE"

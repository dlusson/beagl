"""Shared read-only fixtures for CI validator tests."""

import csv
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SMOKE_SUITE = ROOT / "crates" / "bench" / "fixtures" / "smoke_100.csv"
SMOKE_RESULTS_PATH = Path(__file__).resolve().parent / "fixtures" / "smoke_100_results.json"


def smoke_results() -> dict[str, bool]:
    results = json.loads(SMOKE_RESULTS_PATH.read_text())
    assert len(results) == 100 and all(type(value) is bool for value in results.values())
    return results


def smoke_buckets(results: dict[str, bool]) -> dict:
    brackets = {}
    themes = {}
    bracket_names = ("1000-1199", "1200-1399", "1400-1599", "1600-1799", "1800-1999", "2000-2199", "2200-2399", "2400-2599", "2600-2799", "2800-2999", "3000+")
    with SMOKE_SUITE.open(newline="") as stream:
        for row in csv.DictReader(stream):
            solved = results[row["PuzzleId"]]
            rating = int(row["Rating"])
            bracket = "sub-1000" if rating < 1000 else bracket_names[min((rating - 1000) // 200, 10)]
            for buckets, keys in ((brackets, (bracket,)), (themes, row["Themes"].split())):
                for key in keys:
                    bucket = buckets.setdefault(key, {"solved": 0, "total": 0})
                    bucket["total"] += 1
                    bucket["solved"] += int(solved)
    return {"by_bracket": brackets, "by_theme": themes}

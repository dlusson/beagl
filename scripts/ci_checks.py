#!/usr/bin/env python3
"""Shared fail-closed semantic checks for Beagl CI evidence."""

from __future__ import annotations

import csv
import hashlib
import json
import math
import re
from pathlib import Path

ANSI = re.compile(r"\x1b\[[0-?]*[ -/]*[@-~]")
TIMESTAMP = re.compile(r"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?Z ")
SUMMARY = re.compile(
    r"test result: ok\. (\d+) passed; (\d+) failed; (\d+) ignored; "
    r"(\d+) measured; (\d+) filtered out; finished in ([0-9.]+)s"
)
PERFT_NAMES = {
    4: "standard_positions_depth_4",
    5: "standard_positions_depth_5",
    6: "standard_positions_depth_6",
}
PERFT_CASES = {
    4: ([197281, 4085603, 43238, 422333, 2103487, 3894594], 10746536),
    5: ([4865609, 193690690, 674624, 15833292, 89941194, 164075551], 469080960),
    6: ([119060324, 8031647685, 11030083, 706045033, 3048196529, 6923051137], 18839030791),
}
CASE_NAMES = ["startpos", "kiwipete", "position-3", "position-4", "position-5", "position-6"]
BRACKET_NAMES = ("1000-1199", "1200-1399", "1400-1599", "1600-1799", "1800-1999", "2000-2199", "2200-2399", "2400-2599", "2600-2799", "2800-2999", "3000+")
ORIGINAL_PERFT_TESTS = {
    "standard_positions_depths_1_through_3",
    "standard_positions_depth_4",
    "standard_positions_depth_5",
    "standard_positions_depth_6",
    "tricky_en_passant_castling_and_promotion_positions",
}
PARALLEL_PERFT_TESTS = {
    "one_worker_matches_sequential_at_multiple_depths",
    "multiple_workers_match_sequential_and_repeated_runs",
    "more_workers_than_tasks_and_terminal_positions_are_exact",
    "depth_zero_configuration_precedence_is_explicit",
    "every_special_move_case_matches_sequential",
    "root_coverage_is_complete_for_every_standard_fen",
    "reduction_is_deterministic_and_fail_closed",
    "runner_channel_faults_are_fail_closed",
    "runner_reduction_uses_root_order_after_out_of_order_delivery",
    "mismatch_is_an_error",
    "worker_override_parser_rejects_invalid_values",
    "parallelism_failure_and_override_precedence_are_injected",
    "worker_override_probe",
    "available_parallelism_and_override_are_honored_in_subprocesses",
    "worker_cap_max_active_and_one_worker_are_observed",
    "dynamic_tickets_allow_one_worker_to_pass_a_blocked_root",
    "pool_gate_excludes_overlapping_top_level_pools",
    "pool_gate_poison_is_reported_and_recovered",
    "injected_worker_panic_is_propagated_and_next_pool_succeeds",
}
FASTCHESS_VERSION = "fastchess alpha 1.8.3 compiled for ubuntu-22.04 20261107-d7b47e8 (CI)"
FASTCHESS_BINARY_SHA256 = "091bf93dcf08e15d14b77bc2374d0a423982b32200e8add69f17bace3a34b31f"
FASTCHESS_ARCHIVE_SHA256 = "7ab4879eda78de88f210d87c04c65f9ea274d20e18d4f1745c6a3ddd8ef35d7e"
EXPECTED_PYTHON_TESTS = 38
EXPECTED_SMOKE_RESULTS_SHA256 = "1885eb5c3194c3b0b47b8b77046b6b24f6c67b2e22fdc2e16d3c7c64eed1e65a"


class CheckError(RuntimeError):
    pass


def require(condition: bool, message: str) -> None:
    if not condition:
        raise CheckError(message)


def clean_lines(raw: str) -> list[str]:
    return [TIMESTAMP.sub("", ANSI.sub("", line.lstrip("\ufeff"))).strip() for line in raw.splitlines()]


def read_lines(path: Path) -> list[str]:
    return clean_lines(path.read_text(encoding="utf-8", errors="strict"))


def exactly_one(lines: list[str], pattern: str) -> bool:
    return sum(re.fullmatch(pattern, line) is not None for line in lines) == 1


def validate_perft(path: Path, depth: int) -> dict:
    require(depth in PERFT_CASES, f"unsupported Perft depth {depth}")
    lines = read_lines(path)
    counts, expected_total = PERFT_CASES[depth]
    running = re.findall(rf"^running (\S+) depth {depth} \(expected (\d+)\)$", "\n".join(lines), re.M)
    passed = re.findall(rf"^passed (\S+) depth {depth}: (\d+) nodes$", "\n".join(lines), re.M)
    expected_rows = [(name, str(count)) for name, count in zip(CASE_NAMES, counts, strict=True)]
    require(running == expected_rows, f"depth {depth}: running rows mismatch: {running}")
    require(passed == expected_rows, f"depth {depth}: passed rows mismatch: {passed}")
    require(sum(line == "running 1 test" for line in lines) == 1, f"depth {depth}: expected one test")
    require(sum(line == f"test {PERFT_NAMES[depth]} ... ok" for line in lines) == 1, f"depth {depth}: test name mismatch")
    summaries = [line for line in lines if line.startswith("test result:")]
    require(len(summaries) == 1, f"depth {depth}: expected exactly one test summary, got {summaries}")
    match = SUMMARY.fullmatch(summaries[0])
    require(match is not None, f"depth {depth}: malformed/failing summary {summaries[0]}")
    require(match.groups()[:5] == ("1", "0", "0", "0", "4"), f"depth {depth}: bad counts {match.groups()}")
    total = sum(int(count) for _, count in passed)
    require(total == expected_total, f"depth {depth}: total {total} != {expected_total}")
    return {
        "depth": depth,
        "total": total,
        "cases": dict(zip(CASE_NAMES, counts, strict=True)),
        "libtest_inner_wall_seconds": float(match.group(6)),
        "summary": summaries[0],
    }


def validate_test_list(path: Path) -> dict:
    lines = read_lines(path)
    names = {line.removesuffix(": test") for line in lines if line.endswith(": test")}
    require(names == ORIGINAL_PERFT_TESTS, f"original Perft test names mismatch: {sorted(names)}")
    require(sum(line == "5 tests, 0 benchmarks" for line in lines) == 1, "Perft test list is not exactly five tests")
    return {"tests": sorted(names), "count": len(names)}


def validate_parallel_test_list(path: Path) -> dict:
    lines = read_lines(path)
    names = {line.removesuffix(": test") for line in lines if line.endswith(": test")}
    require(names == PARALLEL_PERFT_TESTS, f"parallel Perft test names mismatch: {sorted(names)}")
    require(sum(line == "19 tests, 0 benchmarks" for line in lines) == 1, "parallel Perft test list is not exactly 19 tests")
    return {"tests": sorted(names), "count": len(names)}


def _validate_parallel_perft_lines(lines: list[str]) -> dict:
    require(sum(line == "running 19 tests" for line in lines) == 1, "parallel Perft suite does not discover 19 tests")
    passed = [line.removeprefix("test ").removesuffix(" ... ok") for line in lines if re.fullmatch(r"test \S+ \.\.\. ok", line)]
    require(len(passed) == len(PARALLEL_PERFT_TESTS) and set(passed) == PARALLEL_PERFT_TESTS, f"parallel Perft passed-test names mismatch: {sorted(passed)}")
    summaries = [line for line in lines if line.startswith("test result:")]
    require(len(summaries) == 1, f"parallel Perft: expected one test summary, got {summaries}")
    match = SUMMARY.fullmatch(summaries[0])
    require(match is not None and match.groups()[:5] == ("19", "0", "0", "0", "0"), f"parallel Perft: bad counts {summaries[0]}")
    return {"tests": sorted(passed), "count": len(passed), "summary": summaries[0]}


def validate_parallel_perft(path: Path) -> dict:
    return _validate_parallel_perft_lines(read_lines(path))


def _sections(lines: list[str]) -> list[list[str]]:
    sections: list[list[str]] = []
    current: list[str] = []
    for line in lines:
        if line.startswith("Running "):
            if current:
                sections.append(current)
            current = [line]
        elif current:
            current.append(line)
    if current:
        sections.append(current)
    return sections


def _section(sections: list[list[str]], *fragments: str) -> list[str]:
    matches = [section for section in sections if all(any(fragment in line for line in section[:1]) for fragment in fragments)]
    require(len(matches) == 1, f"expected one section containing {fragments}, got {len(matches)}")
    return matches[0]


def _require_summary(lines: list[str], passed: int, ignored: int = 0) -> None:
    pattern = rf"test result: ok\. {passed} passed; 0 failed; {ignored} ignored; 0 measured; 0 filtered out; finished in [0-9.]+s"
    require(exactly_one(lines, pattern), f"missing summary {passed} passed/{ignored} ignored")


def validate_workspace(path: Path) -> dict:
    lines = read_lines(path)
    for line in lines:
        if line.startswith("test result:"):
            match = SUMMARY.fullmatch(line)
            require(match is not None and match.group(2) == "0", f"failing/malformed workspace summary: {line}")
    sections = _sections(lines)
    engine = _section(sections, "build/engine/", "src/lib.rs")
    require(any(line == "running 115 tests" for line in engine), "engine unit suite is not 115 tests")
    _require_summary(engine, 115)
    fuzz = _section(sections, "tests/shakmaty_fuzz.rs")
    require(any(line == "running 4 tests" for line in fuzz), "oracle suite is not four tests")
    _require_summary(fuzz, 4)
    for name in (
        "special_move_state_transitions",
        "castling_respects_origin_transit_and_destination_attacks",
        "targeted_tricky_positions",
        "random_oracle_games",
    ):
        require(sum(line == f"test {name} ... ok" for line in fuzz) == 1, f"missing oracle test {name}")
    perft = _section(sections, "tests/perft.rs")
    require(any(line == "running 5 tests" for line in perft), "original Perft suite does not discover five tests")
    _require_summary(perft, 2, ignored=3)
    for name in ("standard_positions_depths_1_through_3", "tricky_en_passant_castling_and_promotion_positions"):
        require(sum(line == f"test {name} ... ok" for line in perft) == 1, f"missing original Perft test {name}")
    parallel = _section(sections, "tests/perft_parallel.rs")
    parallel_details = _validate_parallel_perft_lines(parallel)
    allocation = _section(sections, "tests/allocation.rs")
    _require_summary(allocation, 1)
    require(sum(line == "test board_movegen_eval_and_search_do_not_allocate ... ok" for line in allocation) == 1, "allocation test missing")
    bench = _section(sections, "build/bench/", "src/lib.rs")
    require(any(line == "running 7 tests" for line in bench), "bench unit suite is not seven tests")
    _require_summary(bench, 7)
    _require_summary(_section(sections, "tests/engine_fens.rs"), 1)
    _require_summary(_section(sections, "tests/puzzle_runner.rs"), 2)
    return {"engine_unit_tests": 115, "oracle_tests": 4, "ordinary_perft_passed": 2, "ordinary_perft_ignored": 3, "parallel_perft_tests": parallel_details["count"], "bench_unit_tests": 7}


def validate_python_tests(path: Path) -> dict:
    lines = read_lines(path)
    summaries = [line for line in lines if line.startswith("Ran ")]
    require(len(summaries) == 1, f"expected one Python test summary, got {summaries}")
    match = re.fullmatch(r"Ran (\d+) tests in [0-9.]+s", summaries[0])
    require(match is not None, f"malformed Python test summary: {summaries[0]}")
    count = int(match.group(1))
    require(count == EXPECTED_PYTHON_TESTS, f"Python test count {count} != {EXPECTED_PYTHON_TESTS}")
    passed = [line for line in lines if re.fullmatch(r"test_.+ \.\.\. ok", line)]
    require(len(passed) == count, f"Python verbose passes {len(passed)} != summary count {count}")
    require(not any(line.startswith("FAILED") for line in lines), "Python test output contains FAILED")
    nonempty = [line for line in lines if line]
    require(nonempty and nonempty[-1] == "OK", f"Python test output does not end in OK: {nonempty[-3:]}")
    return {"tests": count, "verbose_passes": len(passed), "summary": summaries[0]}


def validate_compliance(path: Path, kind: str) -> dict:
    require(kind in {"raw", "script"}, f"unknown compliance kind {kind}")
    lines = read_lines(path)
    passed_steps: list[int] = []
    for line in lines:
        match = re.fullmatch(r"Passed Step (\d+): .+", line)
        if match:
            passed_steps.append(int(match.group(1)))
    failed = [line for line in lines if re.search(r"\bFailed\b", line)]
    markers = sum(line == "Engine passed all compliance checks." for line in lines)
    require(passed_steps == list(range(1, 41)), f"compliance steps mismatch: {passed_steps}")
    require(not failed, f"compliance failures: {failed}")
    require(markers == 1, f"compliance success markers: {markers}")
    if kind == "script":
        require(sum(line == "compliance assertions: rc=0 passed=40 failed=0 success_marker=1" for line in lines) == 1, "script compliance assertions missing")
        require(exactly_one(lines, r"compliance gate PASS: 40/40 checks for .+"), "script compliance gate missing")
    return {"kind": kind, "passed": len(passed_steps), "failed": len(failed), "success_markers": markers}


def validate_bench(path: Path) -> dict:
    raw = path.read_text(encoding="utf-8", errors="strict").strip()
    match = re.fullmatch(r"(\d+) nodes (\d+) nps", raw)
    require(match is not None, f"bench output mismatch: {raw!r}")
    nodes, nps = int(match.group(1)), int(match.group(2))
    require(nodes == 596579, f"bench nodes {nodes} != 596579")
    require(nps > 0, "bench NPS is not positive")
    return {"nodes": nodes, "nps": nps, "raw": raw}


def validate_smoke(json_path: Path, report_path: Path, suite_path: Path, expected_sha: str) -> dict:
    smoke = json.loads(json_path.read_text())
    report = report_path.read_text(encoding="utf-8", errors="strict")
    with suite_path.open(newline="") as stream:
        rows = list(csv.DictReader(stream))
    frozen_ids = {row["PuzzleId"] for row in rows}
    results = smoke.get("puzzle_results")
    require(isinstance(results, dict) and len(results) == 100, "smoke does not have 100 puzzle results")
    require(len(frozen_ids) == 100 and set(results) == frozen_ids, "smoke PuzzleId set differs from frozen suite")
    require(all(type(value) is bool for value in results.values()), "smoke puzzle results must all be Boolean")
    require(smoke.get("errors") == {}, "smoke errors are nonempty")
    require(smoke.get("engine_name") == "Beagl", "smoke engine identity mismatch")
    require(smoke.get("suite") == "smoke_100", "smoke suite mismatch")
    require(smoke.get("budget") == {"type": "nodes", "value": 25000}, "smoke node budget mismatch")
    require(isinstance(smoke.get("timestamp_utc"), str) and smoke["timestamp_utc"], "smoke timestamp missing")
    summary = smoke.get("summary")
    require(isinstance(summary, dict) and summary.get("total_puzzles") == 100, "smoke summary count mismatch")
    full_solves = sum(results.values())
    full_solve_acc = summary.get("full_solve_acc")
    require(type(full_solve_acc) in (int, float) and math.isclose(full_solve_acc, full_solves / 100, abs_tol=1e-12), "smoke full-solve accuracy differs from Boolean outcomes")
    first_move_acc = summary.get("first_move_acc")
    require(type(first_move_acc) in (int, float) and math.isfinite(first_move_acc) and 0 <= first_move_acc <= 1, "smoke first_move_acc is invalid")
    first_correct = first_move_acc * 100
    require(math.isclose(first_correct, round(first_correct), abs_tol=1e-9), "smoke first-move accuracy is not a count over 100 puzzles")
    require(round(first_correct) >= full_solves, "smoke first-move accuracy is incompatible with full solves")
    move_acc = summary.get("move_acc")
    require(type(move_acc) in (int, float) and math.isfinite(move_acc) and 0 <= move_acc <= 1, "smoke move_acc is invalid")
    for name in ("avg_nps", "total_wall_ms"):
        value = summary.get(name)
        require(type(value) is int and value > 0, f"smoke {name} is invalid")
    expected_buckets = {"by_bracket": {}, "by_theme": {}}
    for row in rows:
        solved = results[row["PuzzleId"]]
        rating = int(row["Rating"])
        require(rating >= 0, "smoke suite rating is negative")
        bracket = "sub-1000" if rating < 1000 else BRACKET_NAMES[min((rating - 1000) // 200, 10)]
        for name, keys in (("by_bracket", (bracket,)), ("by_theme", row["Themes"].split())):
            for key in keys:
                bucket = expected_buckets[name].setdefault(key, {"solved": 0, "total": 0})
                bucket["total"] += 1
                bucket["solved"] += int(solved)
    for name in ("by_bracket", "by_theme"):
        buckets = smoke.get(name)
        require(isinstance(buckets, dict) and buckets, f"smoke {name} buckets missing")
        for bucket in buckets.values():
            require(isinstance(bucket, dict), f"smoke {name} bucket is malformed")
            solved, total = bucket.get("solved"), bucket.get("total")
            require(type(solved) is int and type(total) is int and 0 <= solved <= total, f"smoke {name} bucket counts are invalid")
        require(buckets == expected_buckets[name], f"smoke {name} buckets differ from frozen suite and Boolean outcomes")
    require(smoke.get("git_sha") == expected_sha[:7], "smoke short SHA supporting field mismatch")
    require(report.count(f"Git SHA: `{expected_sha[:7]}`") == 1 and report.strip(), "smoke report identity missing or duplicated")
    canonical = json.dumps(results, sort_keys=True, separators=(",", ":")).encode()
    digest = hashlib.sha256(canonical).hexdigest()
    require(digest == EXPECTED_SMOKE_RESULTS_SHA256, f"smoke per-PuzzleId outcome hash mismatch: {digest}")
    return {
        "puzzle_count": len(results),
        "frozen_id_count": len(frozen_ids),
        "full_solves": full_solves,
        "canonical_puzzle_results_sha256": digest,
        "summary": summary,
        "short_sha_scope": "supporting only; exact identity comes from run/checkout/artifact metadata",
    }


def validate_fastchess(version_path: Path, binary_hash_path: Path, archive_hash_path: Path) -> dict:
    version = version_path.read_text(encoding="utf-8", errors="strict").strip()
    require(version == FASTCHESS_VERSION, f"fastchess version mismatch: {version}")
    binary_hash = binary_hash_path.read_text().split()[0]
    archive_hash = archive_hash_path.read_text().split()[0]
    require(binary_hash == FASTCHESS_BINARY_SHA256, "fastchess binary SHA256 mismatch")
    require(archive_hash == FASTCHESS_ARCHIVE_SHA256, "fastchess archive SHA256 mismatch")
    return {"version": version, "binary_sha256": binary_hash, "archive_sha256": archive_hash}

from __future__ import annotations

import json
from pathlib import Path
import sys
import tempfile
import unittest

SCRIPT_DIR = Path(__file__).resolve().parents[1]
if str(SCRIPT_DIR) not in sys.path:
    sys.path.insert(0, str(SCRIPT_DIR))

from bench_compare.core import (  # noqa: E402
    BenchError,
    InfoReport,
    PositionResult,
    compare_position_results,
    extract_bench_fens,
    parse_info_line,
    parse_official_output,
    timing_validity,
)
from bench_compare.identity import (  # noqa: E402
    ExecutableIdentity,
    identity_class,
    prepare_frozen,
    require_identity_permission,
)
from bench_compare.official import run_official  # noqa: E402
from bench_compare.stats import (  # noqa: E402
    balanced_orders,
    summarize_pairs,
    speed_decision,
)


ROOT = SCRIPT_DIR.parent
FAKE_ENGINE = r'''#!/usr/bin/env python3
import json
from pathlib import Path
import sys
import time

config = json.loads(r"""__CONFIG__""")
if len(sys.argv) > 1 and sys.argv[1] == "bench":
    if config.get("bench_hang"):
        time.sleep(5)
    if config.get("bench_fail"):
        print("deliberate failure", file=sys.stderr)
        raise SystemExit(7)
    if config.get("malformed"):
        print("not a bench result")
        raise SystemExit(0)
    if config.get("empty"):
        raise SystemExit(0)
    print(f"{config.get('official_nodes', 80)} nodes {config.get('nps', 1000)} nps")
    raise SystemExit(0)

for raw in sys.stdin:
    line = raw.strip()
    if not line:
        continue
    if line == "uci":
        if config.get("hang") == "uci":
            time.sleep(5)
        print("id name fake")
        print("uciok", flush=True)
    elif line.startswith("setoption"):
        pass
    elif line == "isready":
        if config.get("hang") == "ready":
            time.sleep(5)
        print("readyok", flush=True)
    elif line == "ucinewgame":
        pass
    elif line.startswith("position "):
        pass
    elif line.startswith("go "):
        if config.get("hang") == "bestmove":
            time.sleep(5)
        parts = line.split()
        depth = int(parts[parts.index("depth") + 1]) if "depth" in parts else 1
        score = config.get("score_delta", 0)
        pv = config.get("pv", "e2e4 e7e5")
        final_nodes = config.get("final_nodes", 2)
        final_time = config.get("final_time", 2)
        seldepth = depth + config.get("seldepth_delta", 0)
        time.sleep(float(config.get("search_sleep", 0.002)))
        print(f"info depth 1 seldepth 1 score cp {score} nodes 1 time 1 nps 1000 pv e2e4", flush=True)
        print(f"info depth {depth} seldepth {seldepth} score cp {score} nodes {final_nodes} time {final_time} nps 1000 pv {pv}", flush=True)
        if config.get("extra_iteration"):
            print(f"info depth {depth + 1} seldepth {seldepth} score cp {score} nodes {final_nodes} time {final_time} nps 1000 pv {pv}", flush=True)
        print(f"bestmove {config.get('bestmove', 'e2e4')}", flush=True)
    elif line == "quit":
        if config.get("hang") == "quit":
            time.sleep(5)
        break
'''


def make_fake_engine(directory: Path, name: str, **config: object) -> Path:
    directory.mkdir(parents=True, exist_ok=True)
    executable = directory / f"{name}.engine"
    executable.write_text(FAKE_ENGINE.replace("__CONFIG__", json.dumps(config)))
    executable.chmod(0o755)
    return executable


def report(
    depth: int = 1,
    nodes: int = 2,
    score: int = 0,
    pv: tuple[str, ...] = ("e2e4",),
    time_ms: int = 1,
    seldepth: int | None = None,
) -> InfoReport:
    return InfoReport(
        depth=depth,
        seldepth=depth if seldepth is None else seldepth,
        score_kind="cp",
        score_value=score,
        nodes=nodes,
        time_ms=time_ms,
        nps=1000,
        pv=pv,
        raw="raw",
    )


def position(index: int = 0, reports: tuple[InfoReport, ...] | None = None, bestmove: str = "e2e4") -> PositionResult:
    return PositionResult(
        index=index,
        fen="8/8/8/8/8/8/4K3/4k3 w - - 0 1",
        reports=reports if reports is not None else (report(),),
        bestmove=bestmove,
        clear_wall_ns=1,
        search_wall_ns=1,
        raw_lines=(),
        commanded_go="go depth 1",
    )


class ParsingTests(unittest.TestCase):
    def test_official_parser_rejects_bad_outputs(self) -> None:
        self.assertEqual(parse_official_output("80 nodes 1000 nps\n").nodes, 80)
        for text in ("", "garbage\n", "0 nodes 1000 nps\n", "80 nodes 1000 nps\nextra\n"):
            with self.subTest(text=text), self.assertRaises(BenchError):
                parse_official_output(text)

    def test_official_process_failures_are_not_samples(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            for name, config in [
                ("failed", {"bench_fail": True}),
                ("malformed", {"malformed": True}),
                ("empty", {"empty": True}),
            ]:
                executable = make_fake_engine(root, name, **config)
                with self.subTest(name=name), self.assertRaises(BenchError):
                    run_official(executable, 4, 1.0, root / f"{name}.log")
                self.assertTrue((root / f"{name}.log").is_file())

    def test_official_timing_labels_derived_values(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            executable = make_fake_engine(Path(temporary), "official", official_nodes=80, nps=1000)
            sample = run_official(executable, 4, 1.0)
            self.assertEqual(sample.derived_reported_ns, 80_000_000)
            self.assertEqual(
                sample.external_minus_derived_ns,
                sample.wall_ns - sample.derived_reported_ns,
            )
            raw = sample.to_dict()
            self.assertNotIn("reported_ns", raw)
            self.assertNotIn("overhead_ns", raw)

    def test_timing_validity_rejects_zero_nonpositive_and_implausible(self) -> None:
        zero = position(reports=(report(time_ms=0),))
        self.assertEqual(timing_validity([zero])["status"], "INCONCLUSIVE_ZERO_TIME")
        no_nodes = position(reports=(report(nodes=0),))
        self.assertEqual(
            timing_validity([no_nodes])["status"], "INCONCLUSIVE_NONPOSITIVE_NODES"
        )
        implausible = position(reports=(report(time_ms=2),))
        self.assertEqual(
            timing_validity([implausible])["status"], "INCONCLUSIVE_IMPLAUSIBLE_TIME"
        )
        plausible = position(reports=(report(time_ms=1),))
        self.assertEqual(timing_validity([plausible])["status"], "OK")

    def test_info_parser_and_semantic_mismatch_fields(self) -> None:
        parsed = parse_info_line(
            "info depth 4 seldepth 7 score mate -3 nodes 123 time 4 nps 1000 pv e2e4 e7e5"
        )
        self.assertEqual(parsed.score_kind, "mate")
        self.assertEqual(parsed.score_value, -3)
        self.assertEqual(parsed.pv, ("e2e4", "e7e5"))
        with self.assertRaises(BenchError):
            parse_info_line("info depth nope")
        base = position(reports=(report(depth=2, nodes=3, score=4, pv=("e2e4", "e7e5")),))
        variants = [
            position(reports=(report(depth=3, nodes=3, score=4, pv=("e2e4", "e7e5")),)),
            position(reports=(report(depth=2, nodes=4, score=4, pv=("e2e4", "e7e5")),)),
            position(reports=(report(depth=2, nodes=3, score=5, pv=("e2e4", "e7e5")),)),
            position(reports=(report(depth=2, nodes=3, score=4, pv=("d2d4",)),)),
            position(reports=(report(depth=2, nodes=3, score=4, pv=("e2e4", "e7e5")),), bestmove="d2d4"),
            position(reports=(report(depth=2, nodes=3, score=4, seldepth=99, pv=("e2e4", "e7e5")),)),
            position(reports=(
                report(depth=2, nodes=3, score=4, pv=("e2e4", "e7e5")),
                report(depth=3, nodes=4, score=4, pv=("e2e4", "e7e5")),
            )),
        ]
        for variant in variants:
            with self.subTest(variant=variant):
                self.assertTrue(compare_position_results([base], [variant]))

    def test_fen_extraction_rejects_wrong_count(self) -> None:
        source = (ROOT / "crates/engine/src/bench.rs").read_text()
        self.assertEqual(len(extract_bench_fens(source)), 40)
        with self.assertRaises(BenchError):
            extract_bench_fens("pub const BENCH_FENS: [&str; 1] = [\"8/8/8/8/8/8/4K3/4k3 w - - 0 1\"];")


class StatisticsAndIdentityTests(unittest.TestCase):
    def test_balanced_orders_and_pair_validation(self) -> None:
        first = balanced_orders(24, "0xA17E2026")
        second = balanced_orders(24, "0xA17E2026")
        self.assertEqual(first, second)
        self.assertEqual(first.count("AB"), 12)
        self.assertEqual(first.count("BA"), 12)
        samples = [
            {"pair": index + 1, "order": order, "a_nodes": 80, "b_nodes": 80, "a_nps": 1000, "b_nps": 1000}
            for index, order in enumerate(first)
        ]
        summary = summarize_pairs(samples, 100, "0xB007A11")
        self.assertEqual(summary["median_paired_b_over_a"], 1.0)
        self.assertEqual(speed_decision(summary, True), "AA_CONTROL_ONLY")
        self.assertEqual(speed_decision(summary, False), "INCONCLUSIVE_INTERVAL_SPANS_1")
        with self.assertRaises(BenchError):
            summarize_pairs(samples[1:], 100, "0xB007A11")
        mismatched = dict(samples[0])
        mismatched["b_nodes"] = 81
        with self.assertRaises(BenchError):
            summarize_pairs([mismatched], 100, "0xB007A11")

    def test_speed_decision_requires_interval_above_one(self) -> None:
        base = {
            "median_paired_b_over_a": 1.01,
            "mean_a_nps": 1000.0,
            "mean_b_nps": 1010.0,
            "bootstrap_95_interval": [1.001, 1.02],
        }
        self.assertEqual(speed_decision(base, False), "PASS_SPEEDUP")
        self.assertEqual(speed_decision(base, False, diagnostic=True), "DIAGNOSTIC_ONLY")
        base["bootstrap_95_interval"] = [0.99, 1.02]
        self.assertEqual(speed_decision(base, False), "INCONCLUSIVE_INTERVAL_SPANS_1")
        base["median_paired_b_over_a"] = 0.99
        base["mean_b_nps"] = 990.0
        self.assertEqual(speed_decision(base, False), "REJECT_SPEED_GATE")

    def test_identity_permission_and_frozen_source_uncertainty(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            first = make_fake_engine(root, "first")
            second = make_fake_engine(root, "second")
            second.write_text(second.read_text() + "# distinct binary\n")
            a = prepare_frozen(ROOT, first)
            b = prepare_frozen(ROOT, second)
            self.assertEqual(identity_class(a, b), "unverified-provenance")
            with self.assertRaises(BenchError):
                require_identity_permission(a, a, False)
            self.assertEqual(require_identity_permission(a, a, True), "byte-identical")
            ref_a = ExecutableIdentity(
                first, "a", "ref-build", "x", "commit", "tree", None, None, None, None,
                provenance_verified=True,
                engine_source_sha256="same",
            )
            ref_b = ExecutableIdentity(
                second, "b", "ref-build", "x", "commit", "tree", None, None, None, None,
                provenance_verified=True,
                engine_source_sha256="same",
            )
            self.assertEqual(identity_class(ref_a, ref_b), "same-source-different-binary")
            ref_c = ExecutableIdentity(
                second, "c", "ref-build", "y", "other", "other-tree", None, None, None, None,
                provenance_verified=True,
                engine_source_sha256="different",
            )
            self.assertEqual(identity_class(ref_a, ref_c), "distinct")


if __name__ == "__main__":
    unittest.main()

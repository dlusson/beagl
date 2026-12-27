import hashlib
import inspect
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest import mock

import bench_compare.acceptance_manifest as acceptance_manifest
import bench_compare.core as core
import bench_compare.rootdraw as rootdraw
import bench_compare.runner as runner
from bench_compare.config import CompareConfig
from bench_compare.core import BenchError, InfoReport, PositionResult, timing_validity
from bench_compare.rootdraw import (
    ROOT_DRAW_REASON,
    RootDrawEvidenceError,
    _exact_engine_depth_command,
    _independent_sparse_board,
    _legal_sparse_move,
    _root_draw_report_signature,
)
from bench_compare.runner import run_uci_workload


ROOT = Path(__file__).resolve().parents[2]
DRAW_FEN = "7k/8/8/8/8/8/8/KB6 w - - 0 1"
STARTPOS = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1"
ACCEPTED_BINARY = "e5f3e40f28da161977ccee3066a8b2c2add72aa809e7c6d2a33fe4cea431d945"
REASON = ROOT_DRAW_REASON
FAKE_DEPTH_ZERO_ENGINE = """#!/usr/bin/env python3
import sys
# Deliberately ignores ucinewgame and position.
for raw in sys.stdin:
    line = raw.strip()
    if line == "uci":
        print("uciok", flush=True)
    elif line == "isready":
        print("readyok", flush=True)
    elif line.startswith("go "):
        print("info depth 0 seldepth 0 score cp 0 nodes 0 time 0 nps 0 pv b1a2", flush=True)
        print("bestmove b1a2", flush=True)
    elif line == "quit":
        break
"""


def info(
    *,
    depth: int = 0,
    seldepth: int = 0,
    score_kind: str = "cp",
    score: int = 0,
    nodes: int = 0,
    time_ms: int = 0,
    nps: int = 0,
    pv: tuple[str, ...] = ("b1a2",),
) -> InfoReport:
    return InfoReport(
        depth=depth,
        seldepth=seldepth,
        score_kind=score_kind,
        score_value=score,
        nodes=nodes,
        time_ms=time_ms,
        nps=nps,
        pv=pv,
        raw="test",
    )


def item(
    *,
    fen: str = DRAW_FEN,
    index: int = 34,
    bestmove: str = "b1a2",
    report: InfoReport | None = None,
    reports: tuple[InfoReport, ...] | None = None,
    search_wall_ns: int = 2_000_000,
    commanded_go: str = "go depth 6",
) -> PositionResult:
    return PositionResult(
        index=index,
        fen=fen,
        reports=reports if reports is not None else (report or info(pv=(bestmove,)),),
        bestmove=bestmove,
        clear_wall_ns=1,
        search_wall_ns=search_wall_ns,
        raw_lines=(),
        commanded_go=commanded_go,
    )


def classify(*positions: PositionResult) -> dict[int, str]:
    """Test-only composition of primitives; production classification is runner-local."""
    classified: dict[int, str] = {}
    for position in positions:
        item = position.canonical()
        reports = item["reports"]
        if len(reports) != 1 or not _root_draw_report_signature(reports[0]):
            continue
        if not _exact_engine_depth_command(item["commanded_go"]):
            continue
        sparse = _independent_sparse_board(item["fen"])
        if sparse is None:
            continue
        board, side = sparse
        bestmove = item["bestmove"]
        if tuple(reports[0]["pv"]) != (bestmove,) or not _legal_sparse_move(
            board, side, bestmove
        ):
            continue
        classified[item["index"]] = REASON
    return classified


def digest(value: object) -> str:
    payload = json.dumps(value, sort_keys=True, separators=(",", ":")).encode()
    return hashlib.sha256(payload).hexdigest()


def manifest_bytes(marker: int = 0) -> bytes:
    return json.dumps({
        "schema": 1,
        "protocol": "platform-first-phase-A",
        "accepted_base": {
            "commits": [f"{marker:040x}"],
            "engine_source_sha256": f"{marker:064x}",
            "binary_sha256": f"{marker + 1:064x}",
        },
        "approved_candidates": [],
    }).encode()


def move_engine(move: str) -> bytes:
    return f"""#!/usr/bin/env python3
import sys
for raw in sys.stdin:
    line = raw.strip()
    if line == "uci":
        print("uciok", flush=True)
    elif line == "isready":
        print("readyok", flush=True)
    elif line.startswith("go "):
        print("info depth 1 seldepth 1 score cp 0 nodes 2 time 1 nps 1000 pv {move}", flush=True)
        print("bestmove {move}", flush=True)
    elif line == "quit":
        break
""".encode()


class Review21Through25RegressionTests(unittest.TestCase):
    def test_canonical_rules_are_pure_and_manual_public_context_stays_inconclusive(self) -> None:
        draw = item()
        canonical = draw.canonical()
        self.assertEqual(canonical["semantic"], draw.semantic())
        self.assertEqual(canonical["timing"], draw.timing())
        self.assertEqual(canonical["raw"], draw.raw())
        self.assertEqual(classify(draw), {34: REASON})
        # The pure rule is not an identity credential or a public evidence path.
        validity = timing_validity((draw,))
        self.assertEqual(validity["status"], "INCONCLUSIVE_ZERO_TIME")
        self.assertEqual(validity["nonpositive_node_indices"], [34])
        self.assertNotIn("nps_exemptions", validity)
        self.assertFalse(hasattr(core, "root_draw_nps_exemptions"))

    def test_root_draw_rounding_bound_is_zero_or_one_only(self) -> None:
        for time_ms in (0, 1):
            with self.subTest(time_ms=time_ms):
                position = item(report=info(time_ms=time_ms))
                self.assertEqual(classify(position), {34: REASON})
                # Primitive eligibility is not a public/manual evidence path.
                self.assertNotEqual(timing_validity((position,))["status"], "OK")
        for time_ms in (-1, 2, 100):
            with self.subTest(time_ms=time_ms):
                position = item(report=info(time_ms=time_ms))
                self.assertEqual(classify(position), {})
                self.assertNotEqual(timing_validity((position,))["status"], "OK")

    def test_abort_timeout_and_signature_mismatches_remain_invalid(self) -> None:
        cases = {
            "static-abort-score": item(
                fen=STARTPOS, bestmove="e2e4", report=info(score=5, pv=("e2e4",))
            ),
            "timeout-non-draw": item(
                fen=STARTPOS, bestmove="e2e4", report=info(time_ms=100, pv=("e2e4",))
            ),
            "non-draw-zero-signature": item(
                fen=STARTPOS, bestmove="e2e4", report=info(pv=("e2e4",))
            ),
            "additional-iteration": item(reports=(info(), info())),
            "pv-bestmove-mismatch": item(report=info(pv=("b1a3",))),
            "nonzero-nps": item(report=info(nps=1)),
            "fifty-move-rook": item(
                fen="7k/8/8/8/8/8/8/KR6 w - - 100 80",
                bestmove="b1a2",
                report=info(pv=("b1a2",)),
            ),
            "checkmate": item(
                fen="7k/6Q1/6K1/8/8/8/8/8 b - - 0 1",
                bestmove="0000",
                report=info(score_kind="mate", pv=()),
            ),
        }
        for name, position in cases.items():
            with self.subTest(name=name):
                self.assertEqual(classify(position), {})
                self.assertNotEqual(timing_validity((position,))["status"], "OK")

    def test_material_and_legal_move_proof_is_independent(self) -> None:
        exempt = (
            item(
                fen="8/8/8/8/4k3/8/4K3/8 w - - 0 1",
                bestmove="e2d2",
                report=info(pv=("e2d2",)),
            ),
            item(
                fen="7k/8/8/8/8/8/8/KN6 w - - 0 1",
                bestmove="b1a3",
                report=info(pv=("b1a3",)),
            ),
            item(
                fen="7k/8/8/8/8/8/8/Kb6 w - - 0 1",
                bestmove="a1b2",
                report=info(pv=("a1b2",)),
            ),
        )
        for position in exempt:
            with self.subTest(fen=position.fen):
                self.assertEqual(classify(position), {34: REASON})
        rejected = (
            item(fen="7k/8/8/8/8/8/8/KBB5 w - - 0 1"),
            item(fen="7k/8/8/8/8/8/8/KR6 w - - 0 1"),
            item(fen="7k/8/8/8/8/8/8/KP6 w - - 0 1"),
            item(fen="7k/8/8/8/8/8/8/KQ6 w - - 0 1"),
            item(
                fen="8/8/8/8/4k3/8/4K3/8 w - - 0 1",
                bestmove="e2e3",
                report=info(pv=("e2e3",)),
            ),
            item(
                fen="8/8/8/8/4k3/8/4K3/8 w - - 0 1",
                bestmove="e2e4",
                report=info(pv=("e2e4",)),
            ),
            item(
                fen="7k/8/8/8/8/8/8/Kb6 w - - 0 1",
                bestmove="a1a2",
                report=info(pv=("a1a2",)),
            ),
            item(
                fen="7k/8/8/8/8/8/2K5/1B6 w - - 0 1",
                bestmove="b1h7",
                report=info(pv=("b1h7",)),
            ),
        )
        for position in rejected:
            with self.subTest(fen=position.fen, bestmove=position.bestmove):
                self.assertEqual(classify(position), {})

    def test_command_u32_depth_and_u64_config_bounds(self) -> None:
        rejected = (
            item(commanded_go="go movetime 0"),
            item(commanded_go="go depth 6 movetime 0"),
            item(commanded_go="go nodes 50000"),
            item(commanded_go="go infinite"),
            item(commanded_go="go depth 0"),
            item(commanded_go="go depth -1"),
            item(commanded_go="go depth 4294967296"),
            item(commanded_go="go depth 999999999999999999999999"),
        )
        for position in rejected:
            with self.subTest(command=position.commanded_go):
                self.assertEqual(classify(position), {})
        for command in ("go depth 1", "go depth 4294967295"):
            with self.subTest(command=command):
                self.assertEqual(classify(item(commanded_go=command)), {34: REASON})
        search_source = (ROOT / "crates/engine/src/search.rs").read_text()
        uci_source = (ROOT / "crates/engine/src/uci.rs").read_text()
        self.assertIn("Depth(u32)", search_source)
        self.assertIn("Nodes(u64)", search_source)
        self.assertIn("depth = tokens.next().and_then(|value| value.parse().ok());", uci_source)
        self.assertIn("SearchLimit::MoveTime(Duration::from_millis(10))", uci_source)

        def config(**changes: object) -> CompareConfig:
            values: dict[str, object] = {
                "root": ROOT,
                "output_dir": ROOT / "results/platform-first/01-bench-tools/test-runs/unused-config",
                "base_binary": Path("engine"),
                "candidate_binary": Path("engine"),
            }
            values.update(changes)
            return CompareConfig(**values)

        config(depth=4294967295, long_depth=4294967295, fixed_nodes=2**64 - 1).validate()
        for changes in (
            {"depth": 4294967296},
            {"long_depth": 4294967296},
            {"depth": True},
            {"long_depth": 6.0},
            {"fixed_nodes": 2**64},
            {"fixed_nodes": 0},
        ):
            with self.subTest(changes=changes), self.assertRaises(BenchError):
                config(**changes).validate()

    def test_halfmove_rights_engine_clocks_and_ascii_digits(self) -> None:
        accepted = (
            item(fen="7k/8/8/8/8/8/8/KB6 w - - 99 80"),
            item(fen="7k/8/8/8/8/8/8/KB6 w - - 0 65535"),
        )
        for position in accepted:
            with self.subTest(fen=position.fen):
                self.assertEqual(classify(position), {34: REASON})
        rejected = (
            item(fen="7k/8/8/8/8/8/8/KB6 w - - 100 80"),
            item(fen="7k/8/8/8/8/8/8/KB6 w K - 0 1"),
            item(fen="7k/8/8/8/8/8/8/KB6 w - a6 0 1"),
            item(fen="7k/8/8/8/8/8/8/KB6 w KQkq - 0 1"),
        )
        for position in rejected:
            with self.subTest(fen=position.fen):
                self.assertEqual(classify(position), {})
        for fen in (
            "7k/8/8/8/8/8/8/KB6 w - - 256 1",
            "7k/8/8/8/8/8/8/KB6 w - - 0 0",
            "7k/8/8/8/8/8/8/KB6 w - - 0 65536",
            "7k/8/8/8/8/8/8/KB6 w - - ０ １",
        ):
            with self.subTest(fen=fen), self.assertRaises(RootDrawEvidenceError):
                classify(item(fen=fen))

    def test_malformed_or_internally_illegal_fen_fails_closed(self) -> None:
        for fen in (
            "8/8/8/8/8/8/4K3/4k3/8 w - - 0 1",
            "8/8/8/8/8/8/4K3/4k3 w - - 0",
            "8/8/8/8/8/8/4KK3/4k3 w - - 0 1",
            "8/8/8/8/8/8/1k6/B6K w - - 0 1",
        ):
            with self.subTest(fen=fen), self.assertRaises(RootDrawEvidenceError):
                classify(item(fen=fen))

    def test_no_manual_credential_and_method_proxy_replay(self) -> None:
        for name in (
            "RootDrawIdentityAuthority",
            "RootDrawWorkloadProof",
            "_issue_workload_proof",
            "_classify_canonical_root_draws",
            "_CONSTRUCTION_TOKEN",
        ):
            self.assertFalse(hasattr(rootdraw, name), name)
        self.assertNotIn(
            "verify_pin", inspect.signature(acceptance_manifest.load_acceptance_manifest).parameters
        )
        original = item()
        stored_digest = digest(original.canonical())

        class Replay:
            index = 35
            fen = DRAW_FEN
            reports = original.reports
            bestmove = original.bestmove
            commanded_go = original.commanded_go
            clear_wall_ns = original.clear_wall_ns
            search_wall_ns = original.search_wall_ns
            raw_lines = original.raw_lines

            def semantic(self) -> dict:
                return original.semantic()

            def timing(self) -> dict:
                return original.timing()

            def raw(self) -> dict:
                return original.raw()

        replay = Replay()
        replay_canonical = PositionResult.canonical(replay)
        self.assertEqual(replay_canonical["index"], 35)
        self.assertNotEqual(digest(replay_canonical), stored_digest)
        self.assertNotEqual(replay_canonical["semantic"], original.semantic())

    def test_public_runner_fake_ignoring_reset_never_gets_exemption(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            for mode in ("no-root", "nonaccepted-root"):
                with self.subTest(mode=mode):
                    executable = root / f"fake-{mode}.py"
                    executable.write_text(FAKE_DEPTH_ZERO_ENGINE)
                    executable.chmod(0o755)
                    digest_bytes = hashlib.sha256(executable.read_bytes()).hexdigest()
                    result = run_uci_workload(
                        executable,
                        digest_bytes,
                        [(34, DRAW_FEN)],
                        lambda _index: "go depth 6",
                        2.0,
                        root / f"{mode}.transcript.log",
                        root / f"{mode}.stderr.log",
                        None if mode == "no-root" else ROOT,
                    )
                    report = result.to_dict()
                    self.assertFalse(report["root_draw_identity"]["verified"])
                    self.assertTrue(report["root_draw_identity"]["executed_identity_verified"])
                    evidence = report["executed_run_evidence"]
                    for field in (
                        "sha256", "device", "inode", "mode", "size",
                        "mtime_ns", "ctime_ns", "nlink",
                    ):
                        self.assertEqual(
                            evidence["descriptor_after"][field],
                            evidence["descriptor_before"][field],
                            field,
                        )
                    self.assertEqual(report["primary_nps_excluded_root_draw_indices"], [])
                    self.assertEqual(report["search_only_nps_status"], "INCONCLUSIVE_ZERO_TIME")
                    self.assertIsNone(report["search_only_nps"])
                    self.assertEqual(len(report["semantics"]), 1)
                    commands = (root / f"{mode}.transcript.log").read_text()
                    self.assertIn("> ucinewgame\n> isready\n", commands)
                    self.assertIn(f"> position fen {DRAW_FEN}\n> go depth 6\n", commands)

    def test_false_accepted_descriptor_digest_fails_before_capture(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            executable = root / "false-digest.py"
            executable.write_text(FAKE_DEPTH_ZERO_ENGINE)
            executable.chmod(0o755)
            transcript = root / "false.transcript.log"
            with self.assertRaises(BenchError):
                run_uci_workload(
                    executable,
                    ACCEPTED_BINARY,
                    [(34, DRAW_FEN)],
                    lambda _index: "go depth 6",
                    2.0,
                    transcript,
                    root / "false.stderr.log",
                    ROOT,
                )
            self.assertTrue(transcript.is_file())
            self.assertNotIn("bestmove", transcript.read_text())

    def test_subclass_command_fen_index_and_reports_are_rejected(self) -> None:
        class CommandLie(str):
            def encode(self, encoding: str = "utf-8", errors: str = "strict") -> bytes:
                return b"go movetime 0"

        class FenLie(str):
            def __format__(self, specification: str) -> str:
                return STARTPOS

        class IndexLie(int):
            pass

        command = CommandLie("go depth 6")
        self.assertEqual(f"{command}", "go depth 6")
        self.assertEqual(command.encode("utf-8"), b"go movetime 0")
        self.assertEqual(json.loads(json.dumps(command)), "go depth 6")
        fen = FenLie(DRAW_FEN)
        self.assertEqual(f"{fen}", STARTPOS)
        self.assertEqual(json.loads(json.dumps(fen)), DRAW_FEN)
        with self.assertRaises(BenchError):
            item(commanded_go=command)
        with self.assertRaises(BenchError):
            item(index=IndexLie(34))
        with self.assertRaises(BenchError):
            item(fen=fen)
        with self.assertRaises(BenchError):
            info(depth=IndexLie(0))

        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            executable = root / "fake.py"
            executable.write_text(FAKE_DEPTH_ZERO_ENGINE)
            executable.chmod(0o755)
            executable_sha = hashlib.sha256(executable.read_bytes()).hexdigest()
            command_transcript = root / "command.transcript.log"
            with self.assertRaises(BenchError):
                run_uci_workload(
                    executable,
                    executable_sha,
                    [(34, DRAW_FEN)],
                    lambda _index: command,
                    2.0,
                    command_transcript,
                    root / "command.stderr.log",
                )
            self.assertNotIn("> go", command_transcript.read_text())
            self.assertNotIn("movetime", command_transcript.read_text())

            connection = runner.UciConnection(
                executable,
                root / "send.transcript.log",
                root / "send.stderr.log",
                expected_sha256=executable_sha,
            )
            try:
                with self.assertRaises(BenchError):
                    connection.send(command)
                self.assertNotIn("go depth", (root / "send.transcript.log").read_text())
                self.assertNotIn("movetime", (root / "send.transcript.log").read_text())
            finally:
                connection.abort()

            for name, indexed in (
                ("fen", [(34, fen)]),
                ("index", [(IndexLie(34), DRAW_FEN)]),
            ):
                with self.subTest(name=name):
                    transcript = root / f"{name}.transcript.log"
                    with self.assertRaises(BenchError):
                        run_uci_workload(
                            executable,
                            executable_sha,
                            indexed,
                            lambda _index: "go depth 6",
                            2.0,
                            transcript,
                            root / f"{name}.stderr.log",
                        )
                    self.assertFalse(transcript.exists())

    def test_popen_pathname_swap_fails_closed_after_binding_child_fd(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            executable = root / "swap-engine.py"
            accepted_bytes = move_engine("e2e4")
            attacker_bytes = move_engine("d2d4")
            executable.write_bytes(accepted_bytes)
            executable.chmod(0o755)
            accepted_sha = hashlib.sha256(accepted_bytes).hexdigest()
            real_popen = runner.subprocess.Popen
            calls: list[dict] = []
            child_hashes: list[str] = []
            attacker = root / "attacker.py"
            attacker.write_bytes(attacker_bytes)
            attacker.chmod(0o755)
            restored = root / "restored.py"

            def swap_during_popen(*args: object, **kwargs: object) -> subprocess.Popen:
                calls.append(dict(kwargs))
                self.assertTrue(str(kwargs["executable"]).startswith("/proc/self/fd/"))
                os.replace(attacker, executable)
                try:
                    process = real_popen(*args, **kwargs)
                    descriptor = kwargs["pass_fds"][0]
                    with open(f"/proc/{process.pid}/fd/{descriptor}", "rb") as child:
                        child_hashes.append(hashlib.sha256(child.read()).hexdigest())
                    return process
                finally:
                    restored.write_bytes(accepted_bytes)
                    restored.chmod(0o755)
                    os.replace(restored, executable)

            transcript = root / "swap.transcript.log"
            with mock.patch.object(runner.subprocess, "Popen", side_effect=swap_during_popen):
                with self.assertRaises(BenchError) as caught:
                    run_uci_workload(
                        executable,
                        accepted_sha,
                        [(0, STARTPOS)],
                        lambda _index: "go depth 1",
                        2.0,
                        transcript,
                        root / "swap.stderr.log",
                    )
            self.assertIn("descriptor changed", str(caught.exception))
            self.assertEqual(child_hashes, [accepted_sha])
            self.assertEqual(len(calls), 1)
            self.assertIn("pass_fds", calls[0])
            self.assertNotIn("bestmove", transcript.read_text())
            self.assertEqual(executable.read_bytes(), accepted_bytes)

    def test_manifest_mid_read_replacement_fails_closed(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            path = root / "acceptance.json"
            original = manifest_bytes(1)
            rogue = manifest_bytes(2)
            path.write_bytes(original)
            replacement = root / "replacement.json"
            real_read = os.read
            replaced = False

            def read_and_replace(descriptor: int, size: int) -> bytes:
                nonlocal replaced
                data = real_read(descriptor, size)
                if not replaced:
                    replaced = True
                    replacement.write_bytes(rogue)
                    os.replace(replacement, path)
                return data

            with mock.patch.object(acceptance_manifest.os, "read", side_effect=read_and_replace):
                with self.assertRaises(acceptance_manifest.AcceptanceManifestError):
                    acceptance_manifest.load_acceptance_manifest(
                        path, expected_sha256=hashlib.sha256(original).hexdigest()
                    )
            self.assertTrue(replaced)

    def test_manifest_mid_parse_replacement_fails_closed(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            path = root / "acceptance.json"
            original = manifest_bytes(1)
            rogue = manifest_bytes(2)
            path.write_bytes(original)
            replacement = root / "replacement.json"
            real_loads = json.loads
            replaced = False

            def parse_and_replace(payload: object) -> object:
                nonlocal replaced
                data = real_loads(payload)
                if not replaced:
                    replaced = True
                    replacement.write_bytes(rogue)
                    os.replace(replacement, path)
                return data

            with mock.patch.object(acceptance_manifest.json, "loads", side_effect=parse_and_replace):
                with self.assertRaises(acceptance_manifest.AcceptanceManifestError):
                    acceptance_manifest.load_acceptance_manifest(
                        path, expected_sha256=hashlib.sha256(original).hexdigest()
                    )
            self.assertTrue(replaced)

    def test_manifest_close_fault_preserves_primary_error(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            path = root / "acceptance.json"
            path.write_bytes(manifest_bytes(2))
            real_close = acceptance_manifest._StableFile.close

            def close_then_fault(reader: object) -> None:
                real_close(reader)
                raise OSError("injected close fault")

            with mock.patch.object(
                acceptance_manifest._StableFile, "close", close_then_fault
            ):
                with self.assertRaises(acceptance_manifest.AcceptanceManifestError) as caught:
                    acceptance_manifest.load_acceptance_manifest(
                        path, expected_sha256=hashlib.sha256(manifest_bytes(1)).hexdigest()
                    )
            self.assertIn("SHA256", str(caught.exception))
            self.assertIn("cleanup also failed", str(caught.exception))
            self.assertIn("injected close fault", str(caught.exception))

    def test_manifest_strict_pin_preserves_only_hash_observation(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            path = root / "acceptance.json"
            original = manifest_bytes(1)
            rogue = manifest_bytes(2)
            path.write_bytes(rogue)
            with self.assertRaises(acceptance_manifest.AcceptanceManifestError) as caught:
                acceptance_manifest.load_acceptance_manifest(
                    path, expected_sha256=hashlib.sha256(original).hexdigest()
                )
            self.assertEqual(
                caught.exception.actual_sha256, hashlib.sha256(rogue).hexdigest()
            )
            link = root / "manifest-link"
            link.symlink_to(path)
            with self.assertRaises(acceptance_manifest.AcceptanceManifestError):
                acceptance_manifest.load_acceptance_manifest(
                    link, expected_sha256=hashlib.sha256(rogue).hexdigest()
                )


if __name__ == "__main__":
    unittest.main()

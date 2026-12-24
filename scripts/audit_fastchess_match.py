#!/usr/bin/env python3
"""Audit a completed fastchess SPRT log, PGN, config, and exact engine binaries."""

import argparse
import collections
import hashlib
import json
import pathlib
import re
import sys

BAD_WORDS = ("illegal", "time loss", "time forfeit", "timeout", "forfeit", "crash", "disconnect", "stall", "error")


def sha256(path):
    digest = hashlib.sha256()
    with open(path, "rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def headers(block):
    return dict(re.findall(r'^\[([A-Za-z0-9_]+) "(.*)"\]$', block, re.MULTILINE))


def candidate_result(pairing, result):
    if pairing == "Candidate vs Base":
        white, black = "Candidate", "Base"
    elif pairing == "Base vs Candidate":
        white, black = "Base", "Candidate"
    else:
        raise ValueError(f"unexpected pairing {pairing!r}")
    if result == "1/2-1/2":
        return "D"
    winner = white if result == "1-0" else black if result == "0-1" else None
    if winner is None:
        raise ValueError(f"unexpected result {result!r}")
    return "W" if winner == "Candidate" else "L"


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--log", required=True)
    parser.add_argument("--pgn", required=True)
    parser.add_argument("--config", required=True)
    parser.add_argument("--candidate", required=True)
    parser.add_argument("--baseline", required=True)
    parser.add_argument("--expected-candidate-sha")
    parser.add_argument("--expected-baseline-sha")
    parser.add_argument("--tc", required=True, help="expected fastchess tc, for example 8+0.08")
    parser.add_argument("--hash-mb", type=int, required=True)
    parser.add_argument("--threads", type=int, required=True)
    parser.add_argument("--concurrency", type=int, required=True)
    parser.add_argument("--elo0", type=float, default=0.0)
    parser.add_argument("--elo1", type=float, default=10.0)
    parser.add_argument("--require-h1", action="store_true")
    args = parser.parse_args()
    for option in ("expected_candidate_sha", "expected_baseline_sha"):
        value = getattr(args, option)
        if value is not None:
            if re.fullmatch(r"[0-9a-fA-F]{64}", value) is None:
                parser.error(f"--{option.replace('_', '-')} must be exactly 64 hexadecimal characters")
            setattr(args, option, value.lower())

    errors = []
    log = pathlib.Path(args.log).read_text()
    pgn = pathlib.Path(args.pgn).read_text()
    config = json.loads(pathlib.Path(args.config).read_text())
    candidate_sha = sha256(args.candidate)
    baseline_sha = sha256(args.baseline)

    print("FASTCHESS SPRT LOG/PGN/CONFIG AUDIT")
    print(f"Candidate: {args.candidate}")
    print(f"Candidate SHA256: {candidate_sha}")
    print(f"Baseline: {args.baseline}")
    print(f"Baseline SHA256: {baseline_sha}")
    if args.expected_candidate_sha is not None and candidate_sha != args.expected_candidate_sha:
        errors.append(f"candidate SHA {candidate_sha} != expected {args.expected_candidate_sha}")
    if args.expected_baseline_sha is not None and baseline_sha != args.expected_baseline_sha:
        errors.append(f"baseline SHA {baseline_sha} != expected {args.expected_baseline_sha}")

    expected_seconds, expected_increment = args.tc.split("+")
    expected_ms = round(float(expected_seconds) * 1000)
    expected_inc_ms = round(float(expected_increment) * 1000)
    if config.get("concurrency") != args.concurrency:
        errors.append(f"config concurrency {config.get('concurrency')} != {args.concurrency}")
    sprt = config.get("sprt", {})
    for key, expected in (("elo0", args.elo0), ("elo1", args.elo1), ("alpha", 0.05), ("beta", 0.05)):
        if sprt.get(key) != expected:
            errors.append(f"config SPRT {key} {sprt.get(key)} != {expected}")
    if sprt.get("model") != "normalized" or not sprt.get("enabled"):
        errors.append(f"config SPRT model/enabled invalid: {sprt}")
    engines = config.get("engines", [])
    if len(engines) != 2:
        errors.append(f"config has {len(engines)} engines instead of 2")
    else:
        for index, (name, path) in enumerate((("Candidate", args.candidate), ("Base", args.baseline))):
            engine = engines[index]
            if engine.get("name") != name or engine.get("cmd") != path:
                errors.append(f"engine {index} identity mismatch: {engine.get('name')} {engine.get('cmd')}")
            options = dict(engine.get("options", []))
            if options.get("Hash") != str(args.hash_mb) or options.get("Threads") != str(args.threads):
                errors.append(f"engine {index} options mismatch: {options}")
            limit = engine.get("limit", {})
            tc = limit.get("tc", {})
            if tc.get("time") != expected_ms or tc.get("increment") != expected_inc_ms or limit.get("nodes") != 0:
                errors.append(f"engine {index} limit mismatch: {limit}")
    opening = config.get("opening", {})
    if not opening.get("file", "").endswith("data/books/UHO_Lichess_4852_v1.epd"):
        errors.append(f"unexpected opening book {opening.get('file')}")
    if config.get("pgn", {}).get("file") != str(pathlib.Path(args.pgn).resolve()):
        errors.append("config PGN path does not match audited PGN")

    started = {}
    start_matches = re.findall(r"^Started game (\d+) of (\d+) \(([^)]+)\)$", log, re.MULTILINE)
    for game_id, total, pairing in start_matches:
        game_id = int(game_id)
        if game_id in started:
            errors.append(f"duplicate started ID {game_id}")
        started[game_id] = (int(total), pairing)
    finished = {}
    terminations = collections.Counter()
    log_census = collections.Counter()
    finish_pattern = re.compile(r"^Finished game (\d+) \(([^)]+)\): (1-0|0-1|1/2-1/2) \{([^}]*)\}$", re.MULTILINE)
    for match in finish_pattern.finditer(log):
        game_id = int(match.group(1))
        pairing, result, termination = match.group(2), match.group(3), match.group(4)
        if game_id in finished:
            errors.append(f"duplicate finished ID {game_id}")
        if game_id not in started:
            errors.append(f"finished ID {game_id} was never started")
        elif started[game_id][1] != pairing:
            errors.append(f"game {game_id} pairing changed between start and finish")
        try:
            outcome = candidate_result(pairing, result)
            log_census[outcome] += 1
        except ValueError as error:
            errors.append(f"game {game_id}: {error}")
        terminations[termination] += 1
        finished[game_id] = (pairing, result, termination)
        lower = termination.lower()
        if any(word in lower for word in BAD_WORDS):
            errors.append(f"game {game_id}: bad termination {termination}")
        if result == "1/2-1/2" and not termination.lower().startswith("draw"):
            errors.append(f"game {game_id}: draw result with non-draw termination {termination}")
        if result == "1-0" and not termination.lower().startswith("white"):
            errors.append(f"game {game_id}: White result with inconsistent termination {termination}")
        if result == "0-1" and not termination.lower().startswith("black"):
            errors.append(f"game {game_id}: Black result with inconsistent termination {termination}")

    unfinished = sorted(set(started) - set(finished))
    missing_ids = sorted(set(range(1, max(finished, default=0) + 1)) - set(finished))
    print(f"Started records: {len(started)}; finished records: {len(finished)}")
    print(f"Started but unfinished at shutdown: {unfinished}")
    print(f"Gaps in finished IDs: {missing_ids}")
    print(f"Finished-log candidate census: {log_census['W']} W / {log_census['L']} L / {log_census['D']} D")
    print("Finished-log termination census:")
    for termination, count in sorted(terminations.items()):
        print(f"  {count} {termination}")

    game_matches = list(re.finditer(r"^Games: (\d+), Wins: (\d+), Losses: (\d+), Draws: (\d+), Points: ([0-9.]+) \(([0-9.]+) %\)$", log, re.MULTILINE))
    elo_matches = list(re.finditer(r"^Elo: ([^,]+), nElo: (.+)$", log, re.MULTILINE))
    ptnml_matches = list(re.findall(r"^Ptnml\(0-2\): (\[[^]]+\])", log, re.MULTILINE))
    llr_matches = list(re.findall(r"^LLR: (.+)$", log, re.MULTILINE))
    if not game_matches:
        errors.append("no final Games statistics found")
        final_stats = None
    else:
        match = game_matches[-1]
        final_stats = {
            "games": int(match.group(1)), "wins": int(match.group(2)),
            "losses": int(match.group(3)), "draws": int(match.group(4)),
            "points": match.group(5), "points_pct": match.group(6),
        }
        print("Final SPRT statistics: " + json.dumps(final_stats, sort_keys=True))
        config_stats = config.get("stats", {}).get("Candidate vs Base")
        if config_stats:
            for log_key, config_key in (("wins", "wins"), ("losses", "losses"), ("draws", "draws")):
                if final_stats[log_key] != config_stats.get(config_key):
                    errors.append(f"final log/config {log_key} mismatch: {final_stats[log_key]} vs {config_stats.get(config_key)}")
            if final_stats["games"] != config_stats["wins"] + config_stats["losses"] + config_stats["draws"]:
                errors.append("config statistics game total is inconsistent")
    if elo_matches:
        print(f"Final Elo/nElo: {elo_matches[-1].group(1)} / {elo_matches[-1].group(2)}")
    if ptnml_matches:
        print(f"Final Ptnml(0-2): {ptnml_matches[-1]}")
    if llr_matches:
        print(f"Final LLR: {llr_matches[-1]}")

    expected_bound = f"[{args.elo0:.2f}, {args.elo1:.2f}]"
    h1 = f"SPRT ({expected_bound}) completed - H1 was accepted" in log
    h0 = f"SPRT ({expected_bound}) completed - H0 was accepted" in log
    print(f"Expected SPRT bound: {expected_bound}")
    print(f"SPRT bound: H1={h1}, H0={h0}; Finished match={'Finished match' in log}")
    if not h1 and not h0:
        errors.append("no completed SPRT bound")
    if args.require_h1 and not h1:
        errors.append("required H1 bound was not accepted")
    if "Finished match" not in log:
        errors.append("fastchess did not print Finished match")
    total_times = re.findall(r"^Total Time: (.+)$", log, re.MULTILINE)
    if total_times:
        print(f"Total Time: {total_times[-1]}")

    blocks = [block for block in re.split(r"(?m)(?=^\[Event )", pgn) if block.strip()]
    pgn_census = collections.Counter()
    result_census = collections.Counter()
    rounds = collections.Counter()
    pgn_terminations = collections.Counter()
    total_plies = 0
    for index, block in enumerate(blocks, 1):
        meta = headers(block)
        for required in ("Round", "White", "Black", "Result", "FEN", "PlyCount", "Termination", "TimeControl"):
            if required not in meta:
                errors.append(f"PGN game {index}: missing {required}")
        result = meta.get("Result", "MISSING")
        result_census[result] += 1
        rounds[meta.get("Round", "MISSING")] += 1
        termination = meta.get("Termination", "MISSING")
        pgn_terminations[termination] += 1
        if meta.get("TimeControl") != args.tc:
            errors.append(f"PGN game {index}: TimeControl {meta.get('TimeControl')} != {args.tc}")
        pairing = f"{meta.get('White')} vs {meta.get('Black')}"
        try:
            pgn_census[candidate_result(pairing, result)] += 1
        except ValueError as error:
            errors.append(f"PGN game {index}: {error}")
        if meta.get("EngineWhiteName") != "Beagl" or meta.get("EngineBlackName") != "Beagl":
            errors.append(f"PGN game {index}: unexpected engine identity")
        lower = termination.lower()
        if any(word in lower for word in BAD_WORDS):
            errors.append(f"PGN game {index}: bad Termination {termination}")
        comments = re.findall(r"\{([^}]*)\}", block)
        for comment in comments:
            if any(word in comment.lower() for word in BAD_WORDS):
                errors.append(f"PGN game {index}: bad movetext comment {comment}")
        try:
            total_plies += int(meta.get("PlyCount", "0"))
        except ValueError:
            errors.append(f"PGN game {index}: invalid PlyCount")
    multiplicity = collections.Counter(rounds.values())
    if any(count > 2 for count in rounds.values()):
        errors.append("a PGN opening round has multiplicity greater than two")
    print(f"PGN games: {len(blocks)}; unique rounds: {len(rounds)}; multiplicity: {dict(sorted(multiplicity.items()))}")
    print(f"PGN result census: {dict(sorted(result_census.items()))}")
    print(f"PGN candidate census: {pgn_census['W']} W / {pgn_census['L']} L / {pgn_census['D']} D")
    print(f"PGN declared plies: {total_plies}")
    print(f"PGN Termination census: {dict(sorted(pgn_terminations.items()))}")
    if len(blocks) != len(finished):
        errors.append(f"PGN/log finished count mismatch: {len(blocks)} vs {len(finished)}")
    if pgn_census != log_census:
        errors.append(f"PGN/log candidate census mismatch: {pgn_census} vs {log_census}")
    if final_stats:
        print("Shutdown reconciliation: final statistics are a bound-time subset; all completed records above include any later shutdown completions.")
        print(f"Completed-minus-final-statistics games: {len(finished) - final_stats['games']}")

    print(f"BAD TERMINATIONS / INTEGRATION ERRORS: {len(errors)}")
    for error in errors:
        print(f"ERROR {error}")
    if errors:
        print("AUDIT FAIL")
        return 1
    print("AUDIT PASS: exact controls/hashes, all completed records, log/PGN agreement, and zero bad terminations")
    return 0


if __name__ == "__main__":
    sys.exit(main())

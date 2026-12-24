# Step 2 verification report

## Scope and implementation

Step 2 turns the verified move generator into a tournament-playable classical engine with iterative deepening, PVS, a triangular PV table, quiescence search with stable MVV-LVA ordering, tapered PeSTO evaluation, an eight-byte transposition table with mate-ply normalization, draw detection, and safe UCI clock management.

The implementation is split into individually pushed branches: legal/material search (`f77e308`, `1144de5`), PeSTO (`98eb656`), quiescence (`cabeed9`), transposition table (`7d12e56`, `a397972`), draw detection (`589ed90`), and basic time management (`a9101f0`). The time-management source was independently reviewed and approved before its fresh SPRT. No Step 3 pruning heuristic is included in this milestone.

Root `AGENTS.md` specifies `MATE_SCORE = 30_000`; that value overrides the older 31,000 example in the Step 2 roadmap. Search remains deterministic and single-threaded. Production engine dependencies remain empty; `shakmaty` is used only by development tests and the temporary external PGN auditors.

## Functional gate results

All functional gates used local `fastchess` with concurrency 5 and normalized pentanomial SPRT bounds `elo0=0, elo1=10`. These Elo values are **relative to the named local opponent**, not absolute CCRL ratings.

| Feature | Control and final result | Actions |
|---|---|---|
| Material search | STC 8+0.08, H1, LLR 2.95; 150 games: 146 W / 0 L / 4 D | `51409817016` Success |
| Tapered PeSTO | H1, LLR 2.95; 310 games: 158 / 62 / 90; Elo +111.24 ± 33.13 | `51411708311` Success |
| Quiescence | H1, LLR 2.96; 154 games: 144 / 1 / 9; Elo +572.55 ± 124.93 | `51413031864` Success |
| Transposition table | Exact-binary H1, LLR 2.95; 378 games: 156 / 75 / 147; Elo +75.62 ± 25.12 | `51416640344` Success |
| Draw detection | Fixed 50,000 nodes, H1, LLR 2.96; 3,914 games: 1,425 / 1,315 / 1,174; Elo +9.77 ± 7.50; nElo +14.19 ± 10.88 | `51460870117` Success |
| Basic time management | STC 8+0.08, H1, LLR 2.95; 192 games: 144 / 25 / 23; Elo +251.78 ± 55.48; nElo +315.42 ± 49.14 | `51468525866` Success, 13m50s |

The accepted draw candidate was `engine-draw-opt1-d4`, SHA256 `141fc03c887777a3fd8a016c484f545f8f1af21c99002fb7a771758b900eea5d`. Its fixed-node Ptnml was `[136, 332, 910, 444, 135]`. All 3,916 completed log/PGN records were audited with zero illegal moves, time losses, crashes, timeouts, disconnects, or stalls; the 3,914-game final statistics plus two shutdown completions are reconciled in `results/step2-draw-opt1-nodes-sprt-final.md` and its audit.

Two timed draw STC attempts were intentionally stopped while inconclusive, after 1,915 and 4,675 games. They are **not passes and not failures** and are not hidden by the accepted fixed-node result. The first time-management candidate was also stopped after 38 games for review findings; it is excluded from evidence. The reported time result comes only from the new reviewed `engine-time-r2-d4` binary and a fresh match.

For the time SPRT, the final 192-game Ptnml was `[1, 3, 21, 18, 53]`. The log/PGN contain 193 completed records: one additional candidate-win shutdown completion gives 145 / 25 / 23 across all completed games, while games 194–197 were started but unfinished. Independent shakmaty replay validated all 193 games and 17,313 plies with zero errors. See `results/step2-time-r2-sprt-final.md`, `results/step2-time-r2-log-audit.txt`, and `results/step2-time-r2-pgn-shakmaty-audit.txt`.

## Hard exit gate

| Requirement | Evidence and result |
|---|---|
| UCI compliance | **40/40 checks pass** in `results/step2-time-r2-precommit-gate.log` and the final milestone gate |
| 1,000-game bullet stability | **1,000 started / 1,000 finished / 1,000 PGN games**, `tc=2+0.02`, Hash 16, Threads 1, concurrency 5; zero crashes, illegal moves, time forfeits/timeouts, errors, disconnects, or stalls. Independent replay covered **102,787 plies with zero errors**. See `results/step2-bullet-log-audit.txt` and `results/step2-bullet-pgn-shakmaty-audit.txt` |
| Deterministic bench | Two final runs both exactly **1,641,869 nodes**, at 986,087 and 992,721 NPS. See `results/step2-final-bench-1.log`, `step2-final-bench-2.log`, and `step2-final-bench-comparison.txt` |
| Historical puzzle baseline | `dev_5500`, **100,000 nodes/move**, five external workers with one engine thread each: 5,500 exact PuzzleId results, 11 brackets of 500, zero errors. First-move accuracy **76.93%**, full-solve **60.80%** (3,344/5,500), move accuracy **82.12%**, average 1,007,242 NPS. See `results/v0.2-classical.json`, `.md`, and `v0.2-classical-audit.txt` |
| Decisive strength result | Fresh STC SPRT against pure depth-4 material: **H1**, final 150 games **149 W / 1 L / 0 D**, LLR **2.97**, nElo **+2113.37 ± 55.60**. Raw Elo was reported as `869.27 +/- nan` because the near-shutout distribution makes that estimate degenerate; the decisive score and normalized SPRT are reported without hiding that caveat. Two additional shutdown wins give 151 / 1 across all 152 completed records. Independent replay covered 5,909 plies with zero errors. See `results/step2-final-material-sprt-log-audit.txt` |
| Mate/stalemate/draw behavior | Targeted tests pass for mate-in-1/2/3 and UCI mate formatting, checkmate priority at halfmove 100, stalemate, insufficient material, exact repetition windows, game threefold, search twofold, perpetual check when down a queen, and threefold avoidance when winning. See `results/step2-final-tactics-draw-allocation-audit.log` |
| Hot-path allocations | `board_movegen_eval_and_search_do_not_allocate` passes with the counting allocator; the complete workspace allocation/oracle suites also pass |
| Release baseline | `data/baselines/engine-v0.2` is byte-identical to the tested release and `engine-time-r2-d4`; SHA256 **`a5df3d55068a72fe485fec60aea38f900cd19fc9718fce6464ea32f73f6fb66b`** |

The final precommit gate passed formatting, Clippy with warnings denied, **98 engine tests**, all bench/integration/Perft/oracle/allocation tests, release bench, and compliance. Deep Perft remains separately gated as in Step 1; Actions run `51468525866` completed the workflow's depth-4/depth-5 debug and depth-6 release Perft steps, release build, compliance, duplicate bench, and puzzle smoke steps with an overall Success result. No required test was relaxed or skipped. Fixed-depth comparison over all 40 bench positions found **0/40** differences in depth, seldepth, nodes, score, PV, or bestmove against both the previous time candidate and accepted draw baseline; only raw time/NPS were excluded.

## Time-management safety review

The clock formula uses wide intermediates for every product, including `3 * increment`, `base * 2`, and `base * 6`. The exact `u64::MAX` remaining/increment regression produces soft and hard limits of `6_148_914_691_236_517_198 ms`. Ordinary exact tests include 1,000/100 ms producing soft/hard 68/228 ms and 100/100 ms producing 26/26 ms.

The UCI receipt timestamp is captured before old-worker join, parsing, and thread setup, then passed through the complete search path. Position history is shared with `Arc` rather than cloned, and `go` parsing does not allocate a token vector. TT construction is confined to non-`go` preparation paths. Panic recovery does not allocate; a missing table produces a legal fallback, or `0000` only for a terminal position. Tests exercise the actual `start_search -> join(Err) -> fallback` path, active-worker `isready`, terminal/nonterminal fallback selection, and an already-expired receipt clock through the full search API. The independent reviewer's final assessment was **APPROVED — no remaining production correctness blocker found** (`results/step2-time-r2-review.md`).

## Repository audit and limitations

- Required opening book, frozen smoke/dev/test suites, puzzle archive, roadmap documents, prior baselines, and all match evidence were retained. Only obsolete temporary `/tmp/beagl-no-tt-r3` source/build directories were removed; see `results/step2-cleanup-audit.log`.
- Last audit: approximately 47 GiB free; `data/` 483 MiB, `results/` 111 MiB, and `target/` 1.2 GiB. Generated target content is reproducible and ignored.
- The modularity guidance aims for files below 400 lines. `search.rs` (428), `uci.rs` (445), `search/draw.rs` (534), and `search/alphabeta.rs` (572) currently exceed that aim, including their tests. They were not artificially truncated; any future split is a separate refactor requiring exact bench-node parity and equal/higher NPS.
- No absolute 1800–2200 CCRL-equivalent rating is claimed. The evidence establishes relative strength against the specified local baselines, puzzle performance, protocol compliance, and stability.
- GitHub PR authentication was unavailable. Branch-push Actions runs were used and checked individually; the literal test-PR workflow remains a process caveat rather than a claimed PR review.

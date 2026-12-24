# Step 2 verification report

## Scope and implementation

Step 2 turns the verified move generator into a tournament-playable classical engine with iterative deepening, PVS, a triangular PV table, quiescence search with stable MVV-LVA ordering, tapered PeSTO evaluation, an eight-byte transposition table with mate-ply normalization, draw detection, and safe UCI clock management.

The implementation is split into individually pushed branches: legal/material search (`f77e308`, `1144de5`), PeSTO (`98eb656`), quiescence (`cabeed9`), transposition table (`7d12e56`, `a397972`), draw detection (`589ed90`), basic time management (`a9101f0`), and the final zero-depth UCI info fix (`475577fe2f7c9c469e9de86c1578db79b83b5905`). The time-management implementation and the later zero-depth diff were independently reviewed before their fresh SPRTs. No Step 3 pruning heuristic is included in this milestone.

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
| Basic time management (historical binary) | STC 8+0.08, H1, LLR 2.95; 192 games: 144 / 25 / 23; Elo +251.78 ± 55.48; nElo +315.42 ± 49.14 | `51468525866` Success, 13m50s |
| Zero-depth UCI info fix (final binary) | Fresh STC 8+0.08 against the accepted draw baseline, H1, LLR 2.95; 210 games: 151 / 34 / 25; Elo +218.43 ± 52.85; nElo +253.31 ± 46.99 | `51482025103` Success, 13m48s |

The accepted draw candidate was `engine-draw-opt1-d4`, SHA256 `141fc03c887777a3fd8a016c484f545f8f1af21c99002fb7a771758b900eea5d`. Its fixed-node Ptnml was `[136, 332, 910, 444, 135]`. All 3,916 completed log/PGN records were audited with zero illegal moves, time losses, crashes, timeouts, disconnects, or stalls; the 3,914-game final statistics plus two shutdown completions are reconciled in `results/step2-draw-opt1-nodes-sprt-final.md` and its audit.

Two timed draw STC attempts were intentionally stopped while inconclusive, after 1,915 and 4,675 games. They are **not passes and not failures** and are not hidden by the accepted fixed-node result. The first time-management candidate was also stopped after 38 games for review findings; it is excluded from evidence.

For the historical time-r2 SPRT, the final 192-game Ptnml was `[1, 3, 21, 18, 53]`. The log/PGN contain 193 completed records: one additional candidate-win shutdown completion gives 145 / 25 / 23 across all completed games, while games 194–197 were started but unfinished. Independent shakmaty replay validated all 193 games and 17,313 plies with zero errors. See `results/step2-time-r2-sprt-final.md`, `results/step2-time-r2-log-audit.txt`, and `results/step2-time-r2-pgn-shakmaty-audit.txt`.

For the final zero-depth-fix SPRT, the final 210-game Ptnml was `[3, 4, 26, 17, 55]`. Those 210 games are exactly all 105 complete opening pairs, and independent pair scoring reproduces that Ptnml. The log/PGN contain 211 completed records: singleton round 105 was one additional candidate-win shutdown completion, giving 152 / 34 / 25 overall. Games 209, 213, 214, and 215 were started but unfinished. Independent shakmaty replay validated all 211 games and 19,197 plies with zero errors. See `results/step2-zero-depth-info-sprt-final.md`, `results/step2-zero-depth-info-sprt-audit.txt`, `results/step2-zero-depth-info-sprt-shutdown-reconciliation.txt`, and `results/step2-zero-depth-info-sprt-pgn-shakmaty-audit.txt`.

## Final-gate compliance postmortem

The first attempted final main gate exposed a real timing-sensitive UCI bug rather than a statistical failure. Fastchess step 36, `Verify info line format is valid after go wtime 100 btime 100`, received only `bestmove a2a3` and no info line. With 100 ms remaining and zero increment, the approved clock formula produced a 1 ms soft limit and 6 ms hard limit; receipt-time setup could consume the soft limit before depth 1 completed, leaving `completed_depth == 0` without a callback. The original failure is preserved in `results/step2-main-final-gate-FAILED-compliance.log` and `results/step2-main-final-gate-FAILED.md`. Three immediate reruns passed, proving timing sensitivity but not correctness; they were not treated as a fix.

Inspection of fastchess v1.8.3 showed that a truthful depth-0 info line with a valid score is accepted; fabricating a completed depth-1 line would not be valid. Commit `475577f` therefore preserves every soft/hard/external-stop/node check and emits exactly one depth-0 report only when no iteration completes. For an ordinary root it uses the static side-to-move evaluation; terminal mate/stalemate and root-draw scores are preserved. The report contains actual seldepth, nodes, elapsed time including the fallback evaluation, NPS, score, and legal fallback PV. It performs no TT operation, forces no iteration, and does not alter completed searches. The existing `/root/time-review` reviewer approved the actual diff with no production findings (`results/step2-zero-depth-info-review.md`).

Local evidence for the fix includes four focused stop/abort/terminal/draw tests with full-TT-snapshot equality, deterministic UCI smoke cases, 5/5 complete compliance runs under simulated CPU load, and three additional final strict compliance runs. Every compliance assertion required exit 0, exactly 40 `Passed` lines, zero `Failed` lines, and the exact marker `Engine passed all compliance checks.` Fixed-depth comparison over all 40 bench positions found **zero unintended semantic differences** against `engine-time-r2-d4`; exactly three intended report additions occurred at indices 31, 32, and 34, all insufficient-material roots that previously emitted no info and now emit one truthful depth-0 `cp 0`, `nodes 0` report with unchanged fallback PV/bestmove. Both binaries' deterministic bench total is **1,641,869 nodes**.

## Hard exit gate

All rows below refer to the **final fix binary**, SHA256 **`45cf13ab44b823cddb436cf4a9e2839742f526041bc41c2d87a26ff03b368473`**, not the superseded time-r2 binary.

| Requirement | Evidence and result |
|---|---|
| UCI compliance | Three final runs each passed **40/40** with exit 0, zero `Failed` lines, and the exact success marker; five loaded runs also passed. See `results/step2-zero-depth-info-final-hard-gate.log` and `results/step2-zero-depth-info-final-compliance-{1,2,3}.log` |
| 1,000-game bullet stability | **1,000 started / 1,000 finished / 1,000 PGN games**, 500 color-reversed pairs, `tc=2+0.02`, Hash 16, Threads 1, concurrency 5; zero crashes, illegal moves, time forfeits/timeouts, errors, disconnects, or stalls. Independent replay covered **100,635 plies with zero errors**. Final identical-binary score was 412 / 439 / 149, not strength evidence. See `results/step2-zero-depth-info-bullet-final.md` and its audits |
| Deterministic bench | Two final runs both exactly **1,641,869 nodes**, at **1,031,850** and **1,034,738 NPS**. See `results/step2-zero-depth-info-final-bench-{1,2}.log` and `results/step2-zero-depth-info-final-hard-gate.log` |
| Historical puzzle baseline | `dev_5500`, **100,000 nodes/move**, five external workers with one engine thread each: 5,500 exact PuzzleId results, 11 brackets of 500, 71 independently checked themes, zero errors. First-move accuracy **76.93%**, full-solve **60.80%** (3,344/5,500), move accuracy **82.12%**, average **1,101,826 NPS**, wall **204,924 ms**. Runner Git SHA `475577f`. See `results/v0.2-classical.json`, `.md`, `v0.2-classical-audit.txt`, and `results/step2-zero-depth-info-dev5500-final.md` |
| Decisive strength result | Fresh STC SPRT against pure depth-4 material: **H1**, final 150 games **149 W / 0 L / 1 D**, LLR **2.98**, nElo **+4255.30 ± 55.60** relative to that weak local baseline. Raw Elo was **`990.27 +/- nan`** because the near-shutout estimate is degenerate; it is not a rating claim. One additional shutdown win gives 150 / 0 / 1 across all 151 completed records. Independent replay covered **5,982 plies with zero errors**. Seven non-fatal PV-continuation warnings were all from the material baseline, none from the candidate, and are separately audited. See `results/step2-zero-depth-info-material-sprt-final.md` and its audits |
| Mate/stalemate/draw behavior | Final targeted filters pass: 13 mate, 2 stalemate, 2 repetition, 1 perpetual, 4 threefold, 4 zero-depth, and 1 winning-side avoidance test. Coverage includes mate-in-1/2/3 and UCI mate formatting, checkmate priority at halfmove 100, insufficient material, exact repetition windows, game threefold, search twofold, perpetual check when down a queen, and threefold avoidance when winning. See `results/step2-zero-depth-info-final-hard-gate.log` |
| Hot-path allocations | Exact `board_movegen_eval_and_search_do_not_allocate` test passes with the counting allocator; the complete workspace allocation/oracle suites also pass |
| Release baseline | `data/baselines/engine-v0.2` is byte-identical to `target/release/engine` and `data/test_bins/engine-zero-depth-info-d4`; SHA256 **`45cf13ab44b823cddb436cf4a9e2839742f526041bc41c2d87a26ff03b368473`**. See `data/baselines/engine-v0.2.sha256` |

The final hard gate passed formatting, Clippy with warnings denied, **100 engine tests**, all non-ignored bench/integration/oracle/allocation workspace tests, targeted tactics/draw/zero-depth tests, release build, two exact benches, and three strict compliance runs. Deep Perft was not relaxed or skipped: Actions run `51482025103` completed with overall **Success in 13m48s**, including the workflow's depth-4/depth-5 debug and depth-6 release Perft steps, release builds, compliance, duplicate benches, and puzzle smoke steps. The saved public run page contains the full fix SHA (`results/step2-zero-depth-info-action-51482025103.md` and `.log.html`).

## Time-management and zero-depth safety review

The clock formula uses wide intermediates for every product, including `3 * increment`, `base * 2`, and `base * 6`. The exact `u64::MAX` remaining/increment regression produces soft and hard limits of `6_148_914_691_236_517_198 ms`. Ordinary exact tests include 1,000/100 ms producing soft/hard 68/228 ms and 100/100 ms producing 26/26 ms.

The UCI receipt timestamp is captured before old-worker join, parsing, and thread setup, then passed through the complete search path. Position history is shared with `Arc` rather than cloned, and `go` parsing does not allocate a token vector. TT construction is confined to non-`go` preparation paths. Panic recovery does not allocate; a missing table produces a legal fallback, or `0000` only for a terminal position. Tests exercise the actual `start_search -> join(Err) -> fallback` path, active-worker `isready`, terminal/nonterminal fallback selection, and an already-expired receipt clock through the full search API.

The later zero-depth fix adds no new clock path and never forces a depth-1 search after expiry. Its focused tests cover a pre-set external stop, an expired receipt clock, a `Nodes(1)` first-iteration abort, checkmate, stalemate, and a nonzero-evaluation 50-move root draw. Callback and `SearchResult` fields match exactly, fallback moves are legal, reported nodes/time/NPS are actual, and full TT snapshots remain unchanged. The original time reviewer approved the time implementation (`results/step2-time-r2-review.md`); the same reviewer subsequently approved the actual zero-depth diff (`results/step2-zero-depth-info-review.md`).

## Repository audit and limitations

- Required opening book, frozen smoke/dev/test suites, puzzle archive, roadmap documents, prior baselines, historical binaries, and all match evidence were retained. The previous puzzle report is preserved as `results/step2-time-r2-dev5500.{json,md}` and the previous `a5df…` binary as `data/test_bins/engine-time-r2-d4`. Cleanup removed only obsolete temporary build/reference directories, including the 18 MB temporary fastchess source clone after diagnosis; see `results/step2-cleanup-audit.log` and `results/step2-zero-depth-info-cleanup-audit.log`.
- Last audit: approximately **46 GiB free**; `data/` 486 MiB, `results/` 121 MiB, and `target/` 1.2 GiB. Generated target content is reproducible and ignored.
- The modularity guidance aims for files below 400 lines. Current `search.rs` is 413 lines, `uci.rs` 445, `search/draw.rs` 534, and `search/alphabeta.rs` 572; focused zero-depth tests are separate in `search/zero_depth_tests.rs` (181 lines). They were not artificially truncated; any future split is a separate refactor requiring exact bench-node parity and equal/higher NPS.
- No absolute 1800–2200 CCRL-equivalent rating is claimed. The evidence establishes relative strength against the specified local baselines, puzzle performance, protocol compliance, and stability. The superseded time-r2 material run's raw **`869.27 +/- nan`** and the final fix run's raw **`990.27 +/- nan`** are both degenerate near-shutout estimates; neither is hidden or treated as a valid absolute Elo.
- GitHub PR authentication was unavailable. Branch-push Actions runs were used and checked individually; the literal test-PR workflow remains a process caveat rather than a claimed PR review.

# Step 1 verification report

## Scope and implementation

Step 1 uses strong `Square`, `Bitboard`, `Move`, `Piece`, and `Color` types; a compact `Copy` board with mailbox and bitboards; deterministic SplitMix64 Zobrist keys; standard FEN; and Copy-Make move application. Public `Board::make_move` debug-asserts that the mover's king is safe. The generator's internal pseudo-move path uses the same state transition and immediately filters with `in_check`, covering pins and en-passant discovered checks.

Magic constants were generated deterministically and are exhaustively checked against independent ray tracing for every relevant occupancy subset on every square. Exact-sized per-square const tables avoid runtime initialization, heap allocation, and `unsafe`. `GenMode::{All, Captures, Quiets}` partitions moves without duplication: captures and all promotions are tactical; all other moves are quiet.

`shakmaty` is an engine **dev-dependency only**. It is not used by production engine code.

## Specification resolutions

- The Step 1 table lists depths 4/5 for several positions while the exit gate says depth 5/6 for all six. The verification suite therefore checks depths 1–6 for every position; no required depth is skipped.
- Published references supply all depth-5 counts and depth 6 for Startpos, Kiwipete, Position 3, Position 4, and Position 6. The cited table does not publish Position 5 depth 6. Stockfish 19 independently established that value as **3,048,196,529** with:

  ```text
  position fen rnbq1k1r/pp1Pbppp/2p5/8/2B5/8/PPP1NnPP/RNBQK2R w KQ - 1 8
  go perft 6
  Nodes searched: 3048196529
  ```

- X-FEN/Chess960 castling rights are outside this standard-chess milestone. Published impossible-check positions remain in the Perft suite, but are not used as shakmaty playout roots when shakmaty rejects them as unreachable.
- Zobrist hashes include an en-passant file whenever the FEN/state has an en-passant square. This matches `shakmaty::EnPassantMode::Always`; incremental and from-scratch hashing use the same policy.
- The 40–100M leaf NPS statement is a performance aim, not a correctness relaxation. The measured Startpos depth-6 baseline is **20,703,309 NPS**. Any later optimization must preserve exact Perft/bench nodes and pass the required NPS comparison.

## Test profiles

`dev` and `test` use optimization level 2 with `debug-assertions = true` and `overflow-checks = true`, keeping mandatory invariants active while making the full oracle suite practical. `bench-debug` inherits release and explicitly enables the same assertions. Release Perft uses the normal release profile.

The depth-4 suite also passed in the original unoptimized development profile in 106.96 seconds. The optimized debug-assertions runs below are still debug verification: `cfg(debug_assertions)` and overflow checks are enabled.

## Evidence

| Gate | Result | Evidence |
|---|---|---|
| Formatting, Clippy, workspace tests | Pass: 41 normal tests; three deep Perft tests executed separately | `results/step1-verification-gate.log` |
| Magic attacks | Every relevant rook/bishop occupancy subset on all 64 squares matches ray tracing | `board::attacks::tests` |
| Standard Perft depths 1–3 | All six positions exact | `crates/engine/tests/perft.rs` |
| Standard Perft depth 4 | All six exact; unoptimized debug 106.96s; optimized debug assertions 4.78s | `results/step1-perft-d4-dev.log`, `results/step1-perft-d4-optimized-debug.log` |
| Standard Perft depth 5 | All six exact; release 22.60s; optimized debug assertions 186.00s | `results/step1-perft-d5-release-preliminary.log`, `results/step1-perft-d5-optimized-debug.log` |
| Startpos Perft depth 6 | 119,060,324 nodes at 20,703,309 NPS | `results/step1-startpos-d6-release.log` |
| All-six Perft depth 6 | **All six exact** in 977.64s; Position 5 matches the independent Stockfish oracle | `results/step1-perft-d6-release.log` |
| Random oracle fuzz | **10,000 games; 1,908,864 plies; zero mismatches** in 12.57s with debug assertions | `results/step1-oracle-fuzz-10000.log` |
| Targeted oracle fuzz | **1,000 positions; zero mismatches** | Same fuzz log |
| Special-move coverage | En passant 166; castles 2,566; N/B/R/Q promotions 1,545 each; underpromotion, both rook-capture directions, and oracle-validated origin/transit/destination castling attacks pass | `crates/engine/tests/shakmaty_fuzz.rs` |
| Hot-path allocations | Zero allocations for All/Captures/Quiets and depth-2 Perft over all 40 bench FENs after warm-up | `crates/engine/tests/allocation.rs` |
| Dependency boundary | Normal engine tree is empty; shakmaty 0.30.3 appears only in dev-dependencies | `results/step1-dependency-tree.log` |
| UCI and deterministic bench | 40/40 compliance checks pass; bench remains exactly 40 nodes; short-run NPS is recorded in the gate log | `results/step1-verification-gate.log` |
| GitHub Actions | Workflow runs shallow tests, full fuzz, deep Perft, compliance, duplicate bench, and puzzle smoke; the milestone tag is created only after green runs | `.github/workflows/ci.yml` |

Every random-fuzz ply compares sorted engine/oracle UCI move lists, check state, complete FEN state, FEN round-trip equality, incremental/from-scratch Zobrist parity, and mandatory debug invariants before both sides play the same deterministically selected move.

An independent read-only review found no production-code issue. Its sole finding concerned three new castling-test FENs that unintentionally gave check to the side not to move; the black king was moved to b8, all three positions were validated against shakmaty, and the reviewer confirmed the finding resolved.

## Repository audit

Module sizes remain below 400 lines. Temporary reference downloads and the Stockfish archive were removed; required books, frozen suites, baseline binaries, roadmap documents, installed tools, and verification logs were retained. Generated `target/` content is reproducible and ignored.

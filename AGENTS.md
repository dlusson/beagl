# AGENTS.md — AI Coding Agent Constitution

Read this file completely before modifying any code in this repository. Every rule below is mandatory. Violations cause silent Elo regressions that are notoriously hard to debug.

---

## 1. Core Engineering Philosophy

- **Correctness first, speed second, cleverness never.**
- **One logical change per branch/PR.** Never bundle multiple search heuristics, pruning tweaks, or refactoring alongside functional changes.
- **Non-functional changes (refactors, SIMD, speedups) MUST be node-identical.** Running `cargo run --release -- bench` before and after must produce the *exact* same `total_nodes` count down to the single node.
- **Functional changes (search, eval, ordering, time management) MUST be proven with SPRT** using `fastchess` before merging.

---

## 2. Architecture & Hot-Path Constraints

1. **Zero heap allocations in the hot path.**
   - Inside `board`, `movegen`, `search`, and `eval`, NEVER allocate `Vec`, `Box`, `String`, `HashMap`, or `format!`.
   - Use fixed-capacity stack buffers (e.g., `MoveList { moves: [Move; 256], len: usize }`).
2. **Use Copy-Make, NOT Make-Unmake.**
   - `Board` must be `Copy + Clone` and kept compact (ideally <= 128–192 bytes).
   - `board.make_move(mv)` copies the board state (or mutates a stack-copied child) rather than maintaining undo stacks for castling rights, en passant, or halfmove clocks.
   - Exception: NNUE accumulators use a pre-allocated fixed stack (`[AccumulatorPair; MAX_PLY + 4]`) indexed by `ply` with incremental push/update, never heap allocated.
3. **Never import `shakmaty` in `crates/engine` production dependencies.**
   - `shakmaty` is strictly a `[dev-dependencies]` oracle for fuzzing/testing (and note its GPL-3.0 license). The engine itself is built from scratch.
4. **No `unsafe` without a safety comment and debug assertion.**
   - Prefer safe indexing or proven bounds checks first.
   - Where `unsafe` is justified (SIMD intrinsics, `get_unchecked` on proven square indices `0..64`, or transmuting aligned embedded NNUE weights), pair it with `debug_assert!(...)` and a `// SAFETY:` explanation.
5. **Deterministic single-threaded search.**
   - With `Threads = 1` and fixed depth or fixed nodes, repeated runs on the same position must always return the exact same node count, score, and best move.
   - Never seed RNG in single-threaded search; never iterate over `HashMap` in search or eval.

---

## 3. Mandatory Debug-Mode Invariants (`#[cfg(debug_assertions)]`)

Every move made during `cargo test` MUST verify:
1. **Bitboard consistency:**
   - Piece bitboards are pairwise disjoint (`(bb[i] & bb[j]) == 0` for `i != j`).
   - Color occupancies equal the union of their respective piece bitboards.
   - Both sides have exactly one king (`king_bb.count_ones() == 1`).
2. **Zobrist hash parity:**
   - Incremental `board.hash` equals `board.compute_hash_from_scratch()`.
3. **Evaluation parity:**
   - In classical mode: incremental PSQT/material values equal fresh recomputation.
   - In NNUE mode: incrementally updated accumulator equals full from-scratch accumulator refresh.
4. **Move legality sanity:**
   - The side that just moved cannot leave its own king in check.

---

## 4. Coding & Rust Style Rules

- **Edition:** Rust 2024 (or latest stable toolchain pinned in `rust-toolchain.toml`).
- **Formatting & Lints:** All code must pass:
  - `cargo fmt --all -- --check`
  - `cargo clippy --workspace --all-targets -- -D warnings`
- **Strong newtypes over raw primitives:**
  - Use `Square(u8)`, `Bitboard(u64)`, `Move(u16)`, `Color`, `Piece`, `Score(i16)` rather than bare `usize`/`i32` everywhere.
- **Explicit integer casts:** Watch for `i16` overflow in evaluation scores, mate scores (`MATE_SCORE = 30_000`), and NNUE `i16 -> i32` widening before multiplication.
- **Keep files modular and focused:** Aim for < 400 lines per module so diffs stay easy to audit.

---

## 5. Mandatory Verification Before Finishing Any Task

Before presenting work as complete, run and report the exact output of:

1. `cargo fmt --all -- --check`
2. `cargo clippy --workspace --all-targets -- -D warnings`
3. `cargo test --workspace` (runs unit tests, debug-mode invariant checks, Perft, and `shakmaty` fuzzing)
4. `cargo run --release -- bench` (record `nodes` and `nps` and compare to `main`)
5. If UCI or search was touched: `fastchess --compliance ./target/release/engine`

If a test fails, fix the root cause—NEVER relax assertions, skip Perft depths, or disable debug invariants to make tests green.

---

## 6. Common LLM Chess-Engine Pitfalls (Double-Check These!)

- **En passant discovered pin:** Capturing en passant removes *two* pawns from the same rank, which can expose the king to a horizontal rook/queen check.
- **Castling through or out of check:** Must verify origin, transit, and destination squares are unattacked, and that castling rights are cleared when a rook is *captured* on its home square (not just when it moves!).
- **Mate score adjustment in TT:** Mate scores stored in the Transposition Table MUST be stored relative to the current node (`score + ply` for positive mate, `score - ply` for negative mate) and converted back on retrieval. Failing to do this breaks checkmate sequences.
- **50-move rule vs. checkmate priority:** If a move delivers checkmate on halfmove clock 100, it is checkmate—NOT a 50-move draw.
- **Threefold repetition in search:** Treat a *twofold* repetition inside the search tree (at least one ply below root) as a draw to prevent search loops, while checking actual threefold repetition against game history.
- **Null Move Pruning in Zugzwang:** Never apply NMP when in check or when the side to move only has king + pawns (no non-pawn material).
- **Lichess puzzle FEN off-by-one:** A Lichess puzzle FEN is the position *before* the opponent's blunder move. Always apply `Moves[0]` first; the engine solves starting at `Moves[1]`.

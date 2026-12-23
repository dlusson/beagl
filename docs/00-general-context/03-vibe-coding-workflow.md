# 03 — The Vibe-Coding Playbook for Chess Engines

Vibe coding a web app is forgiving: if a button breaks, you see it immediately. Vibe coding a chess engine is **deceptively tricky**: an off-by-one bug in Transposition Table depth or a sign flip in piece-square tables will compile cleanly, pass basic tests, play legal chess—and silently cost you **200 Elo**.

This playbook defines the exact workflow that lets a junior engineer + AI coding agent ship fast *without* accumulating hidden Elo bugs.

---

## 1. The Golden Loop (For Every Single Feature)

Never deviate from this 6-step loop:

```text
1. Branch from `main` (git checkout -b feat/null-move-pruning)
2. Record baseline `bench` nodes & NPS on `main`
3. Prompt the AI agent with ONE scoped spec from `01-roadmap-steps/`
4. Run Verification Gate: fmt -> clippy -> cargo test (debug invariants!) -> bench
5. Measure:
   - Refactor/Speed PR? -> Exact same `bench` nodes + higher NPS
   - Strength PR?       -> Run local `fastchess` SPRT vs `main`
6. Merge ONLY if the gate passes. If SPRT fails (H0 accepted), inspect why, fix once, or revert cleanly!
```

---

## 2. How to Prompt Your AI Agent Effectively

### Bad Prompt (Guaranteed Bug Factory)
> "Implement Step 3 search optimizations: add killers, history heuristic, SEE, NMP, RFP, and LMR to my chess engine and make it strong."

**Why this fails:** If Elo drops by -30 or rises by +10 instead of +180, you have *no idea* which of the 6 features has a subtle bug (e.g., NMP gained +70, LMR gained +60, and a broken SEE lost -120).

### Good Prompt (Atomic, Spec-Driven, Verifiable)
> "Read `AGENTS.md` and `01-roadmap-steps/step-03-modern-search-and-pruning.md` Section 3.4 (Reverse Futility Pruning).
> Implement ONLY Reverse Futility Pruning in `crates/engine/src/search/alphabeta.rs` and add its margin constant to `crates/engine/src/search/params.rs`.
> Requirements:
> - Only trigger when `!pv_node && !in_check && depth <= RFP_MAX_DEPTH`.
> - Guard against mate scores (`beta.abs() < MATE_BOUND`).
> - Do not touch move ordering or any other pruning logic.
> - Run `cargo test --workspace` and `cargo run --release -- bench` and report the diff in nodes and NPS."

---

## 3. Diff Review Checklist (What the Human Engineer Must Actually Read)

Even in full vibe coding, spend 2 minutes scanning the agent's diff for these **7 notorious AI chess bugs**:

1. **Perspective / Sign Flips:** Is `eval` returned strictly from the **side-to-move** perspective? (In Negamax, positive ALWAYS means good for the side whose turn it is—never "good for White".)
2. **Mate Score Ply Normalization:** When storing a mate score into the TT, did the agent normalize it relative to root ply (`score + ply` / `score - ply`)?
3. **Alpha-Beta Window Bounds:** Did the agent accidentally prune inside a PV node (`beta - alpha > 1`), or prune when `in_check == true`?
4. **TT Flag Logic:** Are `Exact`, `LowerBound` (beta cutoff / fail-high), and `UpperBound` (fail-low) mapped correctly? Swapping Lower and Upper costs 150+ Elo while still playing valid moves!
5. **Silent `i16` / `i32` Overflow:** Watch `score + margin` when `score == -INFINITY` (`-32000`). Using `i16::MIN` breaks `-score` in Negamax because `-(-32768)` overflows `i16`! Always use `INFINITY = 32_000` (not `32_767`).
6. **Hidden Allocations:** Scan diffs for `.collect::<Vec<_>>()`, `vec![]`, or `String` inside `search/` or `board/`.
7. **Unverified `unsafe`:** Any `unsafe` block must have a `debug_assert!` validating index bounds.

---

## 4. Debugging Silent Elo Drops (When a Patch Should Gain +40 Elo But Fails SPRT)

When a textbook chess heuristic fails SPRT, **do not guess**. Follow this diagnostic ladder:

1. **Check `bench` node count & depth:**
   - Did a pruning patch *increase* nodes per depth or barely change them? Your trigger condition is probably never firing (e.g., inverted boolean).
   - Did nodes drop by 90% and depth skyrocket while losing Elo? You are massively over-pruning (e.g., pruning captures, pruning in check, or wrong sign in margin).
2. **Inspect PGN losses from `fastchess`:**
   - Save failing games (`-pgnout file=debug.pgn`) and open 3 losses in Lichess Analysis Board.
   - Look for patterns: Is the engine blundering mate-in-2? Hanging pieces on the horizon? Losing on time? Repeating winning positions?
3. **Run the Lichess Puzzle Suite (`crates/bench`):**
   - Compare tactical theme deltas against `main`. If `mateIn2` or `quietMove` collapsed by -20 percentage points, you immediately know *what* your patch broke.
4. **Bisect with `perft` / `debug_assertions`:**
   - Run `cargo test` (which executes in debug mode) over 500 random games or a short debug match. If a `debug_assert!` fires on Zobrist hash or accumulator parity, you caught the bug red-handed.
5. **Run a Fixed-Nodes Match (`nodes=50000`):**
   - If a patch **passes** at fixed nodes but **fails** at timed STC (`8+0.08`), the idea is chess-sound—your Rust implementation is just too slow (profile with `cargo flamegraph` or `perf`).

---

## 5. Git Hygiene for Experimentation

- Keep `main` **always releasable, always stronger than the previous tag**.
- Tag milestone versions: `v0.1-movegen`, `v0.2-classical`, `v0.3-modern-search`, `v0.4-nnue-gen1`, etc.
- Save a compiled release binary of each milestone in `data/baselines/` (e.g., `engine-v0.2`, `engine-v0.3`) so you can run **Gauntlet Matches** to measure total cumulative Elo progression across months of development.
- Log failed experiments briefly in `docs/experiments/` so neither you nor the AI agent repeats the same dead end two weeks later.

# Step 2 — Classical Search Core & Tapered PeSTO Evaluation

> **Goal:** Turn the legal move generator into a complete, tournament-playable chess engine (~1800–2200 Elo) with clean alpha-beta search, quiescence search, transposition table, tapered evaluation, and safe time management.
> **Target Elo:** 1800–2200 CCRL-equivalent

---

## 1. Score Representation (`types/score.rs`)

Avoid signed integer overflow in Negamax (`-score` overflows if `score == i16::MIN`!). Use bounded `i16` constants:

```rust
pub const INFINITY: i16 = 32_000;
pub const MATE_SCORE: i16 = 31_000;
pub const MATE_BOUND: i16 = 30_000; // Anything >= MATE_BOUND is a forced mate
pub const DRAW_SCORE: i16 = 0;
```

- Checkmate at `ply`: return `-MATE_SCORE + ply as i16` (prefers shorter mates and delays getting mated).
- Stalemate / 50-move / Repetition / Insufficient Material: return `DRAW_SCORE`.

---

## 2. Evaluation: Tapered PeSTO Piece-Square Tables (`eval/pesto.rs`)

Instead of crude flat material (`P=100, N=300...`), implement **PeSTO (Piece-Square Tables Only)** tapered evaluation right away. It is tiny (~150 lines of Rust), blazing fast, and immediately gives ~300+ Elo over naive material:

- Maintain **two** tables per piece type: `MG_PSQT[piece][sq]` (middlegame) and `EG_PSQT[piece][sq]` (endgame), plus `MG_VALUE[6]` and `EG_VALUE[6]` (publishable public-domain PeSTO tables from Chess Programming Wiki).
- **Game Phase:** Count non-pawn pieces on the board:
  - Knight = 1, Bishop = 1, Rook = 2, Queen = 4 (max phase = `24`, clamped to `0..=24`).
- **Tapered Score:**
  ```rust
  let mg_phase = phase.min(24);
  let eg_phase = 24 - mg_phase;
  let score = (mg_score * mg_phase + eg_score * eg_phase) / 24;
  // Return strictly from side_to_move perspective!
  ```
- **Bonus:** Track `mg_score`, `eg_score`, and `phase` incrementally or compute quickly from piece bitboards. (With bitboards, looping `for sq in bb` takes ~20ns and avoids incremental bugs while you focus on search!)

---

## 3. Core Search Architecture (`search/`)

Implement these components cleanly, testing each one:

### 3.1 Iterative Deepening (`search/mod.rs`)
- Loop `depth = 1..=max_depth`.
- Check time/node stop condition between iterations and every `2048` nodes inside search.
- Track the **Principal Variation (PV)** using a triangular PV table (`pv_table: [[Move; MAX_PLY]; MAX_PLY]`, `pv_len: [usize; MAX_PLY]`) or extract from TT (triangular PV table is much cleaner and immune to TT overwrites!).
- Emit UCI `info depth D seldepth SD score cp S nodes N nps NPS time T pv ...` after every completed iteration.
  - Format mate scores properly as `score mate M` (positive plies/2 rounded up for winning mate, negative for losing mate).
- **Critical safety rule:** Always ensure `best_move` is initialized to at least the first legal move after depth 1 completes so an abrupt `stop` or timeout never outputs `bestmove 0000` when legal moves exist!

### 3.2 Negamax with Alpha-Beta & PVS (`search/alphabeta.rs`)
- Check stop flag every `2048` nodes; unwind cleanly without corrupting TT or `best_move` when aborted (`if self.aborted { return 0; }`).
- **Draw detection (before TT probe, when `ply > 0`):**
  - 50-move rule: `board.halfmove_clock >= 100` (CAREFUL: if the current position is checkmate, checkmate takes priority over 50-move draw! Verify at least one legal move exists before returning `DRAW_SCORE` at `halfmove_clock >= 100`.)
  - Repetition: walk backward through the game + search Zobrist history stack in steps of 2 up to `halfmove_clock`. If the hash appears once inside the search tree (`ply > 0`), return `DRAW_SCORE`; if it appears twice in game history (threefold), return `DRAW_SCORE`.
  - Insufficient material: K vs K, K+N vs K, K+B vs K.
- **Principal Variation Search (PVS):**
  - Search the first move with full window `(-beta, -alpha)`.
  - Search subsequent moves with zero window `(-alpha - 1, -alpha)`. If it beats `alpha` (and `< beta`), re-search with full window `(-beta, -alpha)`.

### 3.3 Quiescence Search (`search/qsearch.rs`)
Eliminates the catastrophic **horizon effect** (where depth 0 stops right after capturing a pawn with a queen):
- Called when `depth <= 0`.
- Compute `stand_pat = eval(board)`.
  - If `stand_pat >= beta`, return `beta` (fail-high cutoff).
  - If `stand_pat > alpha`, `alpha = stand_pat`.
- Generate **captures and queen promotions only** (`CAPTURES_ONLY = true`), ordered by **MVV-LVA** (`victim_value * 16 - attacker_value`).
- *(Optional edge case)*: If `in_check`, either evade all legal moves in QSearch (stronger tactically) or defer to Step 3 check extensions. Never stand-pat when in check!

### 3.4 Transposition Table (`search/tt.rs`)
Fixed-size power-of-2 table (size configured by UCI `Hash` option in MB):

```rust
#[derive(Copy, Clone, Default)]
#[repr(C)]
pub struct TTEntry {
    pub key: u16,        // Upper 16 bits of Zobrist hash (saves RAM -> more entries!)
    pub best_move: Move, // 2 bytes
    pub score: i16,      // 2 bytes (mate-ply normalized!)
    pub depth: u8,       // 1 byte
    pub flag: u8,        // 1 byte: None=0, Exact=1, Lower=2, Upper=3 (+ age bits later)
} // Total: 8 bytes per entry -> 2 million entries per 16 MB!
```

**Mate Score Normalization (Mandatory!):**
```rust
fn score_to_tt(score: i16, ply: usize) -> i16 {
    if score >= MATE_BOUND { score + ply as i16 }
    else if score <= -MATE_BOUND { score - ply as i16 }
    else { score }
}

fn score_from_tt(score: i16, ply: usize) -> i16 {
    if score >= MATE_BOUND { score - ply as i16 }
    else if score <= -MATE_BOUND { score + ply as i16 }
    else { score }
}
```
- Only take an immediate TT cutoff when `!pv_node && entry.depth >= depth` and the flag matches (`Exact`, `Lower && score >= beta`, `Upper && score <= alpha`).
- Even when no cutoff occurs, **always feed `entry.best_move` to move ordering** as the #1 move!

### 3.5 Basic Time Management (`search/time.rs`)
Given `wtime/btime` and `winc/binc`:
- Compute `soft_limit` (checked between iterative deepening depths) and `hard_limit` (checked every 2048 nodes).
- Safe starting formula:
  ```rust
  let overhead = 20; // ms safety buffer for UCI I/O
  let usable_time = our_time.saturating_sub(overhead);
  let base_time = usable_time / 25 + (our_inc * 3) / 4;
  let soft_limit = (base_time * 6) / 10;
  let hard_limit = (base_time * 2).min(usable_time / 3);
  ```

---

## 4. Verification & Benchmarks for Step 2

1. **Mate-in-1 / Mate-in-2 / Mate-in-3 Unit Tests:** Assert the engine finds forced mates and reports accurate `score mate N`.
2. **Stalemate & Repetition Tests:** Assert the engine takes perpetual check when down a queen and avoids 3-fold repetition when up a queen.
3. **1,000-Game Self-Play Stability Test:** Run `fastchess` at `tc=2+0.02` (`engine` vs `engine`) and verify **0 illegal moves, 0 crashes, 0 time forfeits**.
4. **Baseline Lichess Puzzle Run:** Run `crates/bench` on the 5,500-puzzle standard suite at `100,000 nodes/move` and save `v0.2-classical.json` as your historical baseline.
5. **Save Binary Baseline:** Copy release binary to `data/baselines/engine-v0.2`.

---

## 5. Hard Exit Gate (Do Not Proceed to Step 3 Until All Pass)

- [ ] `fastchess --compliance` passes 100%.
- [ ] Zero crashes, timeouts, or illegal moves across 1,000 bullet games.
- [ ] `bench` is 100% deterministic across repeated runs.
- [ ] Step 2 engine decisively beats a pure depth-4 material baseline (and/or plays cleanly against Stockfish `Skill Level 0–5` or Fairy-Stockfish/baseline bots around ~1900–2100 Elo).
- [ ] Baseline puzzle JSON and `v0.2` git tag are recorded.

# Step 3 — Modern Search, Move Ordering & Pruning

> **Goal:** Transform the clean Step 2 engine (~2000 Elo) into a sharp tactical & positional monster (~2450–2800 Elo) using modern search heuristics.
> **STRICT RULE:** Implement **ONE sub-section per Git branch/PR**, and prove **each one individually** with `fastchess` SPRT (`elo0=0, elo1=10`) against `main` before merging!

---

## 1. Implementation Order (Do Not Reorder Randomly)

Search features interact deeply: pruning (LMR, NMP, LMP) only works well **after** move ordering is strong. Follow this exact sequence:

| Order | Feature | Typical Elo Gain | Depends On |
| :--- | :--- | :--- | :--- |
| **3.1** | Staged `MovePicker` + Killer Moves + Quiet History | +80 to +140 | Step 2 |
| **3.2** | Static Exchange Evaluation (SEE) + Capture Ordering | +30 to +60 | 3.1 |
| **3.3** | Aspiration Windows | +15 to +30 | Step 2 |
| **3.4** | Check Extensions | +25 to +50 | Step 2 |
| **3.5** | Reverse Futility Pruning (RFP / Static NMP) | +40 to +80 | Step 2 |
| **3.6** | Null Move Pruning (NMP) | +80 to +140 | 3.5 |
| **3.7** | Late Move Reductions (LMR) | +100 to +180 | 3.1, 3.2 |
| **3.8** | Late Move Pruning (LMP) + Futility Pruning | +20 to +45 | 3.1, 3.7 |
| **3.9** | Improving Heuristic + History Gravity + Countermove/Continuation History | +40 to +80 | 3.1, 3.7 |
| **3.10** | Internal Iterative Reductions (IIR) + Razoring + Singular Extensions | +30 to +70 | 3.6, 3.7 |
| **3.11** | Time Management Scaling (Best-move stability + Node-fraction scaling) | +25 to +50 | 3.3 |

---

## 2. Detailed Engineering Specs per Sub-Step

### 3.1 Staged `MovePicker`, Killers & Quiet History
- **Stages:**
  1. `TTMove` (validate pseudo-legality / legality!)
  2. `GenerateCaptures` -> score by MVV-LVA (upgraded to SEE in 3.2) -> pick best lazily (selection sort, NOT full `slice::sort`!)
  3. `Killer1`, `Killer2` (2 quiet killer slots per ply: `killers: [[Move; 2]; MAX_PLY]`)
  4. `GenerateQuiets` -> score by `history[color][from][to]` (or `[piece][to]`)
  5. `BadCaptures` (once SEE is added in 3.2)
- **History Update on Quiet Beta Cutoff:**
  - Bonus: `bonus = (depth * depth).min(400)` (or gravity formula `entry += bonus - entry * bonus.abs() / MAX_HIST` where `MAX_HIST = 16_384`).
  - **History Malus (Crucial!):** For every quiet move searched *earlier* in this node that did **not** cause a beta cutoff, apply `-bonus`! This single detail is often worth +30 Elo on its own.

### 3.2 Static Exchange Evaluation (`search/see.rs`)
Computes whether a capture sequence on `to_sq` wins or loses material (`see_ge(board, mv, threshold) -> bool`):
- Use standard piece values: `P=100, N=300, B=300, R=500, Q=900, K=20000`.
- Simulate alternating least-valuable-attacker captures using bitboard `attackers_to(sq, occ)` and revealing X-ray sliders (`occ ^= lsb`) after each capture.
- Uses:
  1. Move ordering: Good captures (`see_ge(mv, 0)`) before killers; bad captures after quiets.
  2. QSearch pruning: Skip losing captures (`!see_ge(mv, 0)`) in quiescence search.
  3. Main search SEE pruning at low depths (`depth <= 5`).

### 3.3 Aspiration Windows
- Starting at `depth >= 4`, search with window `[prev_score - delta, prev_score + delta]` (e.g., `delta = 15..25`).
- On fail-low (`score <= alpha`): widen `alpha = (alpha - delta).max(-INFINITY)`, shift `beta = (alpha + beta) / 2`, double `delta`.
- On fail-high (`score >= beta`): widen `beta = (beta + delta).min(INFINITY)`, double `delta`.
- Cap retries before falling back to `(-INFINITY, INFINITY)` to prevent infinite loops.

### 3.4 Check Extensions
- If `in_check` at the current node, extend `depth += 1` (cap at `MAX_PLY - 1`).
- Also check: do **not** enter QSearch while in check (or handle evasions cleanly in QSearch).

### 3.5 Reverse Futility Pruning (RFP / Static Null Move Pruning)
- **Conditions:** `!pv_node && !in_check && depth <= 7 && beta.abs() < MATE_BOUND`.
- **Formula:**
  ```rust
  let margin = 80 * depth as i16; // Reduce margin slightly when `improving` is true (in 3.9)
  if static_eval - margin >= beta {
      return static_eval; // or return (static_eval + beta) / 2
  }
  ```

### 3.6 Null Move Pruning (NMP)
- **Conditions:**
  - `!pv_node && !in_check && depth >= 3`
  - `static_eval >= beta`
  - Side to move has at least one **non-pawn piece** (prevents Zugzwang blunders in K+P endgames!)
  - Previous move was not also a null move (prevents double-null oscillation).
- **Execution:**
  - Make a null move (flip `side_to_move`, clear `ep_square`, update Zobrist hash).
  - Reduction: `R = 3 + depth / 3 + ((static_eval - beta) / 200).min(3)`.
  - Search with zero window `(-beta, -beta + 1)` at `depth - 1 - R`.
  - If `score >= beta`: return `if score >= MATE_BOUND { beta } else { score }` (never return a false mate score from NMP!).

### 3.7 Late Move Reductions (LMR)
The single biggest Elo gainer in modern search.
- Precompute a lookup table at startup:
  ```rust
  // Classic logarithmic formula:
  LMR_TABLE[depth][move_idx] = (0.75 + (depth as f64).ln() * (move_idx as f64).ln() / 2.25) as i32;
  ```
- **Trigger:** `depth >= 3 && moves_searched >= 2` (or `>= 3` in PV nodes) and move is quiet (or bad capture) and `!in_check` and `!gives_check`.
- **Adjustments to reduction `r`:**
  - `-1` if `pv_node`
  - `-1` if killer move
  - `+1` if `!improving`
  - `-history_score / 8192` (reduce well-performing quiet moves less, bad quiet moves more!)
- Clamp `reduced_depth = (depth - 1 - r).clamp(1, depth - 1)`.
- Search zero-window `(-alpha - 1, -alpha)` at `reduced_depth`.
  - If `score > alpha`: re-search zero-window at full `depth - 1`.
  - If still `score > alpha && pv_node`: re-search full window `(-beta, -alpha)` at `depth - 1`.

### 3.8 Late Move Pruning (LMP) & Futility Pruning
- **LMP:** At `!pv_node && !in_check && depth <= 4`, skip remaining quiet moves once `quiet_moves_searched >= 3 + depth * depth` (reduced when `!improving`).
- **Futility Pruning:** At `!pv_node && !in_check && depth <= 5`, skip quiet moves when `static_eval + 100 + 120 * depth <= alpha` (provided at least 1 move has been searched so we don't miss stalemate/checkmate!).

### 3.9 Improving Flag, Continuation History & Capture History
- Store `static_eval` on a `SearchStack[ply]`.
- `improving = !in_check && ply >= 2 && stack[ply].static_eval > stack[ply - 2].static_eval`.
- **Continuation History (1-ply & 2-ply):** Index history by `[prev_piece][prev_to][curr_piece][curr_to]` (1-ply countermove history and 2-ply followup history). Worth +35–60 Elo!
- **Capture History:** Track `[attacker_piece][to_sq][captured_piece_type]` to refine capture ordering beyond raw MVV-LVA.

### 3.10 IIR, Razoring & Singular Extensions
- **IIR (Internal Iterative Reductions):** If `depth >= 4 && tt_move == Move::NULL`, do `depth -= 1`. (Simple 2-line patch, +10–20 Elo.)
- **Razoring:** If `!pv_node && !in_check && depth <= 3 && static_eval + 300 * depth < alpha`, verify with `qsearch(alpha, alpha + 1)`; if `<= alpha`, return it.
- **Singular Extensions:** If `depth >= 8`, TT move exists with `tt_depth >= depth - 3`, `tt_flag != Upper`, and `!is_mate(tt_score)`: search all *other* moves at reduced depth `(depth - 1) / 2` with `s_beta = tt_score - 2 * depth`. If all other moves fail low (`< s_beta`), extend the TT move by `+1` ply!

### 3.11 Smart Time Management
- Track nodes spent on the best move at root (`root_node_fraction = nodes_on_best_move / total_nodes`).
- If `root_node_fraction > 0.85` (one clearly dominant move), scale `soft_limit` down (e.g., `* 0.5`).
- If `best_move` changed on the latest iteration or `score` dropped by > 30 cp, scale `soft_limit` up (e.g., `* 1.5`, capped by `hard_limit`).

---

## 3. Watching Puzzles vs. SPRT in Step 3

> **Important Mental Model:** Adding NMP, RFP, and LMR may **slightly drop** your Lichess puzzle score on `quietMove` or `sacrifice` themes at fixed depth while gaining **+150 Elo in SPRT**. That is completely normal—pruning trades a tiny fraction of tactical completeness for 3–5 extra plies of search depth!
> - Use **SPRT** as the final merge arbiter.
> - Use **Lichess puzzles** to detect catastrophic bugs (e.g., if `mateIn2` drops by 15%, you broke check evasion or mate pruning!).

---

## 4. Hard Exit Gate (Do Not Proceed to Step 4 Until All Pass)

- [ ] Every single sub-step from 3.1 to 3.11 was merged via an individual passing SPRT (`fastchess`).
- [ ] Cumulative gauntlet match: Step 3 (`v0.3`) beats Step 2 (`v0.2`) by **+450 to +650 Elo**.
- [ ] All search constants live cleanly in `crates/engine/src/search/params.rs`.
- [ ] `bench` remains 100% deterministic; zero debug invariant failures.

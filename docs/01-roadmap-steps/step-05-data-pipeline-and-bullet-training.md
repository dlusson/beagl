# Step 5 — Data Pipeline & Bullet NNUE Training

> **Goal:** Build a clean, leak-free training data pipeline (`crates/datagen`) and GPU NNUE trainer (`crates/trainer` powered by `jw1912/bullet`), taking the engine from ~2700 Elo to **3000–3200+ Elo**.
> **Target Elo:** 3000–3200 CCRL-equivalent

---

## 1. Two-Stage Data Strategy

### Path A — Fast Bootstrap (Lichess Stockfish Eval DB)
Best for verifying your entire pipeline in a single weekend:
1. Stream `lichess_db_eval.jsonl.zst` (418M+ positions, CC0) using Rust `zstd` + `serde_json` (never decompress the whole file to disk!).
2. **Strict Filtering Rules (Critical for Strong NNUEs):**
   - Pick the **deepest** evaluation entry (`depth >= 20`, or highest available).
   - **Drop mate scores** (`mate` field present) and extreme blowouts (`|cp| > 2500`).
   - **Drop positions in check** (NNUE evaluates quiet positions; QSearch handles checks/captures).
   - **Drop tactical positions** where the principal variation's first move is a capture or promotion! *(Massive quality boost—otherwise the net learns noisy tactical evals instead of static positional value.)*
   - **Deduplicate** by Zobrist hash (Bloom filter / hash set) and **exclude all FENs** in your Dev and Hidden Test Lichess puzzle suites (anti-leakage!).
   - **Balance game phases** (opening / middlegame / endgame) so the net doesn't overfit to openings.
   - Normalize score strictly from **White's perspective** (check `BulletFormat` / `ChessBoard` spec—Bullet expects side-to-move or White-relative depending on loader; verify explicitly!).
3. Extract **20M–50M clean positions** (~640 MB–1.6 GB in `ChessBoard` 32-byte Bullet binary format).

### Path B — Pure Self-Play Datagen (`crates/datagen/src/selfplay.rs`)
Required for Gen 2+ (and for 100% original Viridithas-style strength):
1. Spawn `N` CPU worker threads running your own engine (`crates/engine` library directly—no UCI pipe overhead!).
2. Start each game from either:
   - 8–9 random legal plies from `startpos` (avoiding immediate checkmate/draw), OR
   - A diverse opening book (`UHO` / `DFRC` / randomized plies).
3. Play moves at a fixed **soft node budget** (e.g., `5,000` to `10,000` nodes/move for fast volume; `20,000–40,000` for higher quality).
4. **Filter positions written to disk:**
   - Skip the random opening plies (first 8–10 plies).
   - Skip positions where the engine is in check.
   - Skip positions where the engine's best move is a capture or promotion (quiet positions only!).
   - Skip extreme scores (`|score| > 3000`).
5. **Adjudicate games** cleanly (e.g., 5 consecutive plies > 2000 cp -> win; 6 consecutive plies < 10 cp after ply 80 -> draw) so you get true **WDL game outcomes** (`1.0` Win, `0.5` Draw, `0.0` Loss) alongside every position's search score!
6. Store in **`viriformat`** (highly compressed game-stream format, ~4–6 bytes/pos) or **`bulletformat::ChessBoard`** (32 bytes/pos, ultra-fast direct loading).
7. **Shuffle thoroughly** before training (`bullet-utils interleave` / block shuffle) — training on unshuffled sequential positions from the same game wrecks gradient stability!

---

## 2. Training with `jw1912/bullet` (`crates/trainer`)

`bullet` (`https://github.com/jw1912/bullet`) trains a 256-hidden NNUE on 50M positions in **10–30 minutes** on a modern consumer GPU (NVIDIA CUDA, AMD ROCm, or Apple Metal).

### Canonical `crates/trainer/src/main.rs` Blueprint
Follow `bullet/examples/simple.rs` with these exact settings for Gen 1:

- **Architecture:** `768 -> 256` (dual perspective) -> `SCReLU` -> `1`.
- **Optimiser:** `AdamW` with weight clipping `[-1.98, 1.98]` (crucial so `i16` quantized weights never overflow!).
- **Loss Function (WDL + Eval Blending):**
  ```text
  target = wdl_weight * game_result + (1 - wdl_weight) * sigmoid(eval_cp / 400.0)
  loss   = (sigmoid(output) - target)^2
  ```
  - For **Lichess Eval DB** (no game outcome): set `wdl_weight = 0.0` (pure eval distillation).
  - For **Self-Play data** (has both search score + game outcome): use `wdl_weight = 0.5` (or schedule `0.2 -> 0.5`). Blending real game outcomes fixes systematic evaluation bias!
- **Learning Rate Schedule:** Cosine decay (e.g., `0.001 -> 0.00001`) over 20–40 superbatches (1 superbatch = `6104 * 16384 ≈ 100M` positions).
- **Quantization Export:**
  ```rust
  .save_format(&[
      SavedFormat::id("l0w").round().quantise::<i16>(255),
      SavedFormat::id("l0b").round().quantise::<i16>(255),
      SavedFormat::id("l1w").round().quantise::<i16>(64),
      SavedFormat::id("l1b").round().quantise::<i16>(255 * 64),
  ])
  ```

---

## 3. Validation Protocol (Never Trust Loss Alone!)

A lower validation loss does **not** guarantee higher Elo (especially if you changed hidden size `H`, which slows NPS!). Always run this 3-step check on every new checkpoint:

1. **Inference Parity Check:** Run 100 FENs through Bullet's float forward pass and your Rust quantized `engine` forward pass; verify correlation $R^2 > 0.999$ and mean abs error < 5 cp.
2. **Speed Check:** Compare `bench` NPS of the new net vs. current `main`.
3. **SPRT Match:** Run `fastchess` STC (`8+0.08`) and LTC (`40+0.4`) against the previous best net (and against Step 3 classical HCE).

---

## 4. Iterative Self-Play Progression Plan

| Net Generation | Data Volume & Source | Hidden Size `H` | Expected Elo |
| :--- | :--- | :--- | :--- |
| **Gen 1** | 25M filtered Lichess evals *or* 50M Step-3 self-play | `256` | ~2950–3050 |
| **Gen 2** | 150M self-play from Gen 1 (8k nodes/move) | `512` | ~3100–3200 |
| **Gen 3** | 400M self-play from Gen 2 (10k–15k nodes/move) + King/Output buckets (Step 6) | `768` or `1024` | ~3250–3350+ |

---

## 5. Hard Exit Gate (Do Not Proceed to Step 6 Until All Pass)

- [ ] `crates/datagen` produces shuffled, filtered, leak-free Bullet-compatible binary datasets.
- [ ] `crates/trainer` runs cleanly end-to-end and exports a quantized `.nnue` file loaded directly by `crates/engine`.
- [ ] Gen 1 NNUE beats Step 3 Classical HCE by **> +150 Elo** in `fastchess` SPRT.
- [ ] Lichess puzzle suite report (`v0.4-nnue.json`) shows clean gains across positional and tactical brackets with zero leakage from dev/test splits.

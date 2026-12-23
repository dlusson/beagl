# Step 6 — Scaling to 3300–3450+ Elo: SMP, SPSA, Buckets & Syzygy

> **Goal:** Squeeze every drop of performance out of modern CPUs and NNUE architectures, turning a strong 3100 Elo engine into a genuine 3300–3450+ powerhouse.
> **Target Elo:** 3250–3450+ CCRL-equivalent

---

## 1. Advanced NNUE Upgrades (Each SPRT-Gated)

Once `(768 -> 256)x2 -> 1` works cleanly, upgrade the architecture incrementally (all natively supported in `jw1912/bullet`'s `progression` examples):

### 1.1 Horizontal Mirroring + King Input Buckets (HalfKA-lite)
- Instead of 1 shared `768` feature table, partition input weights by **own king square** into `K` buckets (e.g., `K = 4`, `8`, or `10` symmetric half-board buckets, mirroring horizontally whenever the king is on files E–H!).
- **Why:** King safety and pawn structure depend radically on whether your king is castled kingside, queenside, or stuck in the center.
- **Engineering detail:** When the king moves across a bucket boundary (or crosses the horizontal mirror line), trigger a full accumulator refresh for that perspective.
- **Finny Tables (Accumulator Cache):** Cache the last accumulator state + piece bitboards per `[perspective][king_bucket][mirrored]`. On a king-bucket refresh, compute only the *delta* (typically 4–8 changed pieces instead of 28) -> cuts refresh cost by 3x–4x!

### 1.2 Output Buckets (8 Material Buckets)
- Replace the single output head (`2H -> 1`) with **8 output heads** (`2H -> 8`), indexed by total piece count:
  `bucket = (piece_count - 2) / 4` (clamped `0..7`).
- **Why:** Essentially **zero** inference overhead (you only evaluate 1 of the 8 output heads at runtime!) while giving the network specialized opening, middlegame, and endgame weights. Usually worth **+25 to +45 Elo** for free!

### 1.3 Pairwise Multiplication / Larger Hidden Layer (`H = 512 -> 1024`)
- Scale `H` up to `512` or `768` once AVX2/NEON SIMD is rock-solid.
- Experiment with Pairwise SCReLU (`SCReLU(x_i) * SCReLU(x_{i + H/2})`) for richer feature interactions.

---

## 2. Lazy SMP Multithreading (`search/smp.rs`)

Enable the UCI `Threads` option using **Lazy SMP** (the universal standard in Stockfish, Viridithas, and Akimbo):

1. **Shared Lockless Transposition Table:**
   - Replace `Vec<TTEntry>` with `Vec<AtomicU64>` (pack the 8-byte `TTEntry` into a single `u64` atomic with `Ordering::Relaxed`—completely race-free and lock-free in Rust!).
   - *(If upgrading to 16-byte TT entries, use XOR-key verification `key ^ data` on two `AtomicU64`s.)*
2. **Thread-Local Searchers:**
   - Every helper thread owns its own `AccumulatorStack`, `HistoryTable`, `Killers`, and `SearchStack` (zero contention!).
   - Only Thread 0 ("main thread") manages time limits, prints UCI `info` lines, and sets the global `stop: AtomicBool`.
3. **Helper Thread Diversity:**
   - Helper threads search the same root position concurrently, naturally diverging via shared TT updates and slight depth/aspiration offsets (e.g., odd helper threads skip depth 1 or vary aspiration deltas slightly).
4. **Verification Gate:**
   - Run `fastchess` **4 Threads vs 1 Thread** at equal wall-clock time (`tc=10+0.1`): must show a strong positive gain (typically **+80 to +130 Elo**).
   - Run ThreadSanitizer / stress tests (`Threads=8` across 500 games) to confirm zero deadlocks or panics.

---

## 3. Automated SPSA Parameter Tuning (`search/params.rs`)

Once your search has 30+ constants (RFP margins, LMR base/divisor, NMP margins, history bonuses, time-management factors), hand-tuning hits a ceiling.

1. Expose all parameters in `search/params.rs` behind a `--features tune` Cargo flag as UCI `option name ... type spin` values.
2. Run **SPSA (Simultaneous Perturbation Stochastic Approximation)** using:
   - **Weather Factory** (`AndyGrant/OpenBench` SPSA runner), OR
   - A lightweight Python SPSA driver wrapping `fastchess` (plays batches of 64–128 fast games between `theta + delta` and `theta - delta`, nudging all 30 parameters simultaneously in the winning direction).
3. Always verify the final tuned parameter set with a fresh **LTC SPRT (`40+0.4`)** against untuned `main` (SPSA typically unlocks **+20 to +50 Elo**!).

---

## 4. Syzygy Endgame Tablebases

Probing 3-4-5-man (and 6-man) Syzygy tablebases gives **perfect endgame play** and serves as the oracle for Step 7's Adversarial Endgame Mining:

- **Licensing Reminder:** `shakmaty-syzygy` is **GPL-3.0-or-later**.
  - If your engine is GPL-3.0, add `shakmaty-syzygy` directly to `crates/engine`.
  - If keeping your engine MIT, bind MIT-licensed **Pyrrhic** via FFI or keep `shakmaty-syzygy` strictly inside offline tools (`crates/datagen`).
- **Two Probing Points:**
  1. **Root DTZ Probe:** If `popcount(occ) <= tb_max_pieces`, filter root moves to only WDL-preserving optimal moves.
  2. **Search WDL Probe:** Inside `alphabeta` when `ply > 0`, `halfmove_clock == 0`, `castling_rights == 0`, and `popcount(occ) <= tb_max_pieces` at `depth >= tb_probe_depth`, return exact TB Win (`+20_000 - ply`), Draw (`0`), or Loss (`-20_000 + ply`) and store in TT.

---

## 5. Continuous Self-Play Improvement Loop

Automate the generational flywheel:
```text
Current Best Engine (Gen N)
  --> Generate 100M–300M filtered self-play positions (CPU farm / overnight runs)
  --> Mix with recent high-quality generations (e.g. 70% Gen N + 30% Gen N-1)
  --> Train Gen N+1 in Bullet (GPU)
  --> Gate with fastchess STC + LTC SPRT
  --> If H1 Accepted: Promote Gen N+1 to main & tag release!
```

---

## 6. Hard Exit Gate (Ready for the Research Lab!)

- [ ] King-bucketed + Output-bucketed NNUE passes LTC SPRT over Gen 1.
- [ ] Lazy SMP shows >= +70 Elo scaling at 4 Threads vs 1 Thread with zero race conditions.
- [ ] SPSA-tuned search parameters pass LTC SPRT.
- [ ] Engine exceeds **3200+ Elo** against established CCRL benchmark opponents (e.g., Stockfish limited versions, older Viridithas/Akimbo/Weiss releases).

# 01 — Project Vision, Strategy & Elo Roadmap

## 1. Mission Statement

Build a **high-Elo UCI chess engine from scratch in Rust**, developed primarily through disciplined AI-assisted engineering ("vibe coding"), with two intertwined goals:

1. **Engineering Goal — Maximum Playing Strength on Consumer CPUs:** Reach **3200–3450+ CCRL-equivalent Elo** using modern alpha-beta search, SIMD-accelerated NNUE evaluation, Bullet GPU training, and Lazy SMP multithreading.
2. **Research Goal — Genuine Differentiation:** Once our conventional engine and automated testing pipeline are rock-solid, turn the repository into an empirical **chess AI & mathematics research lab**—implementing ideas from recent papers (entropy-based search, uncertainty-aware evaluation, adversarial endgame mining, etc.) and proving their value through thousands of games.

---

## 2. Core Architectural Choices (And Why)

### Why Rust?
- Zero-cost abstractions allow clean, strongly typed board/move code (`Bitboard`, `Square`, `Move`) that compiles down to the same machine instructions as C++.
- Ownership and borrow checking prevent memory corruption bugs that plague C++ engines under multithreading (Lazy SMP).
- Built-in cargo workspace tooling, first-class SIMD (`std::arch`), and a thriving chess ecosystem (**Viridithas**, **Akimbo**, **Stormphrax**, **Bullet**, **shakmaty**).

### Why Alpha-Beta + NNUE (instead of MCTS / Leela-style GPU nets)?
- On consumer CPUs, **alpha-beta search + Efficiently Updatable Neural Networks (NNUE)** is overwhelmingly stronger per watt and per millisecond than GPU-heavy MCTS networks.
- NNUE separates responsibilities cleanly:
  - **The Search Tree (Alpha-Beta / PVS)** handles tactics, concrete calculation, checkmates, and move ordering.
  - **The Neural Network (NNUE)** answers one question millions of times per second: *"How good is this quiet position?"*
- Because most chess moves only change 2–4 piece-square features, NNUE updates its first hidden layer incrementally in $O(H)$ additions/subtractions rather than recomputing the entire network.

### Why Build Classical First, Then NNUE?
Do **not** jump straight to neural networks on Day 1.
1. A strong classical engine (~2500–2700 Elo) proves your movegen, search, transposition table, time management, and pruning are bug-free.
2. A classical engine with a bad search + a great NNUE still blunders tactics and plateaus early.
3. Your classical engine is what generates clean self-play games (or validates Lichess data) when you transition to NNUE.

---

## 3. Data Strategy for NNUE (Hybrid vs. Pure Self-Play)

We evaluate data sources across three progressive generations:

| Generation | Data Source | Pros | Cons | Role in Our Plan |
| :--- | :--- | :--- | :--- | :--- |
| **Gen 0 (Bootstrap — Optional)** | Lichess Stockfish Eval DB (`418M+` positions, CC0) | Free, massive, instant jump to ~3000 Elo | Mixed search depths; inherits Stockfish's evaluation style | Fast validation of the entire NNUE + Bullet pipeline |
| **Gen 1 (Self-Play)** | Our own Phase 3 engine generating fixed-node games (`5k–10k` nodes/move) | 100% original; distribution matches our own search tree | Needs CPU hours to generate 50M–200M positions | Establishes an independent, original engine |
| **Gen 2 (Iterative Self-Play + Active Learning)** | Self-play by our Gen $N$ NNUE engine + adversarial endgame mining (`shakmaty-syzygy`) | Directly patches our engine's blind spots; compounds Elo every generation | Requires automated validation loop | Pushes engine from 3100 -> 3400+ Elo |

**Recommendation:** Start with a **small 10M–20M filtered slice of the Lichess Eval DB** strictly to smoke-test your Bullet training pipeline and verify your Rust NNUE inference matches Bullet's float predictions to 99.9%+. Then decide whether to keep bootstrapping with Stockfish-labeled data for maximum speed to 3300+, or switch to pure self-play (like Viridithas) for 100% originality.

---

## 4. High-Level Phased Roadmap

| Step | Focus | Key Features | Aspirational Elo* | Exit Gate |
| :--- | :--- | :--- | :--- | :--- |
| **Step 0** | Harness & CI | Workspace, UCI loop, `bench`, `fastchess` scripts, GHA CI | — | CI green + `fastchess --compliance` passes |
| **Step 1** | Board & Movegen | Bitboards, Magic Bitboards, Copy-Make, Zobrist, Perft | — | 100% Perft pass + 10k-game `shakmaty` fuzz pass |
| **Step 2** | Classical Core | PVS, QSearch, TT, Tapered PeSTO PSQT, time control | 1800–2200 | Zero timeouts/illegal moves in 1,000 bullet games |
| **Step 3** | Modern Search | Killers, History, SEE, Aspiration, NMP, RFP, LMR, LMP | 2450–2800 | Every feature individually passes SPRT (`0, 10`) |
| **Step 4** | NNUE Inference | `(768->256)x2->1`, SCReLU, `i16/i32`, accumulators, SIMD | 2900–3200 | Incremental == Refresh parity + >+150 Elo over Step 3 |
| **Step 5** | Data & Bullet | Data pipeline, Bullet GPU training, WDL+eval loss | 3050–3250 | Reproducible training script + better net passes SPRT |
| **Step 6** | Scaling & Polish | Lazy SMP, SPSA tuning, King/Output buckets, Syzygy | 3250–3450+ | Positive 4T vs 1T scaling + automated self-play loop |
| **Step 7** | Research Lab | Entropy TM, Uncertainty NNUE, Adversarial Endgames | Differentiation | Reproducible experiment logs + public dashboard |

*\*Note: Elo numbers are rough CCRL-style reference targets, not human FIDE ratings. Actual measured Elo depends on opponent pool, time control, and hardware.*

---

## 5. Study List — Standing on the Shoulders of Giants

Before implementing a subsystem, inspect how top open-source projects solve it cleanly:

| Project | Language | What to Study |
| :--- | :--- | :--- |
| **Viridithas** (`cosmobobak/viridithas`) | Rust | Idiomatic Rust engine architecture, clean search, pure self-play NNUE workflow |
| **Akimbo** (`jw1912/akimbo`) | Rust | Minimalist high-Elo Rust engine by the author of Bullet; gold standard for simplicity |
| **Bullet** (`jw1912/bullet`) | Rust | NNUE training library (`bullet_lib`), quantization format, `SCReLU` inference examples |
| **Stockfish** (`official-stockfish/Stockfish`) | C++ | SOTA search heuristics, LMR tables, TT replacement policies, Fishtest methodology |
| **Fastchess** (`Disservin/fastchess`) | C++ | Fast SPRT match runner & UCI compliance checker |
| **Chess Programming Wiki** (`chessprogramming.org`) | Docs | Bitboard tricks, magic bitboards, alpha-beta math, SEE, SPSA |

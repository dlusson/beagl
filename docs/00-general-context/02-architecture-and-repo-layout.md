# 02 — System Architecture & Repository Layout

## 1. Design Goals

An AI-assisted codebase lives or dies by **modularity and low coupling**:
- Each file should have a single, obvious responsibility (< 400 lines where practical).
- Core hot-path crates (`engine`) must have **minimal dependencies** (zero runtime dependencies in Steps 0–4 except optional `rayon`/threads or `shakmaty-syzygy` later).
- Testing, puzzle benchmarking, datagen, and research experiments live in separate workspace crates so they never bloat or slow down the engine binary.

---

## 2. Cargo Workspace Directory Layout

```text
rust-chess/
├── Cargo.toml                        # Workspace manifest + [profile.release] tuning
├── rust-toolchain.toml               # Pin stable Rust version
├── AGENTS.md                         # AI agent rules & invariants
├── README.md                         # Project overview & latest Elo badge
├── .github/
│   ├── pull_request_template.md      # Mandatory PR checklist
│   └── workflows/
│       ├── ci.yml                    # fmt, clippy, test, perft, fuzz, bench, smoke puzzles
│       └── research-digest.yml       # (Step 7) Weekly arXiv/OpenAlex paper scan
├── crates/
│   ├── engine/                       # The actual UCI chess engine (lib + bin)
│   │   ├── Cargo.toml
│   │   └── src/
│   │       ├── main.rs               # CLI dispatch: UCI loop vs `bench` vs `perft`
│   │       ├── lib.rs                # Public API for bench/datagen/tests
│   │       ├── types/
│   │       │   ├── mod.rs
│   │       │   ├── bitboard.rs       # Bitboard(u64) newtype + bit ops
│   │       │   ├── square.rs         # Square(u8) A1=0..H8=63, ranks, files
│   │       │   ├── piece.rs          # Color, PieceType, Piece
│   │       │   ├── mv.rs             # Packed Move(u16) + MoveList([Move; 256])
│   │       │   └── score.rs          # Score(i16), MATE_SCORE, TT score conversion
│   │       ├── board/
│   │       │   ├── mod.rs            # Board struct (Copy), make_move, legality
│   │       │   ├── attacks.rs        # Precomputed pawn/knight/king + Magic Bitboards
│   │       │   ├── movegen.rs        # Legal/pseudo-legal + tactical-only movegen
│   │       │   ├── zobrist.rs        # Compile-time/const PRNG Zobrist keys
│   │       │   ├── fen.rs            # FEN parser & serializer
│   │       │   └── perft.rs          # Perft & divide debugger
│   │       ├── eval/
│   │       │   ├── mod.rs            # Evaluator trait/enum dispatch (HCE vs NNUE)
│   │       │   ├── pesto.rs          # Tapered PeSTO classical evaluation (Step 2-3)
│   │       │   └── nnue/             # (Step 4+)
│   │       │       ├── mod.rs        # Network struct, embedded weights, evaluate()
│   │       │       ├── accumulator.rs# Incremental accumulator stack & refresh
│   │       │       └── simd.rs       # AVX2 / AVX-512 / NEON + scalar fallback
│   │       ├── search/
│   │       │   ├── mod.rs            # Searcher, iterative deepening, aspiration
│   │       │   ├── alphabeta.rs      # PVS, pruning (NMP/RFP/LMR/LMP), extensions
│   │       │   ├── qsearch.rs        # Quiescence search + delta pruning + SEE
│   │       │   ├── tt.rs             # Lockless/atomic Transposition Table
│   │       │   ├── ordering.rs       # MovePicker: TT, MVV-LVA/SEE, killers, history
│   │       │   ├── see.rs            # Static Exchange Evaluation
│   │       │   ├── time.rs           # Hard/soft time bounds & stability scaling
│   │       │   └── params.rs         # Centralized SPSA-tunable search constants
│   │       └── uci.rs                # UCI protocol parser & info printer
│   ├── bench/                        # Lichess puzzle benchmark suite CLI
│   │   ├── Cargo.toml
│   │   └── src/
│   │       ├── main.rs               # CLI: download, filter, run, diff
│   │       ├── puzzle.rs             # CSV parser, opponent-move apply, scoring
│   │       └── report.rs             # JSON + Markdown PR table generator
│   ├── datagen/                      # (Step 5) Self-play & Lichess eval DB filter
│   │   ├── Cargo.toml
│   │   └── src/
│   │       ├── main.rs
│   │       ├── selfplay.rs           # Multithreaded fixed-node game generator
│   │       ├── lichess_eval.rs       # Filter Lichess JSONL eval DB -> Bullet format
│   │       └── format.rs             # BulletFormat / ViriFormat binary writer
│   └── trainer/                      # (Step 5) Bullet NNUE training binary
│       ├── Cargo.toml                # Depends on `bullet_lib`
│       └── src/main.rs
├── scripts/
│   ├── sprt.sh                       # Standard fastchess SPRT runner (STC / LTC / nodes)
│   ├── compliance.sh                 # UCI compliance + smoke test runner
│   └── compare_bench.sh              # Compare `bench` nodes & NPS between two git refs
├── data/                             # .gitignored local books, puzzles, nets, PGNs
│   └── .gitkeep
└── docs/
    ├── experiments/                  # Experiment logs (EXP-001.md, ...)
    └── dashboard/                    # (Step 7) GitHub Pages JSON history & HTML viewer
```

---

## 3. Root `Cargo.toml` Configuration

Performance matters enormously in chess engines. Configure release builds for maximum throughput from Day 1:

```toml
[workspace]
resolver = "2"
members = [
    "crates/engine",
    "crates/bench",
    # Uncomment as you reach Step 5:
    # "crates/datagen",
    # "crates/trainer",
]

[workspace.package]
edition = "2024"
version = "0.1.0"
license = "MIT"

[profile.release]
opt-level = 3
lto = "fat"
codegen-units = 1
panic = "abort"
strip = "symbols"

[profile.bench-debug]
inherits = "release"
debug = true
strip = "none"
```

Always compile locally with native CPU instructions enabled (gives +15–35% NPS via BMI2 `PEXT`, `POPCNT`, `TZCNT`, and AVX2):

```bash
RUSTFLAGS="-C target-cpu=native" cargo build --release -p engine
```

*(Note: Never hardcode `target-cpu=native` in CI release binaries intended for distribution across unknown CPUs; use explicit target features or `.cargo/config.toml` locally.)*

---

## 4. Core Data Flow (Per Move Search)

```text
UCI stdin ("position fen ... moves ... / go wtime ... btime ...")
   │
   ▼
Board Setup + History Stack (Zobrist keys for repetition detection)
   │
   ▼
Iterative Deepening Loop (depth = 1 .. MAX_PLY)
   ├── Aspiration Windows (alpha, beta around prev_score)
   ├── Principal Variation Search (PVS)
   │      ├── Repetition / 50-move / Insufficient Material Check
   │      ├── Transposition Table Probe (cutoff / best move hint)
   │      ├── Static Eval (HCE or NNUE Accumulator)
   │      ├── Pre-move Pruning (RFP, Razoring, Null Move Pruning)
   │      ├── Staged MovePicker (TT Move -> Good Captures -> Killers -> Quiets -> Bad Captures)
   │      ├── Copy-Make Child Board + Incremental NNUE Update
   │      ├── Late Move Pruning (LMP) & Late Move Reductions (LMR)
   │      └── Recursive PVS -> Quiescence Search at depth <= 0
   ├── Update Time Manager (soft bound check, best-move stability / entropy)
   └── Emit UCI `info depth ... score ... nodes ... nps ... pv ...`
   │
   ▼
Emit UCI `bestmove <uci_move>`
```

---

## 5. Key Architectural Decisions Locked In

1. **Copy-Make for `Board`:** Keeps `Board` around 104–128 bytes. Copying 128 bytes on the stack takes ~3–5 nanoseconds (2–4 SIMD vector copies) and eliminates 100% of `unmake_move` state corruption bugs.
2. **Staged Move Generation (`MovePicker`):** In Step 3+, avoid sorting all 40 legal moves when the TT move causes a beta cutoff 85%+ of the time. Yield TT move first, then generate/score captures, then killers, then quiets.
3. **Centralized Tunable Parameters (`search/params.rs`):** Put all magic constants (RFP margin, NMP reduction, LMR base/divisor, aspiration delta, etc.) in one struct so Step 6 SPSA tuning can expose them as UCI options automatically with zero refactoring.
4. **Evaluator Abstraction:** Keep `eval/mod.rs` clean so you can switch between Classical (PeSTO) and NNUE via a Cargo feature flag (`--features classical` vs default `nnue`). This lets you benchmark NNUE directly against your own classical engine in `fastchess`!

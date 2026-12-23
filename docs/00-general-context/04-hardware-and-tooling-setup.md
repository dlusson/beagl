# 04 — Hardware Sizing, Tooling Setup & Licensing

## 1. Hardware Requirements by Phase

You do **not** need a monster server to start. Here is what each phase realistically needs:

| Phase | CPU Requirement | GPU / VRAM Requirement | RAM / Disk |
| :--- | :--- | :--- | :--- |
| **Steps 0–3 (Movegen + Classical + Modern Search)** | Any 4+ core laptop/desktop | None | 8 GB RAM / 2 GB disk |
| **Step 4–5 (NNUE Inference + Bullet Training)** | 4–16 cores for SPRT & datagen | **Recommended:** NVIDIA CUDA (8+ GB VRAM), AMD ROCm, or Apple Silicon Metal (16+ GB unified memory). *No local GPU?* Rent an RTX 4090 / A10G on RunPod/Vast.ai for ~$0.40/hr (a starter net trains in 15–45 mins!). | 16 GB RAM / 30 GB disk (for datasets) |
| **Step 6–7 (SMP + Self-Play + Research Lab)** | 8–32+ cores speeds up datagen & LTC SPRT dramatically | Same GPU for iterative retraining | 32 GB RAM / 100+ GB SSD (if storing 6-man Syzygy or big datasets) |

---

## 2. Installing the Core Toolchain

### 2.1 Rust Toolchain
Install via `rustup` and pin the toolchain in `rust-toolchain.toml`:

```toml
[toolchain]
channel = "stable"
components = ["rustfmt", "clippy"]
```

Verify installation:
```bash
rustc --version
cargo --version
```

### 2.2 Fastchess (Match Runner & SPRT Engine)
`fastchess` (by Disservin) is the modern C++ replacement for `cutechess-cli`. It supports high concurrency, sub-second time controls, pentanomial SPRT, and a built-in UCI compliance checker.

```bash
git clone https://github.com/Disservin/fastchess.git
cd fastchess
make -j            # Linux/macOS with GCC; or `make -j CXX=clang++`
./fastchess --version
# Optional: install globally
sudo make install  # installs to /usr/local/bin/fastchess
```

*(Windows users can download prebuilt binaries from the `Disservin/fastchess` GitHub Releases page or build with MinGW/MSVC.)*

### 2.3 Opening Books (Mandatory for Meaningful SPRT)
Never run engine-vs-engine matches from the standard starting position—engines will play the same 3 games forever and draw 80%+ of them.

Download a **UHO (Unbalanced Human Openings)** or **8moves** EPD book into `data/books/`:
- **Recommended for SPRT:** `UHO_Lichess_4852_v1.epd` (or `UHO_4060_v3.epd`) — biased slightly (+0.80 to +1.20 pawns) so each opening pair played with reversed colors produces decisive wins instead of endless dead draws.
- **Alternative (balanced):** `8moves_v3.pgn` (Stockfish Fishtest classic) or `DFRC` / `Pohl` books.

Always pass `-repeat` (or paired reversed colors) in `fastchess` so both engines play White and Black from every starting FEN!

### 2.4 Profiling Tools (When Optimizing NPS)
- **Linux:** `perf` + `cargo install flamegraph`
- **macOS:** `cargo install flamegraph` (uses DTrace/Instruments) or Xcode Instruments Time Profiler
- **Cross-platform:** `cargo install samply` (opens interactive Firefox Profiler traces—highly recommended!)

### 2.5 Bullet NNUE Trainer (Needed in Step 5)
`jw1912/bullet` is a Rust ML library purpose-built for chess NNUE training with CUDA, ROCm, and Apple Metal backends.

In `crates/trainer/Cargo.toml`:
```toml
[dependencies]
bullet_lib = { git = "https://github.com/jw1912/bullet", package = "bullet_lib" }
```
- **NVIDIA GPU:** Install CUDA Toolkit 12.x (`nvcc --version`).
- **AMD GPU:** Install ROCm / HIP toolkit.
- **Apple Silicon (M1/M2/M3/M4):** Enable Metal backend features per `jw1912/bullet` README.

---

## 3. Lichess Datasets (CC0 Public Domain)

| Dataset | Official URL | Format | Size (Compressed) | Usage |
| :--- | :--- | :--- | :--- | :--- |
| **Puzzles** | `https://database.lichess.org/lichess_db_puzzle.csv.zst` | Zstd CSV | ~250 MB | Step 0–7 tactical & theme benchmark (`crates/bench`) |
| **Evaluations** | `https://database.lichess.org/lichess_db_eval.jsonl.zst` | Zstd JSONL | ~15+ GB | Optional Step 5 Gen-0 NNUE bootstrap data |

Install `zstd` CLI (`apt install zstd` / `brew install zstd`) or use the Rust `zstd` crate to stream directly without decompressing 100+ GB to disk!

---

## 4. Open-Source Licensing Warning (Read Carefully!)

Pay attention to crate licenses before choosing your repository's license:

- **`shakmaty` and `shakmaty-syzygy` are licensed under GPL-3.0-or-later.**
  - If you use `shakmaty` **only in `[dev-dependencies]`** (for test fuzzing and Perft verification), your compiled engine binary does **not** link it, so your engine can remain **MIT** or **Apache-2.0**.
  - If you link `shakmaty-syzygy` directly into your shipped engine binary in Step 6, your combined engine binary must comply with **GPL-3.0** (just like Stockfish, which is GPL-3.0).
  - If you want to keep your engine strictly **MIT**, use an MIT-licensed Syzygy prober (such as **Pyrrhic** via FFI or a clean-room MIT Rust Syzygy implementation) in Step 6 instead of `shakmaty-syzygy`—and still use `shakmaty-syzygy` freely inside offline research/datagen tools.
- **`bullet` (`jw1912/bullet`)** is **MIT licensed**.
- **Lichess databases** are **CC0 (Public Domain)**.

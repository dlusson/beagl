# 04 — GitHub Actions CI & Public Performance Dashboard

## 1. What Runs in GitHub Actions vs. Local / Dedicated Hardware

Public GitHub repositories get free standard Linux runners (4 vCPUs, 16 GB RAM, 6-hour max job duration), subject to GitHub's fair-use policy. Cloud vCPUs are **noisy** (CPU frequency and neighbor load fluctuate), which makes timed matches unreliable.

Split workloads cleanly:

| Workload | GitHub Actions CI | Local / Dedicated Machine | Why |
| :--- | :---: | :---: | :--- |
| `cargo fmt` & `cargo clippy` | Yes | Yes | Fast, deterministic |
| Unit tests + Debug invariants + Perft | Yes | Yes | Catches correctness bugs immediately |
| `shakmaty` 10k-game oracle fuzz | Yes | Yes | Runs in ~5–15 seconds |
| `fastchess --compliance` | Yes | Yes | Guarantees UCI never breaks |
| `bench` node-count check | Yes | Yes | Exact node count is hardware-independent |
| Fixed-node Lichess smoke puzzles (`100`–`500`) | Yes | Yes | Deterministic, immune to cloud CPU jitter |
| Timed STC / LTC `fastchess` SPRT | **No** | **Yes** | Needs stable CPU clocks & high game volume |
| Self-play datagen (50M+ positions) | **No** | **Yes** | Violates GHA fair-use; needs multi-hour CPU |
| Bullet GPU NNUE training | **No** | **Yes** (or Cloud GPU) | GHA free runners have no GPUs |

---

## 2. Reference `.github/workflows/ci.yml`

```yaml
name: Engine CI

on:
  push:
    branches: [main]
  pull_request:

env:
  CARGO_TERM_COLOR: always

jobs:
  verify:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4

      - name: Install Rust toolchain
        uses: dtolnay/rust-toolchain@stable
        with:
          components: rustfmt, clippy

      - uses: Swatinem/rust-cache@v2

      - name: Format & Clippy
        run: |
          cargo fmt --all -- --check
          cargo clippy --workspace --all-targets -- -D warnings

      - name: Unit Tests, Perft & Shakmaty Fuzz (Debug Invariants Active)
        run: cargo test --workspace

      - name: Build Release Binaries
        run: cargo build --release --workspace

      - name: Run Deterministic Bench
        run: |
          ./target/release/engine bench | tee bench_output.txt

      - name: Smoke Lichess Puzzle Benchmark (Fixed Nodes)
        run: |
          ./target/release/bench run             --engine ./target/release/engine             --suite crates/bench/fixtures/smoke_100.csv             --nodes 25000             --threads 4             --output smoke_results.json

      - name: Upload Benchmark Artifacts
        uses: actions/upload-artifact@v4
        with:
          name: ci-bench-${{ github.sha }}
          path: |
            bench_output.txt
            smoke_results.json
```

*(Optional enhancement: Build/cache `fastchess` in CI to also run `fastchess --compliance ./target/release/engine` and post a PR comment comparing `smoke_results.json` against `main`!)*

---

## 3. Public GitHub Pages Performance Dashboard

Track the entire evolution of your engine from Step 2 (`~1900 Elo`) to Step 7 (`3400+ Elo`) automatically in `docs/dashboard/`:

### Data File (`docs/dashboard/history.json`)
Append one record on every tagged release or major merge:

```json
[
  {
    "version": "v0.2.0-classical",
    "git_sha": "1a2b3c4",
    "date": "2027-01-15",
    "estimated_elo": 2050,
    "elo_error_bar": 18,
    "bench_nodes": 12450890,
    "bench_nps": 3420000,
    "puzzle_dev_full_acc": 0.482,
    "puzzle_by_bracket": { "1000-1199": 0.96, "2000-2199": 0.54, "2600-2799": 0.19 },
    "puzzle_by_theme": { "fork": 0.78, "quietMove": 0.34, "mateIn3": 0.61 },
    "nnue_arch": "none (PeSTO)",
    "notes": "Baseline classical search + PeSTO tapered eval"
  }
]
```

### Static Frontend (`docs/dashboard/index.html`)
Host directly on **GitHub Pages** (zero backend needed, pure HTML + Chart.js + chessboard.js / chessground):
- **Chart 1:** Estimated Elo progression over commits/versions (with confidence bands).
- **Chart 2:** Lichess puzzle accuracy heatmap by rating bracket across versions.
- **Chart 3:** Tactical theme radar/bar chart comparing any two selected versions.
- **Chart 4:** `bench` NPS and net parameter size over time.
- **Interactive Failure Inspector:** Click any newly failed or hardest solved `PuzzleId` to step through the FEN + engine move vs. Stockfish solution on an interactive board!

---

## 4. Optional Phase 5/6 Upgrade: Mini-OpenBench

If you recruit friends or add 2–3 spare machines/VPS workers later, deploy **OpenBench** (`AndyGrant/OpenBench`):
- Supports `fastchess` natively.
- Automates STC/LTC SPRT queues, SPSA parameter tuning, and live Elo dashboards across distributed volunteer workers.
- Your `bench` CLI format (`<nodes> nodes <nps> nps`) from Step 0 is already 100% OpenBench-compatible out of the box!

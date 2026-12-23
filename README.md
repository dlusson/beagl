# Beagl

Beagl is a from-scratch Rust UCI chess engine developed through the verified CPU-only roadmap in `docs/`. Steps 0–3 cover the harness, legal move generation, classical search, and modern pruning; NNUE/GPU work is intentionally out of scope for this phase.

## Current status

- **Step 0 (complete):** Cargo workspace, deterministic UCI/bench harness, puzzle runner, local match scripts, and GitHub Actions CI. Actions passes formatting, Clippy, 17 tests, release builds, all 40 UCI compliance checks, duplicate 40-node bench runs, and the 100-puzzle JSON/Markdown smoke benchmark.
- **Step 1 (next):** Legal Copy-Make move generation, bitboards, FEN/Zobrist, Perft, and oracle fuzzing. The current search remains an explicit placeholder until then; classical search arrives in Step 2.

## Build and verify

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --release --workspace
./target/release/engine bench
fastchess --compliance ./target/release/engine
```

The engine binary is `target/release/engine`; the puzzle benchmark binary is `target/release/bench`.

## Puzzle benchmark

```bash
./target/release/bench run \
  --engine ./target/release/engine \
  --suite crates/bench/fixtures/smoke_100.csv \
  --nodes 25000 \
  --threads 2 \
  --output results/smoke.json

./target/release/bench diff \
  --base results/base.json \
  --candidate results/candidate.json \
  --markdown
```

Build frozen smoke/dev/test suites from a local Lichess `.csv.zst` archive:

```bash
./target/release/bench build-suites \
  --input data/lichess_db_puzzle.csv.zst \
  --out-dir data/puzzles \
  --seed 42
```

The generator uses deterministic reservoir sampling, `Popularity >= 80`, and disjoint puzzle IDs and position hashes across suites. RD caps are 80 through 2400–2599, 100 for 2600–2999, and 150 for 3000+: the current Lichess dump has only 667 puzzles at 2600–2799 and none above 2800 under the original `RD <= 80, Popularity >= 80` filters, so those exact quotas are otherwise impossible. `suite_manifest.json` records the caps and eligible counts. The smoke specification's per-bracket counts also cannot total exactly 100 across 11 brackets, so the implementation selects 100 deterministically from a stratified candidate pool.

## Local match gates

Install `fastchess` and place the UHO book at `data/books/UHO_Lichess_4852_v1.epd`. Then:

```bash
./scripts/sprt.sh /path/to/candidate /path/to/base stc
./scripts/sprt.sh /path/to/candidate /path/to/base ltc
./scripts/compare_bench.sh main HEAD 1
```

SPRT defaults to physical cores minus one. Set `CONCURRENCY`, `ROUNDS`, `BOOK`, or `PGN_OUT` to override defaults. Refactor comparisons require exact node parity and no NPS regression unless `ALLOW_NPS_REGRESSION=1` is explicitly set for diagnosis.

Check pushed GitHub Actions results with `./scripts/ci_status.sh <git_sha>`. The helper polls the public check-runs API and fails on pending, failed, or missing checks after its retry budget.

## Repository hygiene

`target/`, results, downloaded books/datasets, PGNs, and local baseline binaries are ignored. Required milestone binaries are stored locally under `data/baselines/`. Generated temporary artifacts are audited and removed at milestone boundaries; roadmap documents and frozen benchmark fixtures are retained.

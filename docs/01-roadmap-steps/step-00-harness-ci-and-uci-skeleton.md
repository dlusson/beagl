# Step 0 — Harness, CI, Benchmarking & UCI Skeleton

> **Goal:** Build the verification highway *before* driving a chess engine on it. By the end of Step 0, you can compile, run CI, check UCI compliance, execute `fastchess` matches, and score Lichess puzzles automatically.
> **Target Elo:** N/A (Engine plays dummy/placeholder or first legal move at this stage)

---

## 1. Engineering Deliverables

1. **Cargo Workspace Skeleton** matching `00-general-context/02-architecture-and-repo-layout.md`.
2. **`AGENTS.md`** placed at the repository root.
3. **Minimal UCI Loop** (`crates/engine/src/uci.rs`) supporting:
   - `uci` -> responds with `id name ...`, `id author ...`, `option name Hash type spin default 16 min 1 max 4096`, `option name Threads type spin default 1 min 1 max 128`, `uciok`
   - `isready` -> `readyok`
   - `setoption name <name> value <val>`
   - `ucinewgame`
   - `position [startpos | fen <fen>] [moves <m1> <m2> ...]`
   - `go [depth N | nodes N | movetime N | wtime N btime N winc N binc N | infinite]`
   - `stop` (gracefully terminates search via `Arc<AtomicBool>`)
   - `quit`
4. **CLI Subcommands** in `crates/engine/src/main.rs`:
   - Default (no args): starts interactive UCI loop on `stdin`/`stdout` (flush `stdout` after every line!).
   - `bench [depth]`: searches a fixed suite of 40 diverse FENs (opening, middlegame, endgame, tactical) to a default depth (e.g., depth 10–12 once search exists) and prints a standardized single-line summary:
     ```text
     <total_nodes> nodes <nps> nps
     ```
     *(Exact format matches OpenBench / Stockfish conventions!)*
   - `perft <depth> [fen]`: runs Perft divide on the given FEN (placeholder in Step 0, wired in Step 1).
5. **Local Match Scripts** in `scripts/`:
   - `scripts/sprt.sh` — runs `fastchess` SPRT comparing `./target/release/engine` against a baseline binary.
   - `scripts/compare_bench.sh` — builds two git refs and compares `bench` node count and NPS side-by-side.
6. **Lichess Puzzle Benchmark CLI (`crates/bench`)**:
   - Implement the core runner per `02-testing-and-benchmarking/03-lichess-puzzle-benchmark-spec.md`.
   - Create and commit a tiny deterministic **100-puzzle smoke fixture** (`crates/bench/fixtures/smoke_100.csv`) so CI never needs to download 250 MB on every push.
7. **GitHub Actions Workflow** (`.github/workflows/ci.yml`) per `02-testing-and-benchmarking/04-github-actions-and-dashboard.md`.

---

## 2. UCI Protocol Engineering Details

### Threading Model for `stop` Support
Even while single-threaded in Steps 0–5, **keep the UCI stdin reader decoupled from the search** (or check an `AtomicBool` flag every 1024–2048 nodes):
- Spawn a worker thread (or handle `go` on a dedicated search thread) while the main thread continues reading `stdin` for `stop`, `isready`, and `quit`.
- Why? `fastchess` and GUIs send `stop` mid-search; blocking `stdin` during search causes UCI compliance failures and timeouts.
- Always flush `stdout` (`let mut out = io::stdout().lock(); writeln!(out, ...)?; out.flush()?;`). Buffered output causes GUIs to hang indefinitely waiting for `uciok` or `bestmove`.

### Parsing `position` & `go` Cleanly
- Handle arbitrary whitespace cleanly with `.split_whitespace()`.
- `position fen <6 tokens> [moves ...]`: handle optional 5th/6th FEN tokens gracefully (halfmove clock defaults to `0`, fullmove defaults to `1`).
- Never panic on unknown UCI tokens or extra spaces—ignore unknown options gracefully.

---

## 3. Standard 40-Position `bench` Suite

Commit a `const BENCH_FENS: [&str; 40]` array in `crates/engine/src/bench.rs` containing:
- Starting position + 10 standard openings (Sicilian, Ruy Lopez, Queen's Gambit, King's Indian, French)
- 15 complex tactical & positional middlegames (castling rights, pins, en passant, opposite-side castling)
- 10 endgames (rook endgames, bishop vs knight, pawn races, promotions, zugzwang)
- 5 edge cases (heavy promotion threats, king in check, near-50-move rule)

**Determinism rule:** Clear the Transposition Table (`tt.clear()`) between every `bench` position so results are 100% reproducible.

---

## 4. `scripts/sprt.sh` Reference Implementation

```bash
#!/usr/bin/env bash
set -euo pipefail

NEW_BIN="${1:?Usage: ./scripts/sprt.sh <new_bin> <base_bin> [stc|ltc|nodes]}"
BASE_BIN="${2:?Usage: ./scripts/sprt.sh <new_bin> <base_bin> [stc|ltc|nodes]}"
MODE="${3:-stc}"
BOOK="${BOOK:-data/books/UHO_Lichess_4852_v1.epd}"
CONCURRENCY="${CONCURRENCY:-$(nproc 2>/dev/null || sysctl -n hw.ncpu)}"

case "$MODE" in
  stc)
    TC_ARGS="-each tc=8+0.08 option.Hash=16 option.Threads=1"
    SPRT_ARGS="-sprt elo0=0 elo1=10 alpha=0.05 beta=0.05 model=normalized"
    ;;
  ltc)
    TC_ARGS="-each tc=40+0.4 option.Hash=64 option.Threads=1"
    SPRT_ARGS="-sprt elo0=0 elo1=10 alpha=0.05 beta=0.05 model=normalized"
    ;;
  nodes)
    TC_ARGS="-each nodes=50000 option.Hash=16 option.Threads=1"
    SPRT_ARGS="-sprt elo0=0 elo1=10 alpha=0.05 beta=0.05 model=normalized"
    ;;
  *)
    echo "Unknown mode: $MODE (expected stc|ltc|nodes)" >&2
    exit 1
    ;;
esac

fastchess   -engine cmd="$NEW_BIN" name="Candidate"   -engine cmd="$BASE_BIN" name="Base"   $TC_ARGS   -openings file="$BOOK" format=epd order=random   -repeat   -rounds 10000   -concurrency "$CONCURRENCY"   -resign movecount=3 score=600 twosided=true   -draw movenumber=40 movecount=8 score=15   -recover   $SPRT_ARGS
```

---

## 5. Hard Exit Gate (Do Not Proceed to Step 1 Until All Pass)

- [ ] `cargo fmt --all -- --check` passes.
- [ ] `cargo clippy --workspace --all-targets -- -D warnings` passes.
- [ ] `cargo test --workspace` passes.
- [ ] `fastchess --compliance ./target/release/engine` passes UCI handshake checks.
- [ ] `crates/bench` parses `smoke_100.csv`, feeds positions to a UCI binary, and outputs valid JSON + Markdown report.
- [ ] GitHub Actions CI runs automatically on a test PR and turns green.

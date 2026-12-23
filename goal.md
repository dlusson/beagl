# Goal: Build a Verified ~2450–2800 Elo Rust Chess Engine (CPU-Only Phase)

Build a UCI chess engine from scratch in Rust (`<ENGINE_NAME>`) covering **Steps 0 through 3** of `docs/blueprint/` (CPU-only, no GPU or NNUE training yet), with full automated testing, `fastchess` SPRT Elo gating, Lichess puzzle benchmarking, and clean Git history pushed to `<REPO_URL>`.

---

## 0. Mandatory Setup (Before Writing Any Engine Code)
1. Read `docs/blueprint/README.md`, `docs/blueprint/AGENTS.md`, and `docs/blueprint/00-general-context/`.
2. Copy `docs/blueprint/AGENTS.md` to `./AGENTS.md` and `docs/blueprint/03-templates-and-checklists/pr-checklist.md` to `.github/pull_request_template.md`.
3. Verify local tooling: `rustc`, `cargo`, `fastchess`, `zstd`, and git push access to `<REPO_URL>`. Install `fastchess` and download `data/books/UHO_Lichess_4852_v1.epd` per `docs/blueprint/00-general-context/04-hardware-and-tooling-setup.md` if missing.
4. Strictly obey `./AGENTS.md`: Copy-Make `Board`, zero heap allocations in hot paths, `shakmaty` strictly in `[dev-dependencies]`, mandatory `#[cfg(debug_assertions)]` invariants, and deterministic single-threaded `bench`.

---

## 1. Workflow & Merge Gates (Non-Negotiable)
- Execute strictly in order: **Step 0 → Step 1 → Step 2 → Step 3**.
- Never start Step N+1 until every item in Step N's **Hard Exit Gate** passes.
- **One logical feature per branch** (`feat/step-XX-short-name`). Never bundle multiple search heuristics or refactors into one PR.
- Before every commit/push, run and verify:
  1. `cargo fmt --all -- --check`
  2. `cargo clippy --workspace --all-targets -- -D warnings`
  3. `cargo test --workspace` (debug invariants, Perft, and `shakmaty` fuzzing)
  4. `cargo run --release -- bench` (record exact `nodes` and `nps`)
  5. `fastchess --compliance ./target/release/engine` (whenever UCI or search changes)
- **Merge gates:**
  - Refactors / speedups: exact `bench` node parity (`node_diff == 0`) + equal/higher NPS.
  - Functional search/eval PRs: passing local `fastchess` pentanomial SPRT (`./scripts/sprt.sh`, `elo0=0, elo1=10`, `model=normalized`, 0 illegal moves, 0 time losses, concurrency = `physical_cores - 1`).
- After each milestone merges to `main`:
  - Save release binary to `data/baselines/engine-v0.X`.
  - Tag (`v0.0-harness`, `v0.1-movegen`, `v0.2-classical`, `v0.3-modern-search`), push `main` + tags, and confirm GitHub Actions CI is green.

---

## 2. Milestones (CPU-Only Scope)

### Milestone 1 — Harness, CI & Benchmark Suite (Step 0)
- Spec: `docs/blueprint/01-roadmap-steps/step-00-harness-ci-and-uci-skeleton.md` & `docs/blueprint/02-testing-and-benchmarking/03-lichess-puzzle-benchmark-spec.md`.
- Build: Cargo workspace (`crates/engine`, `crates/bench`), decoupled UCI loop (`stop` support), 40-FEN deterministic `bench` CLI, `scripts/sprt.sh`, `scripts/compare_bench.sh`, `.github/workflows/ci.yml`, and `crates/bench` with committed `smoke_100.csv`.
- **Exit Gate:** CI green, `fastchess --compliance` passes, `crates/bench` outputs valid JSON + Markdown. Tag `v0.0-harness` and push.

### Milestone 2 — Bitboards, Copy-Make & Verified Movegen (Step 1)
- Spec: `docs/blueprint/01-roadmap-steps/step-01-board-bitboards-and-movegen.md`.
- Build: `Square`, `Bitboard`, packed 16-bit `Move`, `MoveList([Move; 256])`, Copy-Make `Board` with mailbox, Magic Bitboards, Zobrist hashing, FEN parser/serializer, legal movegen (`CAPTURES_ONLY` support), and `perft`.
- **Exit Gate:** All 6 standard Perft FENs exact (depth 5 debug, depth 6 release), 10,000-game `shakmaty` oracle fuzz passes with debug invariants active, zero hot-path allocations. Tag `v0.1-movegen` and push.

### Milestone 3 — Playable Classical Engine (~1800–2200 Elo) (Step 2)
- Spec: `docs/blueprint/01-roadmap-steps/step-02-classical-search-and-eval.md`.
- Build: Tapered PeSTO PSQT eval, Iterative Deepening + triangular PV table, Negamax + PVS, Quiescence search (MVV-LVA), 8-byte TT with mate-ply normalization, draw/repetition/50-move-vs-mate priority, safe time manager, and `no_alloc` hot-path test.
- **Exit Gate:** 1,000-game bullet self-play (`tc=2+0.02`) with 0 crashes/illegal moves/time forfeits; baseline Lichess `dev_5500` puzzle JSON saved; `engine-v0.2` saved. Tag `v0.2-classical` and push.

### Milestone 4 — Modern Search & Pruning (~2450–2800 Elo) (Step 3)
- Spec: `docs/blueprint/01-roadmap-steps/step-03-modern-search-and-pruning.md`.
- Implement **3.1 → 3.11 strictly ONE branch/PR at a time**, each gated by local `fastchess` STC SPRT (`8+0.08`), plus LTC (`40+0.4`) for NMP, LMR, and final validation:
  1. `3.1` Staged `MovePicker` + Killers + Quiet History (with malus)
  2. `3.2` SEE + Capture Ordering
  3. `3.3` Aspiration Windows
  4. `3.4` Check Extensions
  5. `3.5` Reverse Futility Pruning (RFP)
  6. `3.6` Null Move Pruning (NMP)
  7. `3.7` Late Move Reductions (LMR)
  8. `3.8` Late Move Pruning (LMP) + Futility Pruning
  9. `3.9` Improving + Continuation/Capture History
  10. `3.10` IIR + Razoring + Singular Extensions
  11. `3.11` Smart Time Management Scaling
- Keep all search constants centralized in `crates/engine/src/search/params.rs`.
- **Exit Gate:** `v0.3` beats `v0.2` by +450+ Elo in a gauntlet match, puzzle benchmark delta recorded, `engine-v0.3` saved. Tag `v0.3-modern-search` and push.

---

## 3. Rules When Stuck & Reporting
- Never relax assertions, skip Perft depths, disable debug invariants, or fake SPRT results.
- If a feature fails SPRT twice after debugging (PGNs + puzzle theme diffs + fixed-node match), revert cleanly, log a short post-mortem in `docs/experiments/`, and continue.
- After each Milestone, report: git tag/SHA, `bench` nodes & NPS, SPRT W/L/D + Elo + LLR, Lichess puzzle summary delta, and any blockers.
- **STOP after Milestone 4 (`v0.3-modern-search`)** and report readiness for the GPU/NNUE phase (Steps 4–7).

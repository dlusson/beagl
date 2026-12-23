# Rust Chess Engine Blueprint — From Scratch to 3400+ Elo & Research Lab

Welcome to the engineering blueprint for building a high-Elo chess engine from scratch in **Rust**, designed specifically for **AI-assisted ("vibe coding") development** backed by rigorous automated testing, SPRT verification, and empirical benchmarking.

This package contains everything a junior engineer (and their AI coding agent) needs to go from an empty repository to a competitive NNUE chess engine and an experimental mathematical research platform.

---

## Project Philosophy

1. **Vibe coding needs ironclad guardrails.** AI coding agents write fast, idiomatic Rust—but chess engines suffer from *silent bugs* (stale Zobrist hashes, broken en passant pins, off-by-one TT depths, NNUE accumulator drift) that never panic and instead quietly burn 100–300 Elo. Every single phase enforces automated correctness proofs before moving on.
2. **Every Elo point must be proven empirically.** No optimization, heuristic, or neural network merges on intuition or "cleaner code" alone. Strength changes are gated by **SPRT (Sequential Probability Ratio Test)** via `fastchess`; speed/refactoring changes are gated by **exact node-count determinism** via `bench`.
3. **One change, one branch, one measurement.** Never stack multiple search or evaluation ideas into a single PR. Isolate every hypothesis so you know exactly what gained or lost Elo.
4. **Build a rock-solid conventional core before differentiating.** Reach ~3100–3300 Elo with proven alpha-beta + NNUE engineering first. Once the testing harness and training pipeline are bulletproof, unleash the **Research Lab** (entropy-based time management, uncertainty-aware NNUE, adversarial endgame mining, etc.).

---

## Repository Map & Reading Order

Read the documents in this order before writing code:

### Root
- `AGENTS.md` — **Copy this directly into the root of your Git repository.** It is the rulebook for Claude Code / Cursor / Copilot / Gemini coding agents.

### `00-general-context/` — Context, Architecture & Setup
1. `00-general-context/01-project-vision-and-goals.md` — Vision, Elo roadmap, classical vs. NNUE vs. Research Lab strategy, and lessons from top Rust engines.
2. `00-general-context/02-architecture-and-repo-layout.md` — Cargo workspace layout, crate boundaries, memory discipline, and data flow.
3. `00-general-context/03-vibe-coding-workflow.md` — How to prompt effectively, slice work into atomic PRs, review agent code, and hunt silent Elo bugs.
4. `00-general-context/04-hardware-and-tooling-setup.md` — Rust toolchain, `fastchess`, opening books, Bullet GPU/Metal/CUDA setup, and open-source licensing caveats.

### `01-roadmap-steps/` — Step-by-Step Engineering Specs (Execute in Order)
1. `01-roadmap-steps/step-00-harness-ci-and-uci-skeleton.md` — Cargo workspace, UCI protocol loop, `bench` CLI, `fastchess` wrapper, GitHub Actions CI.
2. `01-roadmap-steps/step-01-board-bitboards-and-movegen.md` — Bitboards, magic bitboards, Copy-Make, 16-bit moves, Zobrist hashing, FEN, Perft, and `shakmaty` oracle fuzzing.
3. `01-roadmap-steps/step-02-classical-search-and-eval.md` — Negamax/PVS, quiescence search, transposition table, Tapered PeSTO PSQT, draw detection, basic time control. *(Target: 1800–2200 Elo)*
4. `01-roadmap-steps/step-03-modern-search-and-pruning.md` — Move ordering (killers, history, SEE), aspiration windows, NMP, RFP, LMR, LMP, extensions—one SPRT-gated PR per feature. *(Target: 2450–2800 Elo)*
5. `01-roadmap-steps/step-04-nnue-architecture-and-inference.md` — Perspective `(768 -> N)x2 -> 1` NNUE, SCReLU, `i16`/`i32` quantization, incremental accumulator stack, SIMD, parity assertions. *(Target: 2900–3200 Elo)*
6. `01-roadmap-steps/step-05-data-pipeline-and-bullet-training.md` — Lichess Eval DB bootstrap vs. pure self-play datagen (`viriformat`/`bulletformat`), Bullet GPU training, WDL+eval loss, checkpoint quantization.
7. `01-roadmap-steps/step-06-scaling-smp-tuning-and-tablebases.md` — Lazy SMP multithreading, SPSA parameter tuning, king/output buckets, Finny tables, Syzygy probing, continuous self-play loop. *(Target: 3250–3450+ Elo)*
8. `01-roadmap-steps/step-07-research-lab-and-differentiation.md` — Weekly arXiv/OpenAlex discovery pipeline + engineering specs for EXP-001 through EXP-006 (adversarial endgames, uncertainty NNUE, entropy TM, etc.).

### `02-testing-and-benchmarking/` — Verification & Measurement Specs
1. `02-testing-and-benchmarking/01-testing-pyramid-and-invariants.md` — Every test layer from unit tests and debug-mode invariants to `shakmaty` fuzzing and node-count determinism.
2. `02-testing-and-benchmarking/02-sprt-and-fastchess-guide.md` — Exact `fastchess` commands (STC, LTC, fixed-nodes), pentanomial SPRT statistics, opening books, and adjudication rules.
3. `02-testing-and-benchmarking/03-lichess-puzzle-benchmark-spec.md` — Full spec for `crates/bench`: downloading Lichess puzzles, rating brackets, tactical themes, 3 accuracy metrics, and anti-leakage splits.
4. `02-testing-and-benchmarking/04-github-actions-and-dashboard.md` — CI workflow design, what belongs in GHA vs. local compute, and GitHub Pages performance dashboard schema.

### `03-templates-and-checklists/` — Operational Templates
1. `03-templates-and-checklists/pr-checklist.md` — Copy into `.github/pull_request_template.md`.
2. `03-templates-and-checklists/experiment-log-template.md` — Standardized template for documenting search/eval/research experiments (including failed ones).
3. `03-templates-and-checklists/glossary-and-references.md` — Key chess programming concepts, reference repositories, and academic search queries.

---

## Day-1 Quick-Start Checklist

- [ ] Install Rust (`rustup`), `fastchess`, and download the `UHO_Lichess_4852_v1.epd` opening book (see `00-general-context/04-hardware-and-tooling-setup.md`).
- [ ] Initialize the Git repository and place `AGENTS.md` at the repo root.
- [ ] Copy `03-templates-and-checklists/pr-checklist.md` to `.github/pull_request_template.md`.
- [ ] Open `01-roadmap-steps/step-00-harness-ci-and-uci-skeleton.md` and implement Step 0 completely before writing any chess logic.
- [ ] Verify the **Hard Exit Gate** at the bottom of each step file before moving to the next step.

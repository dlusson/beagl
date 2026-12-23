# Step 7 — The Research Lab: Mathematical & AI Differentiation

> **Goal:** Now that you have a verified 3200+ Elo Rust engine, an automated SPRT harness, and a Bullet GPU pipeline, turn the repository into a **scientific research laboratory**. Every experiment is feature-flagged, mathematically specified, measured via SPRT + puzzle diagnostics, and logged—whether it succeeds or fails!

---

## 1. Scientific Rules of the Lab

1. **Feature-flag every experiment:** Every research idea lives behind a Cargo feature flag (e.g., `--features exp-entropy-tm`) or runtime UCI option so it never pollutes the clean baseline unless it passes LTC SPRT.
2. **Log negative results too:** Publishing *"We tested X across 20,000 games; here is why it lost -8 Elo and what we learned"* is genuine open-source research value. Use `03-templates-and-checklists/experiment-log-template.md`.
3. **Compete on dimensions where a small team CAN beat Stockfish:**
   - Strength per watt / strength per tiny network parameter (e.g., < 2 MB NNUE)
   - Sample efficiency (Elo reached per million training positions)
   - Endgame blindness elimination via adversarial active learning
   - Search calibration & explainable uncertainty estimates

---

## 2. Prioritized Experiment Backlog (Ranked by ROI)

### `EXP-001` — Adversarial Endgame Mining & Active Learning *(Priority 1 — Highest ROI)*
**Inspiration:** Recent work on clustering of adversarial endgame errors in chess engines (neighboring positions around known engine failures are dramatically more likely to also contain errors).

**Engineering Spec (`crates/datagen/src/adversarial.rs`):**
1. Load 5-man (or 6-man) Syzygy tablebases via `shakmaty-syzygy`.
2. Sample random legal endgame positions; query exact Syzygy WDL (`Win`, `Draw`, `Loss`).
3. Evaluate each position with our engine (at fast fixed nodes, e.g., `2,000` nodes).
4. **Error Detection:** Flag any position where our engine's sign strongly disagrees with Syzygy (e.g., Syzygy says `Draw` but engine outputs `> +250 cp`, or Syzygy says `Win` but engine outputs `< +50 cp`).
5. **Local Neighborhood Perturbation (The Key Trick!):**
   - For every discovered mistake, generate 1-move and 1-piece-relocation neighbors (move one piece to adjacent/legal squares).
   - Validate against Syzygy + evaluate with our engine -> harvest entire **clusters** of blind-spot positions!
6. **Active Learning Injection:**
   - Label harvested clusters with exact WDL outcomes + deep search scores (re-scored at 50k nodes or with TB-aware search).
   - Mix 5–10% adversarial endgame samples into the Bullet training dataset.
7. **Evaluation Metric:**
   - Measure endgame win/draw accuracy on a **held-out** Syzygy test set (strictly disjoint piece configurations/hashes!) AND run standard LTC SPRT.

---

### `EXP-002` — Uncertainty-Aware Dual-Head NNUE ($\mu, \sigma$) *(Priority 2 — High Novelty)*
**Hypothesis:** Two positions can both evaluate to `+1.50`, yet one is a dead-simple rook endgame ($\sigma pprox 0.10$) while the other is a chaotic king-side sacrifice ($\sigma pprox 2.20$). Knowing $\sigma$ lets the search prune aggressively in calm positions and allocate depth/time to volatile ones.

**Engineering Spec:**
1. **Training Targets (`crates/datagen`):**
   - For each position, record both `eval_shallow` (static NNUE or depth-2 QSearch) and `eval_deep` (10k–20k node search).
   - Define empirical volatility target:
     $$\sigma_{	ext{target}} = \min\left(rac{|	ext{eval}_{	ext{deep}} - 	ext{eval}_{	ext{shallow}}|}{400.0},\; 1.0ight)$$
2. **Network Modification (`crates/trainer` & `eval/nnue`):**
   - Keep the exact same shared hidden layer (`768 -> H`) so **accumulator update cost is ZERO extra work!**
   - Add a second tiny output vector (`2H -> 2` instead of `2H -> 1`): Head 0 predicts $\mu$ (evaluation), Head 1 predicts $\sigma \in [0, 1]$ (uncertainty).
   - Cost at inference: one tiny extra dot product (~10% eval overhead, or even smaller with a compressed head).
3. **Search Integration (Test Each Separately via SPRT!):**
   - **Adaptive LMR:**
     $$R_{	ext{adj}} = 	ext{round}\left(rac{R_{	ext{base}}}{1 + \lambda \cdot \sigma}ight)$$
     *(High uncertainty -> smaller reduction; low uncertainty -> deeper reduction!)*
   - **Adaptive RFP / Futility Margin:** Scale pruning margins proportionally to `(1 + alpha * sigma)`.
   - **Uncertainty Time Management:** Extend `soft_limit` when root $\sigma$ is high.

---

### `EXP-003` — Root Node-Distribution Shannon Entropy Time Management *(Priority 3 — Easy & Fast)*
**Inspiration:** Information-theoretic variation complexity using Shannon entropy:
$$H = -\sum_{i=1}^{k} p_i \log_2(p_i)$$

**Engineering Spec (`search/time.rs`):**
- Computing softmax over move scores requires MultiPV (too slow!). Instead, use the **free** distribution of search nodes spent on each root move $i$:
  $$p_i = rac{	ext{nodes}(m_i)}{\sum_j 	ext{nodes}(m_j)}$$
- Compute normalized entropy $H_{	ext{norm}} = H / \log_2(k) \in [0, 1]$ at the end of every iterative deepening iteration (`depth >= 6`).
- **Time Allocation Policy:**
  - Low $H_{	ext{norm}}$ (one move absorbs 95%+ of nodes): cut `soft_limit` aggressively (`factor = 0.5 + c * H_norm`).
  - High $H_{	ext{norm}}$ (multiple moves genuinely competing for nodes) OR large jump $\Delta H = H_d - H_{d-1}$: extend `soft_limit` up to `1.8x`.
- Tune scaling constants via SPSA and test via STC + LTC SPRT against standard best-move-fraction TM.

---

### `EXP-004` — Active Learning Dataset Selection (Disagreement Mining) *(Priority 4)*
- During self-play datagen, instead of storing every quiet position uniformly, oversample positions where `|static_nnue_eval - search_eval|` exceeds a threshold (surprising positions where the net was wrong!).
- Test **sample efficiency**: train two identical networks on 20M uniform positions vs. 20M disagreement-weighted positions and compare Elo!

---

### `EXP-005` — Pluggable Search Algorithm Lab (`SearchAlgorithm` Trait) *(Priority 5 — Exploratory)*
- Abstract search behind a clean benchmark trait in `crates/experiments`:
  ```rust
  pub trait SearchAlgorithm {
      fn search(&mut self, board: &Board, limits: SearchLimits) -> SearchResult;
  }
  ```
- Implement and benchmark alternatives on fixed-node budgets:
  - Standard PVS (baseline)
  - Best-First / Unbounded Minimax (with TT + backpropagation)
  - Hybrid Alpha-Beta + PUCT/MCTS at the root (using NNUE value + policy/history priors)

---

### `EXP-006` — Tiny-Net Knowledge Distillation (Strength-per-KB Challenge)
- Distill your strongest large Gen-3 NNUE (`H=1024`, ~4 MB) down into an ultra-compact network (`H=64` or `H=128`, < 250 KB) using soft teacher targets + KL/MSE loss.
- Benchmark Elo per kilobyte and Elo on low-power ARM/WASM targets.

---

## 3. Automated Weekly Research Discovery Workflow

Add `.github/workflows/research-digest.yml` (runs every Monday via `schedule: cron`) that runs a small Python/Rust script querying **arXiv API** and **OpenAlex API** for new preprints matching:
- `"chess" AND ("search" OR "NNUE" OR "alpha-beta" OR "minimax" OR "endgame")`
- `"game tree search" AND ("uncertainty" OR "entropy" OR "pruning")`
- `"active learning" AND ("game playing" OR "self-play" OR "reinforcement learning")`
- `"sparse neural network" AND ("quantization" OR "SIMD" OR "incremental")`

The workflow deduplicates against `docs/research/seen_papers.json` and automatically opens a weekly **GitHub Issue** summarizing the top 5 newly published papers with direct PDF links for you to triage into `EXP-XXX` tickets!

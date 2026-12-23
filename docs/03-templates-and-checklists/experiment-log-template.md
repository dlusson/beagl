# Experiment Log Template (`docs/experiments/EXP-XXX.md`)

Document **every** research or major architectural experiment here—especially **negative results**! Knowing what *didn't* work (and why) saves weeks of duplicated effort.

---

# EXP-XXX: <Concise Experiment Title>

- **Date:** YYYY-MM-DD
- **Author / Branch:** `exp/exp-xxx-short-name`
- **Base Commit / Baseline Elo:** `<git_sha>` (~XXXX Elo)
- **Status:** `[Proposed | Running | Merged | Rejected | Parked]`
- **Feature Flag / UCI Option:** `--features exp-xxx`

---

## 1. Motivation & Literature Reference
- **Paper / Inspiration:** Title, Authors, Year, Link (arXiv / OpenAlex / Chess Programming Wiki)
- **Core Idea:** 2–4 sentences explaining the mathematical or algorithmic mechanism.
- **Hypothesis:** What specific weakness or bottleneck in our engine should this improve?

---

## 2. Mathematical & Engineering Implementation
- Exact equations, constants, and data structures added.
- Overhead estimate: How much does this affect NPS or memory footprint?
- Files modified:
  - `crates/engine/src/...`

---

## 3. Experimental Results

### 3.1 Speed & Determinism (`bench`)
| Metric | Baseline | Experiment | Delta |
| :--- | :---: | :---: | :---: |
| Nodes | | | |
| NPS | | | |
| Avg Depth | | | |

### 3.2 Fixed-Node Match (Isolates Chess Quality from Speed Overhead)
- Budget: `50,000 nodes/move`
- Elo gain: `+/-` (LLR: `...`)

### 3.3 Timed SPRT Matches (Real Playing Strength)
| Profile | Time Control | Games | Elo ± Error | LLR | Result |
| :--- | :---: | :---: | :---: | :---: | :---: |
| STC | `8+0.08` | | | | |
| LTC | `40+0.4` | | | | |

### 3.4 Lichess Puzzle / Endgame Benchmark Breakdown
- Overall accuracy delta:
- Top improved themes / brackets:
- Top regressed themes / brackets:

---

## 4. Analysis & Takeaways
- **Why did it succeed or fail?**
- **If it passed at fixed nodes but failed at timed STC:** Can SIMD, caching, or approximation recover the NPS?
- **Follow-up ideas / Next iteration:**

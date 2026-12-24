# Pull Request Template & Merge Gate Checklist

Copy this file to `.github/pull_request_template.md`.

---

## Summary
- **PR Type:** [ ] Feature / Strength  [ ] Refactor / Speedup (Non-functional)  [ ] Bugfix  [ ] Research Experiment (`EXP-XXX`)  [ ] Tooling / Docs
- **Roadmap Step:** Step ___
- **Single-Sentence Hypothesis:** What exact change is being made and why?

---

## Verification Evidence (Mandatory)

### 1. Correctness & Lint Gate
- [ ] `cargo fmt --all -- --check` passed
- [ ] `cargo clippy --workspace --all-targets -- -D warnings` passed
- [ ] `cargo test --workspace` passed (all debug invariants, Perft, and `shakmaty` fuzzing green)
- [ ] `./scripts/compliance.sh ./target/release/engine` passed with exit 0, exactly 40 Passed lines, zero Failed lines, and one success marker *(required if UCI or search changed)*

### 2. `bench` Comparison
```text
Main:      <nodes> nodes <nps> nps
Candidate: <nodes> nodes <nps> nps
Delta:     <node_diff> nodes (<nps_pct>%)
```
- [ ] If Non-Functional / Speedup PR: **`node_diff == 0`** (exact determinism verified!)

### 3. Playing Strength Evidence (`fastchess` SPRT) *(Required for functional PRs)*
```text
Command: ./scripts/sprt.sh ...
TC:      8+0.08 (STC) / 40+0.4 (LTC)
SPRT:    elo0=0, elo1=10, alpha=0.05, beta=0.05, model=normalized
Score:   W / L / D  (Pentanomial: [LL, LD, WL/DD, WD, WW])
Elo:     +XX.X +/- YY.Y
LLR:     +2.95 (-2.94, +2.94) -> H1 ACCEPTED
Time losses / Illegal moves: 0 / 0
```

### 4. Lichess Puzzle Diagnostics *(Optional for tiny PRs; mandatory for major search/eval PRs)*
- Overall `dev_5500` delta: `+X.X pp`
- Notable theme changes (any drop > 3 pp explained?):

---

## Human Diff Audit (Anti-Vibe-Coding-Bug Check)
- [ ] Zero heap allocations added to hot paths (`board`, `movegen`, `search`, `eval`).
- [ ] All scores strictly side-to-move perspective; no `i16` overflow possible.
- [ ] Any new `unsafe` block has a `// SAFETY:` comment and `debug_assert!`.
- [ ] New magic numbers live in `search/params.rs` (not scattered inline).

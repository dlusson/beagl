# Step 3.2 SEE and capture ordering postmortem — rejected attempts

## Status

**No Step 3.2 engine candidate was merged or pushed. Step 3.2 remains an open hard gate.** The root engine source was restored to Step 3.1 commit `bb8d1be78531a2a3369f596fa5c3c28a8c84fab5`; rejected source, binaries, logs, and PGNs are preserved under `results/`. Steps 3.3–3.11 were not started, and `v0.3-modern-search` must not be tagged on this evidence.

## Original full candidate: formal H0

The reviewed full SEE/capture-ordering candidate had source patch SHA256 `8e20e943bd84289dba29b426cb061b50ee2fcf7a77bcf2ee756a1d7522c66afd` and binary SHA256 `c14a22643c4a1a3f52def2a0439204ff37a2df9d0e7e2aacf075cb7c1f32a6ac`. Its clean gate passed formatting, Clippy, 156/156 engine tests, deterministic `332503`-node benches, strict 40/40 compliance, and 14/14 mutation checks. Review PASS was not merge approval.

The formal normalized STC SPRT against frozen Step 3.1 (`e5f3e40f28da161977ccee3066a8b2c2add72aa809e7c6d2a33fe4cea431d945`) completed with **H0 accepted**: 4,012 games, 1,529 W / 1,566 L / 917 D, Elo **-3.20 +/- 8.74**, nElo **-3.94 +/- 10.75**, `Ptnml(0-2): [242, 372, 819, 327, 246]`, LLR **-2.97**. The match audit and independent replay passed (4,013 PGN games, 437,780 plies, zero errors). See `results/step3-03-02-sprt-c14a2264/report.md`.

## Debugging ablations

| Variant | Fixed-node result | Decision |
|---|---|---|
| Main pruning disabled (`noMP`), SHA256 `105085b17c1b834fcc809868ba577b96326ed731b56346f6413110d6eb2eabd3` | 200 games, 84 W / 85 L / 31 D; Elo -1.74 +/- 31.48 | Neutral/wide; not promotable and not proof that main pruning helps |
| Ordering only, SHA256 `6a9aee07453b50fec57e454ee4411a2d91d99deb1c21e5f28c9af155c51f3c23` | vs `noMP`: 73 W / 90 L / 37 D, Elo -29.60 +/- 42.23; vs Step 3.1: 66 W / 85 L / 49 D, Elo -33.11 +/- 26.53 | Worse; rejected |
| Suppress new TT stores at main-pruned nodes, SHA256 `03274e40aedabe243741c8cd1819cc1d2117a71d3e3b0e9caca153b6387e7385` | 200 games, 77 W / 87 L / 36 D; Elo -17.39 +/- 21.34, LOS 5.47% | Worse; rejected |

These were descriptive fixed-node diagnostics, not acceptance SPRTs. Reports and complete audits are in `results/step3-03-02-main-off-diagnostic/`, `results/step3-03-02-ordering-only-diagnostic/`, and `results/step3-03-02-tt-suppress-diagnostic/`.

## Final permitted checking-BadCapture experiment

One final narrow ordering variant was tested: existing SEE-bad captures whose child gives check were emitted before ordinary tactical/killer/quiet moves, ranked by `(checking_bad, tactical_score)` descending with legal-order ties. Their `Other`/`BadCapture` metadata, the child-check pruning exemption, SEE values, TT rules, and all other guards remained unchanged. The production-only patch is `results/step3-03-02-checking-bad-diagnostic/candidate-production.patch` (SHA256 `74597b3af63855b23d7b66ecdecafd67d237e5a96aa0023bc6805b8623203d7c`); its binary SHA256 was `e165bcaa7ef2269e78847fd18826a1a62b4512623e2caa4d860fa47f6e87e1b0`.

Directed A/B probes proved the mechanism: in TT-controlled depth-two searches, the original cut off before the checking bad capture while the variant searched it with unchanged metadata, for both colors. Stable-tie, exact-once, dedup, legal-PV/best-move, draw-stack, picker-bound, and genuine abort-after-prune checks were also executed. The production patch received independent code-review PASS. These mechanics did not establish natural-strength causality.

The predeclared diagnostic was 100 opening rounds / 200 color-reversed games at `nodes=50000`, Hash 16, Threads 1, concurrency 5, no SPRT, against the original full `c14a2264…` binary. Promotion required **positive Elo and LOS >= 95%**. The final result was **79 W / 83 L / 38 D**, points **98.0 (49.00%)**, Elo **-6.95 +/- 19.24**, nElo **-17.42 +/- 48.15**, LOS **23.92%**, `Ptnml(0-2): [2, 10, 80, 6, 2]`. It failed the registered criterion. Before/after hashes matched; the auditor passed 200 started/finished/PGN games, 100 round pairs, config/log/PGN census, and zero bad terminations; independent replay passed 22,591 plies with zero errors. See `results/step3-03-02-checking-bad-diagnostic/predeclared.md` and `match/`.

### Evidence boundary

The release binary came from a clean release-only tree, while directed probes used an instrumented test tree. The earlier 162-test log predates the final TT-controlled and simple-tie probes, so those targeted logs supplement rather than constitute one final frozen full-suite run. The test reviewer therefore placed an evidence-identity hold on any promotion use. This does not alter the descriptive binary A/B result, but it independently forbids treating this experiment as a validated root candidate.

## Decision and open requirements

The final diagnostic was negative, so **no second formal STC, further variant tuning, root engine application, engine commit, tag, or merge was performed**. The original candidate and every ablation remain rejected. A future Step 3.2 attempt needs a genuinely new design, permanent tests tied to one frozen source state, independent review, a fresh clean gate, and its own formal SPRT against Step 3.1; it must not reuse these failed results as acceptance evidence. Final search-parameter centralization also remains open after the separately rejected `9180c531…` refactor failed the equal/higher-NPS gate twice.

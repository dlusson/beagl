# 02 — SPRT & Fastchess Testing Guide

## 1. Why SPRT Beats Fixed-Game Matches

If you play a fixed 500-game match between two engines:
- A +5 Elo improvement has an error bar of roughly **±25 Elo** at 500 games -> pure coin flip!
- Conversely, a broken patch worth -80 Elo wastes 400 unnecessary games after it was obviously losing by game 100.

**SPRT (Sequential Probability Ratio Test)** solves both problems:
- You define two hypotheses:
  - **$H_0$ (`elo0`):** The patch has $\le 	ext{elo0}$ gain (reject / fail).
  - **$H_1$ (`elo1`):** The patch has $\ge 	ext{elo1}$ gain (accept / pass).
- After every pair of games (pentanomial results: `LL, LD, WL/DD, WD, WW`), `fastchess` updates the **LLR (Log-Likelihood Ratio)**.
- Standard error rates: `alpha = 0.05` (5% false positive rate), `beta = 0.05` (5% false negative rate):
  - Upper bound: $\lnrac{1 - eta}{lpha} pprox +2.944$ -> **H1 Accepted (PASS -> Merge!)**
  - Lower bound: $\lnrac{eta}{1 - lpha} pprox -2.944$ -> **H0 Accepted (FAIL -> Reject!)**

### Why Pentanomial Model (`model=normalized`)?
With `-repeat`, both engines play White and Black from the exact same opening FEN. Pairing the two games eliminates opening bias and reduces statistical variance dramatically, letting SPRT converge ~30–40% faster!

---

## 2. Standard SPRT Profiles

Use these exact `fastchess` configurations depending on the type of PR:

### Profile A: Fast STC (Short Time Control) — Everyday Search & Eval PRs
Best for changes expected to gain +10 to +100 Elo (Steps 2–4):
```bash
fastchess   -engine cmd=./target/release/engine name="Candidate"   -engine cmd=./data/baselines/main name="Main"   -each tc=8+0.08 option.Hash=16 option.Threads=1   -openings file=data/books/UHO_Lichess_4852_v1.epd format=epd order=random   -repeat -rounds 20000 -concurrency $(nproc)   -resign movecount=3 score=600 twosided=true   -draw movenumber=40 movecount=8 score=15   -recover   -sprt elo0=0 elo1=10 alpha=0.05 beta=0.05 model=normalized
```

### Profile B: LTC (Long Time Control) — Pruning, Scaling, NNUE & Final Validation
Some aggressive pruning patches pass at `8+0.08` but **lose** at longer depths! Always run LTC for major pruning changes, time management, SMP, and new NNUE generations:
```bash
fastchess   -engine cmd=./target/release/engine name="Candidate"   -engine cmd=./data/baselines/main name="Main"   -each tc=40+0.4 option.Hash=64 option.Threads=1   -openings file=data/books/UHO_Lichess_4852_v1.epd format=epd order=random   -repeat -rounds 20000 -concurrency $(nproc)   -resign movecount=3 score=600 twosided=true   -draw movenumber=40 movecount=8 score=15   -recover   -sprt elo0=0 elo1=10 alpha=0.05 beta=0.05 model=normalized
```

### Profile C: Simplification / Non-Regression Test (`[-10, 0]` or `[-5, 0]`)
When simplifying code or removing a suspicious heuristic, you want to prove it **doesn't lose Elo**:
```bash
-sprt elo0=-10 elo1=0 alpha=0.05 beta=0.05 model=normalized
```
*(Here, H1 means "at worst equal to main" -> safe to merge the simpler code!)*

### Profile D: Fixed-Nodes Match (Isolating Search/Eval Quality from CPU Speed)
Useful on noisy hardware or to separate "is this heuristic chess-smart?" from "is my Rust code fast enough?":
```bash
-each nodes=50000 option.Hash=16 option.Threads=1
```

### Profile E: Milestone Gauntlet (Measuring Absolute Elo Progression)
At the end of every Step (Step 2, 3, 4, 5, 6), run a fixed 400–1,000 game match against:
1. Your own previous milestone binaries (`v0.2`, `v0.3`, `v0.4`...)
2. 2–3 external calibrated engines at known CCRL ratings (e.g., `Stockfish` at limited Elo/nodes, `Weiss`, `Akimbo`, or `Viridithas` older tags) to anchor your estimated CCRL Elo!

---

## 3. Critical Rules to Avoid Corrupted Match Results

1. **Never oversubscribe CPU cores:** Leave 1–2 threads free for OS + `fastchess` overhead! On an 8-core / 16-thread CPU, use `-concurrency 6` or `7` (physical cores minus 1) for timed matches—hyperthreading causes noisy time losses.
2. **Always check Time Losses & Illegal Moves:** At the end of a match, check `fastchess` output for `time losses` or `disconnects`. Even 1% time losses invalidates the SPRT!
3. **Never touch `main` binary mid-test:** Copy the compiled binaries to `/tmp/` or `data/test_bins/` before launching `fastchess` so running `cargo build` in another terminal doesn't overwrite the running executable.
4. **Always use `-recover`:** Prevents a single crash from killing a 5,000-game run, while still logging the crash clearly so you can fix it.
5. **Save PGNs when debugging:** Add `-pgnout file=data/debug.pgn nodes=true seldepth=true nps=true` whenever a patch unexpectedly fails SPRT.

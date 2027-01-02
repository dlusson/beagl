# Step 3.3 — Aspiration Windows (elo-first experiment scorecard)

## Status

Predeclared before implementation and before any game of this experiment.

## Accepted base / opponent

- Accepted engine: Step 3.1 on verified `origin/main` `90a12e7721707ae81cb8aa628013cbd6b8ace42a`
  (engine source parent `bb8d1be78531a2a3369f596fa5c3c28a8c84fab5`).
- Frozen opponent binary:
  `/home/dev/beagl-chess/results/publish-then-chess/step-03-02-occupancy-1/baseline-engine-step3-1-frozen`
  SHA256 `e5f3e40f28da161977ccee3066a8b2c2add72aa809e7c6d2a33fe4cea431d945`.
- Historical Step 3.1 default bench baseline: `596579` nodes, frozen SHA256
  `e5f3e40f28da161977ccee3066a8b2c2add72aa809e7c6d2a33fe4cea431d945`.

## Mechanism and exact intended change

Root-level aspiration windows only. For iterative deepening at `depth >= 4`, if the
previous completed non-mate root score is suitable, search the root with a window
centered on that score and a narrow initial half-width (implemented initially at
`±20` cp; see the pre-match design amendment below for the frozen `±50` cp value).
Keep full windows before depth 4 and for mate/near-mate or otherwise unsuitable
scores.

All new constants live in `crates/engine/src/search/params.rs`
(`ASPIRATION_MIN_DEPTH`, `ASPIRATION_INITIAL_DELTA`, `ASPIRATION_MAX_RETRIES`).
Root window logic lives in a small stack-only `search/aspiration.rs` module.

- On a fail-low (`score <= alpha`): widen the lower bound using the smaller of
  `alpha - delta` and the failed search score minus `delta`, with saturating/clamped
  arithmetic; shift the upper bound to the midpoint of the old bounds (Stockfish
  style), double the delta, and retry in the same depth.
- On a fail-high (`score >= beta`): widen the upper bound using the larger of
  `beta + delta` and the failed search score plus `delta`, with saturating/clamped
  arithmetic, double the delta, and retry in the same depth.
- Cap widening retries (`ASPIRATION_MAX_RETRIES = 4`), then fall back to the full
  `[-INFINITY, +INFINITY]` window for that depth.
- Do not update completed depth, best move, score, PV, or the callback until an
  in-window or full-window attempt completes without abort.
- Count every retry's nodes/time in the existing cumulative counters.
- No changes to move generation, move ordering, TT, evaluation, pruning, time
  management, or UCI protocol; no allocations or unsafe code in the hot path.

## Pre-match design amendment (before any timed game or match log)

No game of this experiment has been played. During pre-match fixed-depth screening,
the original `±20` cp initial half-width triggered frequent retries across the 40
bench positions (23/40 positions retried at depth 4 and 28/40 at depth 5) and raised
the diagnostic default bench depth-4 node total from the accepted baseline `596579`
to `714254` (`+19.7%`), depth 5 from `2547751` to `2806971` (`+10.2%`), and depth 6
from `12852040` to `16242889` (`+26.4%`). Those are fixed-depth diagnostics only,
not Elo or acceptance evidence.

To keep the same aspiration mechanism without excessive re-search on this engine's
shallow iterations, the frozen initial half-width was scanned before any match
(`30`, `40`, `50`, `60` cp, same code and exact depth 4/5/6 bench harness). `±50` cp
was the only tested value that reduced diagnostic node counts at all three depths:
`596043` (`d4`), `2504736` (`d5`), `12831283` (`d6`) versus baseline
`596579`/`2547751`/`12852040`. The frozen candidate therefore uses
`ASPIRATION_INITIAL_DELTA = 50` and the score-aware widening above, still starting
at depth 4, capping retries at 4, and falling back to the full window. This
amendment is recorded before process creation of the formal STC match and does not
change any gate, bound, seed, or acceptance rule.

## Expected failure modes / protected behavior

- Mate scores or near-mate scores accidentally narrowed and misclassified.
- Bounds arithmetic overflow or windows inverted at the i16 extremes.
- Retry loop non-termination or using an out-of-window result as the completed PV.
- Updating last completed PV/move/score after an aborted retry or interruption.
- Fixed-depth score mismatches versus a full-window reference caused by stale TT/PV
  effects or accepting bound scores.
- Treating a soft-time-limit stop between retries as a completed iteration.
- Legal PV loss, depth-zero reporting regression, node/time accounting regression.
- Excess re-search work erasing node savings or timing out at STC.

## Pre-game verification / tests

1. Unit tests in `search/aspiration.rs` for full-window defaults (depth < 4, mate
   and near-mate previous scores, extreme bounds), fail-low widening, fail-high
   widening, retry cap and full-window fallback, and safe saturation/clamping.
2. Search-level tests for fixed-depth score equality against direct full-window
   reference searches across multiple positions at depths 4–5, legal non-null PV,
   and deterministic repeated fixed-depth/fixed-node runs.
3. Controlled search-level tests exercising both failure directions, retry fallback,
   mate scores, interruption mid-retry / node-limit abort preserving the previous
   completed result, and truthful depth-zero terminal/draw reporting.
4. Full repository gates on the exact frozen candidate tree:
   `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`,
   `cargo test --workspace`, `cargo build --release --workspace`,
   `cargo run --release -- bench`, `./target/release/engine bench`,
   `fastchess --compliance ./target/release/engine`,
   `./scripts/compliance.sh ./target/release/engine`,
   debug Perft depth 4 and 5, release Perft depth 6 (six FENs each, exact totals),
   10,000 oracle games / 1,000 targeted positions as covered by workspace tests,
   zero allocation regressions, 40/40 UCI checks, smoke puzzle validation.
   Functional search node count is expected to differ; determinism is mandatory.
5. Independent code/test/evidence review of the frozen candidate tree before match.

## Strength protocol (predeclared)

- STC **8+0.08**, Hash **16 MiB**, Threads **1**, nodes=0, for both engines.
- Normalized pentanomial SPRT `[0,10]`, alpha=0.05, beta=0.05, seed **3303**,
  UHO `data/books/UHO_Lichess_4852_v1.epd`, `-repeat`, UHO reversed colors,
  20,000-round / 40,000-game cap, no fixed-node limit.
- Standard adjudication: `-resign movecount=3 score=600 twosided=true`,
  `-draw movenumber=40 movecount=8 score=15`, `-recover`.
- Fixed concurrency **3** on the 6-CPU host; launch only when no overlapping
  build/test/Perft/benchmark/other timed match is running, load has defensible
  headroom (one-minute load <= 2.00), and both binaries/book/Fastchess identities
  are recorded before and after. Preserve all raw logs/PGNs under ignored
  `results/elo-first/step-03-03-aspiration/`.
- No early stopping, top-ups, seed shopping, bound relaxation, or fixed-node proxy
  for timed acceptance. Aspiration windows do not require LTC per the roadmap, but
  all required STC and post-match audits are mandatory.
- Acceptance: H1 at normalized [0,10] with zero illegal moves, crashes, stalls,
  disconnects, time losses or forfeits, valid generated config, independent PGN
  replay, complete SPRT reconciliation, and reviewed evidence. Then verify exact
  integrated SHA/CI/artifacts and fast-forward `origin/main` as authorized.
- Rejection: H0, cap, inconclusive, invalid, or failed audit. Preserve evidence,
  keep accepted Step 3.1 as published main, and move to the next eligible
  experiment (Step 3.4 check extensions) without reopening SEE.

## Diagnostics (not acceptance)

Fixed-depth comparisons against a full-window reference, repeated-run determinism,
total retry node accounting, and a fixed-node paired diagnostic if useful. These
are diagnostic only and never substitute for the timed SPRT.

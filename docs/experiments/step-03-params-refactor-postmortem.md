# Step 3 params refactor postmortem — rejected attempt

## Status

**Rejected; never merged and never pushed.** The candidate was `9180c531e656ec7ecb181a29d3502ab5e005c8a4`, based on `b643edec46ce50c75e012e9f6beb68c2a605dcb1`. Its local branch was deleted after saving `results/step3-params-rejected-9180c531.patch`; the commit is not an ancestor of `main`.

The attempt moved 11 existing tunable literals into `search/params.rs`: the ply ceiling, node-check interval, eight clock-policy constants, and the MVV-LVA multiplier. It did not change values, types, formula evaluation order, or test expectations.

## Evidence that passed

- Formatting, Clippy with warnings denied, complete workspace tests, release build, and strict 40/40 UCI compliance passed (`results/step3-params-workspace-gate.log`, `results/step3-params-compliance.log`).
- All 40 bench positions matched exactly at every reported UCI iteration for depth, seldepth, score, nodes, PV, and bestmove; only time and NPS were excluded. Aggregate nodes were exactly **1,641,869** on both sides (`results/step3-params-per-position.txt`, `.json`, and `-raw.txt`).
- Independent source review found no semantic or visibility blocker.

## Why the attempt was rejected

The mandatory refactor gate requires exact node parity **and equal/higher NPS**. Exact parity alone is insufficient. Two predeclared NPS experiments failed, and no further NPS retries were run:

| Experiment | Median paired B/A | Mean A NPS | Mean B NPS | Gate |
|---|---:|---:|---:|---|
| Initial 12 alternating AB/BA pairs | **0.996351** | 959,905.25 | 960,926.83 | **FAIL: median below 1** |
| One pre-registered 24-pair randomized-order confirmation | **0.990706** | 977,741.83 | 968,145.71 | **FAIL: median and mean below 1** |

The initial result is preserved as `results/step3-params-nps-initial-FAILED.txt` and `.json`; the confirmation is `results/step3-params-nps-confirmatory.txt` and `.json`. The confirmation used seed `0x9180c531`, printed its complete order sequence before measurement, retained every sample, and used the same median/mean criteria. No criterion was relaxed after seeing results.

## Noise and binary analysis

An A/A control using the identical base binary on both sides showed substantial measurement noise and order drift: median ratio **1.025779**, pair ratios from **0.897290 to 1.097112**, AB-first median **0.978002**, BA-first median **1.041409**, and an observational bootstrap interval crossing 1 (`results/step3-params-aa-control.txt`, `.json`). Thus the failed candidate measurements do not prove a code regression, but they also do not prove the required equal/higher NPS.

Section-level ELF analysis found identical layout and identical `.text`, `.rodata`, and `.data` contents. `.text` SHA256 was `a4c62151942db02f8910609247e9df0fc767dbf23261f266b5845693b7f2e245` on both sides; only relocation metadata (`.data.rel.ro`) and build ID differed (`results/step3-params-elf-sections.txt`, `results/step3-params-text-identity.txt`). This is consistent with measurement noise rather than a hot-code change, but it is not a substitute for the required NPS gate.

An `objcopy --dump-section` diagnostic altered metadata in duplicate ELF copies. That side effect is preserved in `results/step3-params-objcopy-metadata-audit.txt`; altered copies were excluded from further timing and fresh copies were restored from untouched build outputs before the control/confirmation runs.

## Decision and open requirement

The attempt is rejected because equal/higher NPS was not established. It must not be cited as a successful centralization. **Final Step 3 centralization in `crates/engine/src/search/params.rs` remains an open requirement.** A future attempt needs a genuinely new implementation/measurement strategy and a predeclared valid gate; these failed results must remain visible. Step 3.1 may proceed while this requirement is tracked, but `v0.3-modern-search` must not be tagged until every exit requirement, including centralization, is satisfied with valid evidence.

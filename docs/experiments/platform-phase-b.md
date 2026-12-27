# Phase B — test-only dynamic parallel deep Perft

Base: `65da4b78c204e3c8d339a52d8811faf4196aab9c` (accepted source tree `ca10afcd1d43818409b74a2e876eb9f61e4c14b5`). Branch: `feat/platform-02-parallel-perft`.

## Authority and measurement boundary

The owner's prospective scheduling/dependency amendment authorizes this independent engineering phase while Phase A remains CODE_READY_MEASUREMENT_PENDING. The complete quiet 24-pair A/A remains mandatory and outstanding. No Part II, Step 3.2, search/eval change, or engine-speed optimization is authorized.

All timing collected on the shared/contended host is **DIAGNOSTIC ONLY**. It cannot establish an official speed claim. Existing quiet-machine rules and numerical thresholds are unchanged. Do not interrupt or modify OpenSearch, cargo/rustc, or any unrelated workload.

## Hypothesis

Distributing independent legal root subtrees dynamically across bounded scoped workers will reduce deep test wall time while preserving exact per-FEN counts. Production `perft`, search, and CLI remain unchanged; only integration-test orchestration changes.

## Implementation contract

- Generate every legal root move in stable move-generation order and copy each child `Board`.
- Use `AtomicUsize` tickets for dynamic assignment and bounded `std::thread::scope` workers.
- Run unchanged `perft(&child, depth - 1)` inside workers; queue/result allocation stays outside recursion.
- Default to `available_parallelism()` (platform affinity/quota aware), with positive `BEAGL_PERFT_WORKERS` override and explicit worker-count controls.
- Cap spawned workers at root-task count; serialize top-level pools within each test process to avoid nested full-machine pools. Separate processes have independent gates; the subprocess launcher holds its parent-process gate while a child runs a pool.
- Collect by root index and reduce in deterministic root order with checked `u64` addition, independently of channel arrival order.
- Fail closed on worker panic, missing/duplicate/invalid roots, overflow, invalid worker configuration, and expected/actual mismatch.
- Configuration validation deliberately precedes the depth-zero fast path: valid workers at depth zero return 1, while zero workers or an invalid present override return an error even at depth zero.
- Recover an explicitly poisoned pool-gate mutex with `PoisonError::into_inner`; tests verify both poison reporting and a successful subsequent pool.
- Preserve original test names and CI filters in `perft.rs`; put additional functional tests in separate `perft_parallel.rs` so the original binary retains its five tests.
- Share all standard and special-move fixtures through test-only `perft/fixtures.rs`, which contains no tests, to prevent fixture drift between the original and functional binaries.
- Optional statically dispatched observers instrument the same public worker/channel path. Ordinary deep runs use a no-op observer; tests observe spawned/max-active workers, complete root coverage, dynamic progress, send order, and pool exclusion.

## Functional verification

Cover sequential vs parallel at multiple depths; one and multiple workers; repeated runs; more workers than tasks with observed `spawned == min(workers, roots)` and barrier-observed max-active workers; all six standard FENs in the multi-worker matrix; all eight existing special-move cases; terminal positions; complete root coverage; deterministic reduction; integrated missing/duplicate/invalid/out-of-order/overflow channel messages; mismatch; override parsing and real subprocess pools; invalid present and non-Unicode overrides; injected `available_parallelism` failure; dynamic ticket progress past a blocked root; pool exclusion and poison recovery; injected worker panic followed by a successful pool; and depth-zero configuration precedence.

Run original shallow and deep test names, the new functional binary in debug and release, formatting, clippy, workspace tests, release build, both benches, and strict compliance. Require exact original per-FEN totals: depth 4 = 10,746,536; depth 5 = 469,080,960; depth 6 = 18,839,030,791. Default bench must remain exactly 596,579 nodes.

Cargo test targets unwind even when `[profile.release]` specifies `panic = "abort"`; a disposable minimal-project probe and the release functional suite both verify the injected `WorkerPanic` path. Production release binaries and profiles are unchanged.

## Preserved verification and review history

Evidence is stored in the main worktree's ignored `results/platform-first/02-parallel-perft/` directory:

- [functional-1](/home/dev/beagl-chess/results/platform-first/02-parallel-perft/functional-1/test.log): 10/11 passed; the new align-horizontal fixture was transcribed incorrectly, and sequential Perft proved 929 rather than the accepted 1,030. This was a fixture error, not an engine/parallel mismatch.
- [functional-2](/home/dev/beagl-chess/results/platform-first/02-parallel-perft/functional-2/test.log): after correcting only that fixture, 11/11 passed.
- [workspace-1 Clippy](/home/dev/beagl-chess/results/platform-first/02-parallel-perft/workspace-1/clippy.log): preserved redundant-binding failure; [workspace-2](/home/dev/beagl-chess/results/platform-first/02-parallel-perft/workspace-2/audit-final.json) then passed all eight commands and 20 audited content checks before review-driven additions.
- Independent review 1 returned **NEEDS_CHANGES** for instrumentation and failure-path evidence, while finding the legal-root/Copy-Make/reduction algorithm sound. Its findings led to shared fixtures, observed pools, integrated channel faults, configuration-precedence tests, and release panic coverage.
- [functional-3](/home/dev/beagl-chess/results/platform-first/02-parallel-perft/functional-3/test.log): 19/19 debug tests passed after those additions. [Release functional](/home/dev/beagl-chess/results/platform-first/02-parallel-perft/review-2-compile/release-functional.log) also passed 19/19; [Clippy](/home/dev/beagl-chess/results/platform-first/02-parallel-perft/review-2-compile/clippy.log) exited zero.
- [Release panic-policy probe](/home/dev/beagl-chess/results/platform-first/02-parallel-perft/release-panic-policy-probe.log) preserves the disposable Cargo behavior check.
- [Pre-review depth 4](/home/dev/beagl-chess/results/platform-first/02-parallel-perft/deep-correctness-1/perft_d4.log) passed all six exact counts; it is historical and does not replace final-SHA deep gates.

Final-SHA workspace/deep gates, independent re-review, and exact-SHA CI are required before commit/push. Earlier passes are not represented as final-SHA evidence.

## Diagnostic performance protocol (predeclared before candidate timing)

- Reference: preserved sequential accepted-source logs in `/home/dev/beagl-chess/results/platform-first/01-bench-tools/deep-perft-phase-a-1/` (4.75 s d4, 200.42 s d5, 1055.19 s d6), already labeled uncontrolled/shared-host evidence. Verify the engine source is identical to this branch before using them as the diagnostic reference.
- Candidate: original deep test names with `RUST_TEST_NOCAPTURE=1`, isolated `CARGO_TARGET_DIR`, default available parallelism and explicit worker counts 1, 2, 4, and available maximum where feasible. Record exact command, exit, host load/process snapshot, binary hash, all six per-FEN lines, and wall time.
- Compare like-for-like depth/profile/worker count against sequential reference. Report walls and ratios only as diagnostic observations under contention, with no official speedup acceptance or threshold changed.
- Do not run overlapping assignment-owned CPU-heavy measurements. Read-only review/work may proceed only if it does not invalidate the diagnostic label; never represent the result as quiet evidence.

## Review and checkpoint

Substantial changes require independent diff/test/failure-path review and exact-SHA CI. Preserve raw logs, failures, binary/source identities, review verdicts, and outstanding measurements in the main durable ledger and this phase's ignored results directory. Push only the isolated feature branch after required local gates; no force push, tags, main publication, or Part II.

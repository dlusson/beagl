# Phase A predeclared measurement protocol

Registered before implementing or running the new comparison harness. No engine search/eval/UCI semantics may change.

## Inputs and identities

- Accepted base: `results/platform-first/00-baseline/engine-step3-1-original-frozen`, SHA256 `e5f3e40f28da161977ccee3066a8b2c2add72aa809e7c6d2a33fe4cea431d945`.
- Refs are built separately with the portable workspace release profile before any measurement. Frozen executables are supported directly and hashed before/after. Missing, non-executable, malformed, empty or failed outputs are errors.
- Identical refs/binaries are rejected by default. `--allow-identical` is solely for an explicit A/A harness-noise control; it can never produce an engine-speed claim. A dirty HEAD archived as though clean is an error.

## Workloads

1. **Official:** unchanged `engine bench 4`, all official 40 FENs, cold TT clearing and existing output unchanged. Every recorded run must have exactly 596,579 nodes for the accepted baseline and exact cross-binary node parity.
2. **Long representative UCI workload:** depth 6 on deterministic indices `[0, 1, 10, 11, 20, 25, 30, 34, 35, 36, 37, 38]` from `BENCH_FENS`, covering opening, middlegame, endgame, tactical, promotion and edge positions. Each FEN gets `ucinewgame` and a cold 16 MiB TT. This is separate from, and does not redefine, the official bench.
3. **Semantic parity:** every FEN and every completed UCI iteration in workloads 1–2 compares `depth`, `seldepth`, `score` (including mate), `nodes`, full PV and best move. Only `time` and `nps` are ignored. Official per-FEN node sums must also match the official aggregate.
4. **Fixed-node determinism:** all 40 FENs at commanded `go nodes 50000`, Hash 16, Threads 1, repeated independently for each binary. Compare all semantic fields and best moves. Record the commanded budget separately from last-completed-iteration UCI node reports; never mislabel the latter as actual total budget consumption.
5. **Overhead:** retain external end-to-end wall time, official reported NPS/time, UCI final completed-search time, measured `ucinewgame`+`isready` clear time, and residual IPC/parse/process overhead. Do not remove TT clears or parsing to inflate NPS.

## Timing and decision rule

- Quiet-machine evidence is required before recorded timing: no active builds/matches and load/process state saved. Warmups: **2 per side per workload**, discarded but retained.
- Recorded timing: **24 balanced randomized AB/BA pairs per side order per workload** (12 AB and 12 BA), order seed **`0xA17E2026`**. Save the complete order before the first recorded pair. Run no overlapping CPU-heavy work.
- Every raw command, output, hash, wall time and sample is retained. Pair ratio is always candidate B NPS / baseline A NPS regardless of execution order. The official-workload primary metric is the unchanged `engine bench` reported NPS (including its existing overhead). The long-workload primary metric is search-only NPS: summed final completed-iteration nodes divided by summed engine-reported final search time. Long-workload external-position and whole-process end-to-end NPS are reported separately and are not substituted into the gate.
- Report median paired ratio, arithmetic mean NPS for each side, median NPS, min/max and dispersion, AB-first versus BA-first and first/second-half order effects. A deterministic **10,000-resample percentile bootstrap** of the median paired ratio, seed **`0xB007A11`**, gives an observational 95% interval; document the calculation.
- Correctness requires exact node and semantic parity everywhere. A proven engine-speed gain requires median paired ratio **>= 1**, candidate mean NPS **>= baseline mean**, and bootstrap interval **entirely above 1**. If point gates pass but the interval spans 1, record **inconclusive**, not a gain. Otherwise reject. No gate may be lowered after seeing data.
- At most one confirmation is allowed for a documented measurement problem, with the problem registered before the confirmation. Otherwise no retry-until-lucky.
- Byte-identical artifacts receive identity verification and an A/A noise report only, never an engine-gain claim.

## Required tooling tests

Use fast fake executables/unit fixtures for empty and malformed output, missing samples, failed commands, mismatched nodes, depth/score/PV/best-move mismatches, identical inputs with and without explicit A/A permission, deterministic balanced order generation, and statistics. Then run the real quiet-machine A/A control before any candidate speed claim.

## Pre-timing implementation clarification

No real-engine controlled timing has been run; only fake harness tests and reduced semantic diagnostics exist. Before any real timing, the implemented quiet rule is fixed as follows: the initial check rejects active `cargo`, `rustc`, `cargo-clippy`, `clippy-driver`, or `fastchess` processes and one-minute loadavg >= 2.0. External build/match processes are rechecked before timing and before every recorded pair; load is recorded at those points but not gated there because this run's own semantic/build work can legitimately raise it. Final machine state is also recorded. Only relevant busy-process lines are saved, not unrelated process command lines.

Official raw field `derived_reported_ns` means `nodes * 1e9 / reported NPS`; `external_minus_derived_ns` is an approximate residual, not a directly measured clear/parse overhead. Frozen-binary current-worktree source fields are provenance context, never proof of the executable's source identity. Custom `--long-indices` and `--no-expected-nodes` diagnostic settings are part of the CLI and saved configuration; the fixed aggregate gate remains mandatory for accepted baseline/candidate timing.

## Review-driven pre-timing amendment 2

Independent review 1 returned NEEDS CHANGES. No real-engine controlled timing has been run; only fake tests and reduced semantic diagnostics exist. This amendment is registered before any such timing and tightens, rather than lowers, the original gates.

- **Modes:** default operation is diagnostic and exits 10 on completed diagnostics, never CI-success 0. `--acceptance` is required for `PASS_SPEEDUP` or `AA_CONTROL_COMPLETE` and enforces depth 4, long depth 6, indices `[0,1,10,11,20,25,30,34,35,36,37,38]`, 24 even samples, 2 warmups, seeds `0xA17E2026`/`0xB007A11`, 10,000 resamples, commanded fixed nodes 50,000, expected official nodes 596,579, quiet checking, and 60-second cooldowns. Diagnostic overrides cannot produce a speed verdict. Any REJECT dominates INCONCLUSIVE.
- **Identity:** distinct speed inputs must be verified ref builds or frozen binaries with a strict reviewed manifest tying executable SHA256 to source commit/tree/archive/diff, lockfile, toolchain, build command/environment, and review evidence. Unequal unmanifested frozen hashes are `unverified-provenance` and stop before acceptance timing. Ref builds use the archived directory/toolchain, a sanitized environment allowlist, bounded process groups, and per-ref toolchain logs.
- **Semantic scope:** every warmup and recorded long run, plus an official UCI companion for every recorded official run, is compared per original FEN index and every completed iteration against the frozen base reference; paired semantic SHA256 digests must also match. Fixed-node evidence is expressly limited to commanded-budget repeat determinism and semantic parity. Actual total budget consumption is `null`/not claimed because this UCI interface does not expose it.
- **Primary long-time validity:** every final report must have positive nodes and positive integer milliseconds, with external-search-minus-reported residual no lower than -1 ms. Zero, nonpositive, missing, or externally implausible reports make the primary long metric and run INCONCLUSIVE. No external-NPS substitution or retry-until-lucky is allowed. Official reported NPS remains the official primary metric; companions are correctness evidence, not a replacement metric.
- **Quiet rule:** `ps` nonzero status/stderr or CPU-observation errors fail the run. Relevant external build/match processes are rejected before timing, before every pair, and before/after every timed side; only this run's process group is excluded. A 60-second cooldown precedes the timing load gate and follows the final pair; initial/timing/final one-minute loadavg must be <2.0. Per-side active CPU is read from `/proc/stat` excluding idle/iowait. External active CPU equals system active delta minus `RUSAGE_SELF` plus reaped `RUSAGE_CHILDREN` delta. It must be <= max(0.02 seconds, 1% of elapsed wall), and steal delta <=0.01 seconds; violations are INCONCLUSIVE. This bounds, but cannot prove absence of, every sub-tolerance short-lived interference; raw accounting is retained.
- **Evidence:** exact argv, harness/protocol hashes before/after, sanitized build metadata/toolchains, raw CPU/machine observations, conditional reports, before/after executable hashes, and a final artifact manifest are mandatory. Semantic-only reports explicitly state that no timing/A/A artifacts exist. Disposable Cargo intermediates are excluded from the artifact hash list and final executable hashes remain in identity files.

## Review-driven pre-timing amendment 3

Independent re-review 2 returned NEEDS CHANGES on five code paths. No real-engine controlled timing has been run. The following rules are fixed before any such run and tighten the protocol further.

- **Accepted base and engine identity:** `scripts/bench_compare/acceptance-v1.json` pins accepted commits `bb8d1be78531a2a3369f596fa5c3c28a8c84fab5` and `65da4b78c204e3c8d339a52d8811faf4196aab9c`, accepted frozen binary SHA256 `e5f3e40f28da161977ccee3066a8b2c2add72aa809e7c6d2a33fe4cea431d945`, and engine-source fingerprint `45efe3a36e9aef5124c905bb8496559ccd412c9589701cce452b1441585f851b`. The fingerprint covers `crates/engine/**` (including `crates/engine/src/bench.rs` because official engine-bench behavior must be pinned), root `Cargo.toml`/`Cargo.lock`/`rust-toolchain.toml`/optional `build.rs`, and optional `.cargo/**`; docs and the separate `crates/bench` package are excluded, while engine tests are conservatively included. Whole-tree docs-only differences are controls, never distinct engine candidates. A distinct candidate must have a versioned approval entry matching its fingerprint and commit/binary plus hashed reviewed diff and independent-review evidence; the initial approved-candidate list is empty.
- **Frozen schema 2:** the declared base commit/tree must exist and match. A temporary local Git reconstruction must prove supplied archive = base tree, then supplied binary diff application = declared candidate tree. Candidate lockfile/toolchain content hashes and candidate `bench.rs` FENs come from that reconstructed tree. The manifest and every cited evidence file are rehashed after the run. Schema/hash checks establish mechanical consistency only; independent review and the versioned candidate allowlist remain separate trust gates.
- **Cleanup:** process-group signaling is attempted even when the leader has exited, and final pipe draining has a bounded deadline. This applies to shared bounded commands, official bench, and UCI abort/cleanup paths. Residual cleanup errors fail the run.
- **Semantic-only validity:** invalid reference long timing is checked before the semantic-only branch. Zero/implausible reports therefore produce `DIAGNOSTIC_INCONCLUSIVE` or acceptance `INCONCLUSIVE`, even when semantic mismatches are zero. `real-smoke-4` is the expected reduced example, not a passing timing run.
- **After evidence:** `harness-manifest-after.json` is written on success, inconclusive, and failure exits before equality is checked, so mid-run modifications preserve the actual after-state. It is included in the artifact manifest.

## Review-driven pre-timing amendment 4

Independent review 3 returned NEEDS CHANGES on six additional edge cases. No real-engine controlled timing has been run. These rules are fixed before any such run.

- **Pinned trust root and origin-aware approval:** acceptance always uses `scripts/bench_compare/acceptance-v1.json` with reviewed SHA256 `b8cf4d81d45f090eecd84375c6cee295080a5f1b8d3bcf0f1b7b33f28e129784`; there is no CLI/config override. Manifest and pin changes must be reviewed together. Ref-build approval requires the approved commit. Frozen-manifest approval requires the exact approved binary and, when commits are listed, the approved source-commit relationship. Actual manifest and approval diff/review evidence are hashed before and after every run.
- **Fingerprint/dirty scope:** `.cargo/**` is included in dirty-HEAD rejection and frozen diff pathspecs as well as the fingerprint. Amendment 3's scope wording is clarified: the separate `crates/bench` package and docs are excluded; `crates/engine/src/bench.rs` is intentionally included. The accepted fingerprint remains `45efe3a36e9aef5124c905bb8496559ccd412c9589701cce452b1441585f851b`.
- **Exception-safe finalization:** every run follows primary outcome/error → actual after-evidence snapshots → summary/report → artifact manifest → return or raise. Harness, executable, frozen-provenance, and acceptance-approval after-states are written before mismatch errors are raised. Secondary failures produce `EVIDENCE_FAILURE`; primary and secondary errors are both retained, and artifact finalization is always attempted.
- **UCI initialization:** any post-`Popen` initialization failure, including transcript creation/writing, kills and reaps the new process group and closes all handles inside the constructor before workload-level protection would begin.

## Review-driven pre-timing amendment 5

Independent review 4 found five finalization/early-failure edge cases. No real-engine controlled timing has been run. The following rules are fixed before any such run.

- **Strict acceptance schema:** accepted-base commits must be a list of full 40-character lowercase Git IDs; accepted fingerprints/binaries and candidate evidence hashes must be lowercase SHA256 values; candidate commit/binary collections must be lists of the corresponding full IDs. String containment is never accepted as allowlist matching.
- **Early pin and identity evidence:** validation records initialize the fixed manifest path, expected pin, and observed before-hash before any fallible step. After-verification handles incomplete records without manufacturing `KeyError` and always attempts an actual after-state. Identity preparation populates the outer dictionary and `identity-progress.json` incrementally, so a completed base survives candidate-preparation failure with its observed after-hash.
- **Primary logging failures:** if `failure.json` cannot be written, both the original primary/inconclusive error and the logging error are retained in structured finalization evidence and the persisted decision becomes `EVIDENCE_FAILURE`.
- **No stale success records:** finalization makes at most three record+artifact attempts. Any record or artifact fault appends the secondary error, changes the decision to `EVIDENCE_FAILURE`, rewrites summary/report, and regenerates the artifact manifest after those rewrites. If normal records remain unwritable, a direct minimal `EVIDENCE_FAILURE` summary/report and `final-status.json` are attempted before one final artifact generation. Persistent physical I/O failure is reported rather than hidden; no fault may leave an earlier success decision as the final persisted status.

## Review-driven pre-timing amendment 6

Independent review 5 found three multi-fault/early-record gaps. No real-engine controlled timing has been run. These rules are fixed before any such run.

- **Independent fallback operations:** authoritative `EVIDENCE_FAILURE` status is attempted first. Earlier summary/report/artifact files are moved to a preserved `quarantine/` directory, each fallback record write is retried independently, and artifact generation is always attempted after the last status write. All primary, normal-retry, and fallback errors are aggregated into the raised exception. Quarantine preserves rather than deletes earlier evidence.
- **Durable acceptance records:** an initial `acceptance-validation.json` is written before fallible validation and updated after trusted-path and evidence-registration steps. `AcceptanceEvidenceError` carries primary and record-logging errors into the same finalization channel as other secondary failures.
- **Record-independent after-verification:** acceptance mode always attempts after-verification using the fixed root/pin and pinned manifest, even when the validation record is missing, malformed, or a non-object JSON value. Actual manifest state and every registered approval-evidence path are attempted independently before `acceptance-evidence-after.json` is written.
- **Incremental approval registration:** resolved path, expected hash, and observed before-hash are saved before/after each approval-evidence read. Failure of a later file leaves earlier and current paths available; after-verification also gathers all approval paths from the pinned manifest so a record-write failure cannot erase them.

## Review-driven pre-timing amendment 7

Independent review 6 found two remaining trust/fallback paths. No real-engine controlled timing has been run. These rules are fixed before any such run.

- **Authoritative after-verification root:** every record state, including valid objects, uses only `root/scripts/bench_compare/acceptance-v1.json` and `ACCEPTANCE_MANIFEST_SHA256` for manifest selection and pin comparison. Record path/pin fields are observed state only; mismatches are errors and cannot redirect manifest or approval gathering. Approval entries come only from that pinned manifest.
- **Guarded quarantine and final attempts:** existence testing and quarantine run inside the retried operation. An outer fallback error collector still attempts final status and artifact generation after any unexpected fallback exception, and all errors remain in the aggregated raise. Later record writes and final artifact generation may not be skipped by an existence-check failure.

## Review-driven pre-timing amendment 8

Independent review 7 found four additional fail-closed paths. No real-engine controlled timing has been run. These rules are fixed before any such run and tighten the protocol further.

- **Mixed-outcome precedence:** the workflow owns the partial workload-summary dictionary, so a completed official `REJECT_SPEED_GATE` survives a later long-workload zero-time/inconclusive failure and produces `REJECT`, never a downgrade to `INCONCLUSIVE`. Correctness, process, and evidence exceptions remain `ERROR`/`EVIDENCE_FAILURE`; they are not relabelled as measurement-inconclusive. When a primary error and a secondary timing-evidence error coexist, the aggregate is inconclusive only if both are measurement-inconclusive; otherwise it remains a correctness/evidence error with both messages retained.
- **Cleanup after every leader exit:** shared bounded commands, official bench, and normal UCI `quit` all perform bounded process-group signaling/reaping after successful leader exit as well as on timeout/error. This covers grandchildren with closed or `DEVNULL` pipes and prevents residual CPU contamination of later pairs. Cleanup failures fail the run and are logged.
- **Independent acceptance after-evidence:** fixed-root manifest resolution, observed-record path resolution, both recorded pin fields, manifest hashing/parsing, and every approval path are guarded independently. A symlink loop or read/resolve failure is recorded without skipping later approval files; a correct pin field cannot hide a rogue alternate. `acceptance-evidence-after.json` is attempted before the aggregated error is raised.
- **Independent frozen after-evidence:** manifest and every cited evidence file are attempted independently with partial actual state and per-file errors retained. `provenance-evidence-after-*.json` is attempted before aggregated mismatch/observation errors are raised, including when the first or a later file is missing.

## Review-driven pre-timing amendment 9

Independent review 8 found three additional observation/inventory gaps. No real-engine controlled timing has been run. These rules are fixed before any such run and tighten the protocol further.

- **Version observation and cleanup failures:** `tool_versions` attempts every version command, writes the complete `tool-versions.txt` log, and then raises an aggregated error for any failed command or `BenchError`, including post-success process-group cleanup failures. The workflow cannot convert such an error into a successful verdict.
- **Exact startup inventory:** the harness manifest pins the explicit required files and the exact module/test filenames. Missing explicit files, missing globbed modules/tests, and unregistered modules/tests fail before identity preparation or timing; silent `is_file()` filtering is forbidden. The required predeclared protocol must be present in the exact checkout used for verification/CI, rather than disappearing because `results/` is ignored.
- **Metadata-independent after-observation:** acceptance and frozen after-evidence validate expected-hash metadata independently but still resolve and hash every valid cited path when that metadata is missing, malformed, or non-string. Actual hashes are recorded whenever readable; comparison is made only when valid expected metadata exists, and metadata/observation errors are aggregated without skipping later files.

## Review-driven pre-timing amendment 10

Independent review 9 found three remaining fail-closed gaps. No real-engine controlled timing has been run. These rules are fixed before any such run and tighten the protocol further.

- **Complete acceptance record validation:** after-verification requires `manifest`, `manifest_sha256`, and `expected_manifest_sha256` to be present, non-null strings with the exact fixed path/pin values. Missing, null, non-string, and correct-canonical-plus-invalid-alternate records are errors; fixed-root manifest and approval observation still continue independently and the after-state write is attempted.
- **Recursive exact inventory:** module/test inventory compares root-relative recursive file sets, not bare direct-glob filenames. Nested packages, helpers, and other non-disposable file types must be registered or rejected; symlink identity is rejected. Only `__pycache__` and `.pyc`/`.pyo` disposables are excluded. Fresh-copy and nested-discovery tests align the inventory with recursive `unittest discover` behavior.
- **Complete version-error aggregation:** `tool_versions` catches per-command `Exception` (including raw decoding errors), attempts later commands, guards the final log write, and raises one `BenchError` retaining command, cleanup, and write errors. Full-workflow regressions cover raw exceptions and simultaneous command/log-write failures.
- **Fingerprint scope clarification:** the registered `crates/engine/**` and optional `.cargo/**` scope includes every tracked/input path, including a path with a `target` segment; only `.git` metadata is excluded by the source walker. Disposable root Cargo `target/` is outside these source dirs. The accepted fingerprint remains `45efe3a36e9aef5124c905bb8496559ccd412c9589701cce452b1441585f851b` because the accepted tree has no such input. An end-to-end `run_comparison` regression also preserves official REJECT after long inconclusive.

## Review-driven pre-timing amendment 11

Independent review 10 found three inventory/after-evidence gaps. No real-engine controlled timing has been run. These rules are fixed before any such run and tighten the protocol further; this amendment supersedes amendment 10's shorthand `__pycache__` exclusion wording.

- **Discovery-aligned recursion:** inventory walks through `__pycache__` directories and excludes only actual `.pyc`/`.pyo` payloads. Source files, package initializers, helpers, and every other non-disposable file inside those directories must be registered or rejected, matching recursive `unittest discover` behavior.
- **Partial after-state on every exit:** after-harness observation uses a nonthrowing best-effort inspector that records readable per-file hashes, inventory/observation errors, and symlink targets. `harness-manifest-after.json` is attempted before comparison or aggregated raise even when inventory observation fails; comparison and malformed observer output are independently guarded so later acceptance/executable/artifact finalization still runs.
- **Parent symlink identity:** every root-relative parent and final component of explicit files and inventory scopes is checked with symlink-aware operations. Parent-directory links are recorded/rejected just like final-component links; partial after-state retains their targets rather than silently following them.

## Review-driven pre-timing amendment 12

Independent review 11 found two finalization holes. No real-engine controlled timing has been run. These rules are fixed before any such run and tighten the protocol further.

- **Strict partial-after schema:** the after-manifest must be an object with nonempty string `python`/`platform`, a `files` object containing valid lowercase SHA256/nonnegative integer byte records, a string-list `errors`, and a string-mapping `symlinks`. Schema validation, file/runtime metadata comparison, observation-error extraction, and symlink handling are independently guarded. Every nonempty symlink mapping is an error even when `errors` is empty; missing/malformed fields cannot preserve a successful verdict. `python` and `platform` are compared before/after as well as file hashes.
- **Non-following acceptance-entry detection and last-resort fallback:** diagnostic acceptance-record detection uses guarded `lstat`, never following a symlink. An entry or an observation failure triggers acceptance after-verification; `FileNotFoundError` alone means no entry. Unknown stat errors are recorded and verification is still attempted. The complete after-evidence call has an outer last-resort guard, with independent executable/provenance after-hash fallback before summary/report/artifact finalization. Diagnostic symlink-loop, injected-stat, malformed-return, and outer-abort regressions are required.

## Review-driven pre-timing amendment 13

Independent review 12 found that the outer fallback retried only executable evidence. No real-engine controlled timing has been run. This rule is fixed before any such run and tightens the protocol further.

- **Complete independent after-evidence fallback:** harness observation/write/schema/identity comparison, acceptance-entry detection/verification, and executable/provenance after-hashes are separate operations sharing one operation list in normal and outer-fallback paths. Every operation is attempted independently, partial errors are retained, and an abort in one does not skip the others or summary/report/artifact finalization. Outer-abort regressions require `harness-manifest-after.json` and its artifact entry in diagnostic mode, plus `acceptance-evidence-after.json` and its artifact entry in acceptance mode.

## Review-driven pre-timing amendment 14

Independent review 13 found two abort-boundary issues in the fallback itself. No real-engine controlled timing has been run. These rules are fixed before any such run and tighten the protocol further.

- **Single guarded operation materialization:** the after-evidence operation tuple is materialized once under a guard and the exact same tuple is reused for normal collection and any fallback; no second factory call is allowed. Factory/materialization failure is appended to the shared error sink and still enters summary/report/artifact fallback.
- **Shared errors and first-pass history:** every after-evidence helper appends directly into the same error sink across normal and fallback attempts, so iterator/operation aborts cannot erase earlier errors. Before fallback overwrites after-files, readable first-pass harness/acceptance/executable/provenance after-files are copied into `after-evidence-history/attempt-1/`; copy failures are also retained. Factory-abort, iterator-late-abort, and full-workflow transient-error/history regressions are required.

## Review-driven pre-timing amendment 15

Independent review 14 found that first-pass history skipped symlinked after-files. No real-engine controlled timing has been run. This rule is fixed before any such run and tightens the protocol further.

- **Classify every history candidate with `lstat`:** regular files are copied; symlinks retain their link text in `.symlink.txt` sidecars and, when readable, exact target bytes in `.target` plus SHA256 in `.target.sha256`. Broken links, nonregular entries, target-read failures, and copy/write failures append evidence errors rather than being silently skipped. Sidecars are regular files and must appear in the artifact manifest. Direct readable/broken/nonregular tests, full-workflow symlink-rewrite coverage, all after-file-type sentinels, and copy-fault injection are required.

## Review-driven pre-timing amendment 16

Independent review 15 found destination/parent symlink overwrite risks in history writing. No real-engine controlled timing has been run. These rules are fixed before any such run and tighten the protocol further.

- **No-follow atomic history writes:** every absolute parent is opened dirfd-relative with `O_NOFOLLOW`; history children are opened the same way. Writes use exclusive regular temporary files in the destination directory followed by atomic `replace`, so destination symlinks are replaced rather than followed and external targets cannot be overwritten. Final `lstat` must confirm a regular file. Target-byte and hash-sidecar writes are independently guarded.
- **Symlink-safe artifact evidence:** artifact files are hashed through no-follow descriptors with regular-file and metadata-stability checks. Symlinks/nonregular entries are recorded in `errors`/`symlinks`, never hashed as ordinary files, and raise after the manifest is written. The manifest itself is written via a regular temporary file and atomic replacement. Direct destination/parent-symlink and full-workflow regressions must prove external sentinels unchanged and preserved destinations regular.

## Review-driven pre-timing amendment 17

Independent review 16 found three remaining evidence-integrity gaps. No real-engine controlled timing has been run. These rules are fixed before any such run and tighten the protocol further without changing any workload or speed gate.

- **No-follow after-evidence JSON replacement:** workflow, acceptance, and frozen-provenance JSON records use the shared dirfd-relative `O_NOFOLLOW` atomic writer. Parent links are rejected, destination links are replaced rather than followed, and final regular-file identity is checked. Full-workflow and direct writer regressions must prove both the original link target and independent external sentinels remain byte-for-byte unchanged while the rewritten destination is regular.
- **Stable artifact pathname identity:** hashing opens the parent and artifact without following links, then compares device, inode, mode, size, `mtime_ns`, `ctime_ns`, and link count across the descriptor, pathname, and parent before/after reading. The absolute parent is reopened and compared to detect rename replacement. A pathname replaced by a symlink during reading is recorded with its raw target in `symlinks`/`errors`, omitted from clean `files`, and raises after the manifest is written; a deterministic mid-`os.read` replacement regression is required.
- **Raw link bytes and per-candidate history isolation:** symlink text is preserved with `os.fsencode`, including non-UTF-8 Linux targets, rather than strict UTF-8 encoding. Every after-evidence history candidate has an independent exception boundary so encoding, stat, readlink, target-read, or copy faults cannot skip later candidates. A byte-level `0xff` target regression must preserve the exact link/target bytes and a later regular `hashes-after.json` sentinel.

## Review-driven pre-timing amendment 18

Independent review 17 found two double-fault/parent-replacement gaps. No real-engine controlled timing has been run. These rules are fixed before any such run and tighten the protocol further without changing any workload or speed gate.

- **Parent-checked final artifact manifest:** the final manifest uses the same shared no-follow atomic JSON writer as other evidence. The writer reopens the absolute parent and compares device/inode identity before returning success; once replacement succeeds it never unlinks a pathname that could have been replaced by another entrant. Post-hash/pre-manifest and mid-replace parent-swap regressions must leave external sentinels unchanged and fail closed, and a successful-replace regression must reject any unexpected post-replace unlink.
- **Primary plus cleanup error preservation:** atomic-write and artifact-hash cleanup independently attempts every close/unlink and aggregates secondary failures with the primary exception. `ArtifactSymlinkError` retains its type and target while its cleanup failures are added to the manifest errors; generic primary failures retain their cause and both messages. Write-plus-unlink and symlink-plus-close regressions are mandatory.
- **Nonblocking regular-file validation:** artifact and history reads use `O_NONBLOCK` plus descriptor `fstat` regular-file validation so a FIFO installed during a pathname race cannot block evidence collection. Artifact stat/open and history symlink-target FIFO regressions must fail promptly, record the error, and continue later independent evidence.

## Review-driven pre-timing amendment 19

Independent review 18 found one ambiguous-replace deletion risk. No real-engine controlled timing has been run. This rule is fixed before any such run and tightens the protocol further without changing any workload or speed gate.

- **Replacement-attempt latch:** core and history writers record that `os.replace` was attempted before calling it and never unlink the temporary pathname afterward, even when replacement returns an ambiguous error. This preserves any new entrant that reused the source name; replace-success-then-raise regressions must prove the entrant and destination bytes survive in both writers. Parent identity tests must include a real different directory, not only a symlink rejected during traversal, to exercise device/inode comparison directly.

## Review-driven pre-timing amendment 20

Exact-SHA detached-worktree verification of commit `66a0f2302d36ddd4583f04eae2d16d014e9c58e3` exposed a schema-2 reconstruction bug after the review-19 CODE_READY verdict. No real-engine controlled timing has been run. The registered requirement is unchanged: supplied archive must equal the base tree and archive plus diff must equal the candidate tree. This amendment clarifies the implementation rule before any such run.

- **Force-tracked ignored inputs:** `git archive` contains tracked files even when `.gitignore` excludes their paths. Reconstruction must therefore use `git add --force -A` both after archive extraction and after diff application; plain `git add -A` incorrectly drops force-tracked ignored files from the temporary index. An end-to-end regression must cover an ignored tracked file in the base archive and another introduced by the candidate diff, with exact base/candidate tree equality, lockfile/toolchain hashes, engine fingerprint, and all 40 FENs. The previous CODE_READY applies only to the prior revision; the fix requires fresh independent review and exact-SHA verification.

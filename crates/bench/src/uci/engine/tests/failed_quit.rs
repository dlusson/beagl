//! Failed-quit-write controls (parent correction 5, binding finding 1).
//!
//! The direct `try_wait` immediately after a failed quit write must capture
//! `quit_deadline.expired()` BEFORE accepting `Ok(Some(status))` — the same
//! observation-deadline rule as `wait_exit`/`cleanup_child`. Split into a
//! deterministic ON-TIME control (only the write error is recorded) and a
//! deterministic LATE control (write error + late-observation Timeout, in
//! that order). Helpers are shared with the parent `tests` module.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use super::super::super::error::{EngineErrors, ErrorKind, ErrorStage};
use super::super::{ChildState, UciEngine};
use super::{Counters, CountingOps, fast_timeouts, sh_spawn, temp_script, wait_gone};

/// Structured comparison of two error collections: stage, kind, message.
fn signature(errors: &EngineErrors) -> Vec<(ErrorStage, ErrorKind, String)> {
    errors
        .errors
        .iter()
        .map(|error| (error.stage, error.kind, error.message.clone()))
        .collect()
}

#[test]
fn failed_quit_write_is_recorded_even_when_reap_is_confirmed() {
    // ON-TIME control (deterministic classification): the mock answers the
    // handshake and exits 0 immediately. `shutdown()` creates quit_deadline
    // at its OWN entry — after the 200 ms sleep — and the quit write fails
    // with EPIPE within microseconds of entry, far inside the 100 ms quit
    // budget, so the immediate try_wait observes the exit ON TIME. Exactly
    // one structured error (the write error) is recorded; the reap is
    // retained; cleaned stays false (strict failed-quit-write=incomplete);
    // no kill happens after the confirmed reap. A second shutdown returns
    // the identical terminal result with unchanged kill/try_wait counts.
    let script = temp_script("#!/bin/sh\nread line\nprintf 'id name T\\nuciok\\n'\nexit 0\n");
    let counters = Arc::new(Counters::default());
    let ops = CountingOps::new(Arc::clone(&counters), None, None);
    let spawn = |path: &Path| sh_spawn(path);
    let mut engine = UciEngine::new_with(&script, &fast_timeouts(), Box::new(ops), &spawn)
        .expect("handshake succeeds");
    let pid = engine.child_id();
    std::thread::sleep(Duration::from_millis(200)); // let the engine exit

    let first = engine
        .shutdown()
        .expect_err("failed quit write must be recorded");
    assert_eq!(first.errors.len(), 1, "{first}");
    let error = &first.errors[0];
    assert_eq!(error.stage, ErrorStage::Cleanup, "{error}");
    assert_eq!(error.kind, ErrorKind::Eof, "{error}");
    assert!(error.message.contains("closed stdin"), "{error}");
    assert!(!engine.cleaned, "strict failed-quit-write=incomplete");
    assert!(
        matches!(engine.state, ChildState::Reaped(status) if status.success()),
        "the confirmed reap is retained"
    );
    assert_eq!(
        counters.kills.load(Ordering::SeqCst),
        0,
        "no kill after the confirmed reap"
    );
    let waits_after_first = counters.waits.load(Ordering::SeqCst);
    let writes_after_first = engine.write_attempts;

    let second = engine
        .shutdown()
        .expect_err("terminal result must be the identical failure");
    assert_eq!(signature(&second), signature(&first));
    assert_eq!(counters.kills.load(Ordering::SeqCst), 0);
    assert_eq!(
        counters.waits.load(Ordering::SeqCst),
        waits_after_first,
        "no new try_wait from the terminal repeated call"
    );
    assert_eq!(
        engine.write_attempts, writes_after_first,
        "no new write attempt from the terminal repeated call (correction 5, item 4)"
    );
    wait_gone(pid, Duration::from_secs(2), "quit-write failure reap");
    let _ = std::fs::remove_file(&script);
}

#[test]
fn failed_quit_write_late_observation_records_write_error_and_late_timeout() {
    // LATE control (deterministic): the mock handshakes, then duplicates
    // the stdin pipe read end to fd 3 and backgrounds a holder that keeps
    // that read end open (`0<&3`; stdout closed via `1>&-`) while the mock
    // itself exits 0. Note: a plain `sleep 3 &` would NOT hold the pipe —
    // dash assigns /dev/null as stdin to background jobs — which is why the
    // explicit `exec 3<&0` + `0<&3` is required. The direct child is
    // therefore dead — try_wait observes exit 0 — while client writes
    // neither EPIPE nor succeed once the kernel pipe buffer is full. The
    // test fills the pipe, so the quit write blocks until the quit budget
    // expires (a Timeout write error); the immediate try_wait that follows
    // then deterministically observes the exit AFTER quit_deadline.
    // Correction 5 requires the late observation Timeout appended AFTER the
    // write error (exact stage/kind/message/order), the reap retained,
    // cleaned=false, and no kill after the confirmed reap. A second
    // shutdown must return the identical complete failure with unchanged
    // kill/try_wait/WRITE counters (item 4): the explicit per-engine
    // `write_attempts` counter (test-only, cfg(test)-gated field incremented
    // in `write_with_deadline`; production builds do not contain it) is
    // recorded after the first shutdown and required unchanged after the
    // second; the elapsed bound is kept only as a secondary diagnostic.
    let pidfile = temp_script("").with_extension("failedquitholder");
    let script = temp_script(&format!(
        "#!/bin/sh\nread line\nprintf 'id name T\\nuciok\\n'\nexec 3<&0\nsleep 3 0<&3 1>&- &\necho $! > '{}'\nexit 0\n",
        pidfile.display()
    ));
    let mut timeouts = fast_timeouts();
    timeouts.write = Duration::from_millis(100); // fast pipe-fill probe
    let counters = Arc::new(Counters::default());
    let ops = CountingOps::new(Arc::clone(&counters), None, None);
    let spawn = |path: &Path| sh_spawn(path);
    let mut engine =
        UciEngine::new_with(&script, &timeouts, Box::new(ops), &spawn).expect("handshake succeeds");
    let leader = engine.child_id();

    // Fill the stdin pipe: the holder keeps the read end open but never
    // reads, so writes succeed until the buffer is full and then block
    // until the per-write budget expires. The Err that ends the loop must
    // be a Timeout (blocked on the full pipe) — an Eof would mean EPIPE
    // (the holder failed to keep the read end open) and fails the test.
    let line = "x".repeat(8192);
    let mut filled = 0usize;
    let mut blocked = false;
    for _ in 0..32 {
        match engine.command(&line, ErrorStage::Search) {
            Ok(()) => filled += 1,
            Err(error) => {
                assert_eq!(
                    error.kind,
                    ErrorKind::Timeout,
                    "fill write must block on the full pipe, not EPIPE: {error}"
                );
                blocked = true;
                break;
            }
        }
    }
    assert!(filled >= 1, "full-line writes landed before the block");
    assert!(blocked, "the pipe must be full (a write blocked)");

    let first = engine
        .shutdown()
        .expect_err("late failed quit write must be incomplete");
    assert_eq!(first.errors.len(), 2, "{first}");
    // Deterministic order: the failed write first, then the late observation.
    assert_eq!(first.errors[0].stage, ErrorStage::Cleanup, "{first}");
    assert_eq!(first.errors[0].kind, ErrorKind::Timeout, "{first}");
    assert_eq!(
        first.errors[0].message, "timed out waiting to write to engine stdin",
        "the blocked quit write consumed the quit budget: {first}"
    );
    assert_eq!(first.errors[1].stage, ErrorStage::Cleanup, "{first}");
    assert_eq!(first.errors[1].kind, ErrorKind::Timeout, "{first}");
    assert_eq!(
        first.errors[1].message,
        "engine exit was first observed after the quit budget; the late reap is \
         retained for ownership but the quit timeout stands",
        "late-observation error appended after the write error: {first}"
    );
    assert!(!engine.cleaned, "cleaned must stay false");
    assert!(
        matches!(engine.state, ChildState::Reaped(status) if status.success()),
        "the late reap is retained for ownership"
    );
    assert_eq!(
        counters.kills.load(Ordering::SeqCst),
        0,
        "no kill after the confirmed reap"
    );
    let waits_after_first = counters.waits.load(Ordering::SeqCst);
    assert!(waits_after_first >= 1, "the direct try_wait ran");
    // Correction 5, item 4: the explicit write-attempt counter is the
    // proof of no further write; the elapsed bound below is only a
    // secondary diagnostic.
    let writes_after_first = engine.write_attempts;
    assert!(writes_after_first >= 2, "handshake + quit writes counted");

    let started = Instant::now();
    let second = engine
        .shutdown()
        .expect_err("terminal result must be the identical complete failure");
    let second_elapsed = started.elapsed();
    assert_eq!(signature(&second), signature(&first));
    assert_eq!(counters.kills.load(Ordering::SeqCst), 0);
    assert_eq!(
        counters.waits.load(Ordering::SeqCst),
        waits_after_first,
        "no new try_wait from the terminal repeated call"
    );
    assert_eq!(
        engine.write_attempts, writes_after_first,
        "NO further write attempt from the terminal repeated call (correction 5, \
         item 4 — the required proof; kills/try_wait/write counters all unchanged)"
    );
    // Secondary diagnostic only (scheduler-dependent, not the proof): a
    // write attempt on the full pipe would block for the whole 100 ms quit
    // budget, so a fast return is consistent with the counter proof above.
    assert!(
        second_elapsed < Duration::from_millis(50),
        "secondary diagnostic: the call returned in {second_elapsed:?}"
    );

    // Census cleanup: the leader was reaped by shutdown; the holder exits
    // naturally on its own and was never signaled.
    wait_gone(leader, Duration::from_secs(2), "leader reap");
    let holder: u32 = std::fs::read_to_string(&pidfile)
        .expect("holder pidfile")
        .trim()
        .parse()
        .expect("holder pid");
    wait_gone(holder, Duration::from_secs(5), "holder natural exit");
    let _ = std::fs::remove_file(&script);
    let _ = std::fs::remove_file(&pidfile);
}

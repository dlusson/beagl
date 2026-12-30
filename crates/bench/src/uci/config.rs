//! Timeout policy for the bounded UCI client.
//!
//! These are harness policy defaults, not engine time/node policy: the
//! engine always receives the exact `go nodes N` budget from the caller.
//! Tests use `fast_timeouts()`-style small values via
//! `run_benchmark_bounded`.

use std::time::Duration;

#[derive(Clone, Copy, Debug)]
pub struct TimeoutConfig {
    /// Budget for `Command::spawn` itself. Spawn is not cancellable; this
    /// only detects a late return afterwards (see `UciEngine::new` docs).
    pub spawn: Duration,
    /// Absolute budget for the whole `uci`/`uciok` handshake.
    pub handshake: Duration,
    /// Per-write budget (each command write is also capped by its
    /// operation's absolute deadline).
    pub write: Duration,
    /// Absolute budget for one `ucinewgame`/options/`isready`/`readyok`
    /// round trip.
    pub ready: Duration,
    /// Absolute budget for one `go nodes N` ... `bestmove` search.
    pub search: Duration,
    /// Budget for the `quit` wait before kill escalation.
    pub quit: Duration,
    /// Budget for the post-`kill` exit wait.
    pub kill: Duration,
    /// Overall shutdown budget, including the post-reap pipe drain.
    pub cleanup: Duration,
}

impl TimeoutConfig {
    /// Validates the policy budgets before any engine is spawned: every
    /// budget must be positive and within [`MAX_BUDGET`](super::deadline::MAX_BUDGET).
    pub fn validate(&self) -> Result<(), String> {
        let budgets = [
            ("spawn", self.spawn),
            ("handshake", self.handshake),
            ("write", self.write),
            ("ready", self.ready),
            ("search", self.search),
            ("quit", self.quit),
            ("kill", self.kill),
            ("cleanup", self.cleanup),
        ];
        for (name, budget) in budgets {
            if budget.is_zero() {
                return Err(format!("timeout budget {name} must be positive"));
            }
            if budget > super::deadline::MAX_BUDGET {
                return Err(format!(
                    "timeout budget {name} exceeds the {}s maximum",
                    super::deadline::MAX_BUDGET.as_secs()
                ));
            }
        }
        Ok(())
    }
}

impl Default for TimeoutConfig {
    fn default() -> Self {
        Self {
            spawn: Duration::from_secs(10),
            handshake: Duration::from_secs(30),
            write: Duration::from_secs(10),
            ready: Duration::from_secs(30),
            search: Duration::from_secs(120),
            quit: Duration::from_secs(5),
            kill: Duration::from_secs(5),
            cleanup: Duration::from_secs(10),
        }
    }
}

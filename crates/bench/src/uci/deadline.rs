//! Absolute deadlines. Every bounded operation computes one absolute
//! instant up front; waits re-check the remaining budget instead of
//! extending per byte, per line, or per retry.

use std::time::{Duration, Instant};

/// Upper bound for any single budget. Larger public inputs are clamped
/// here and rejected by `TimeoutConfig::validate`, so `Instant` addition
/// can never overflow and panic.
pub const MAX_BUDGET: Duration = Duration::from_secs(86_400);

#[derive(Clone, Copy, Debug)]
pub struct Deadline {
    at: Instant,
}

impl Deadline {
    /// Absolute deadline `duration` from now. The duration is clamped to
    /// [`MAX_BUDGET`] and the addition is checked: an unrepresentable
    /// instant degrades to "already expired" (fail-closed), never a panic.
    pub fn after(duration: Duration) -> Self {
        let now = Instant::now();
        let at = now.checked_add(duration.min(MAX_BUDGET)).unwrap_or(now);
        Self { at }
    }

    /// Remaining budget, or `None` once expired.
    pub fn remaining(&self) -> Option<Duration> {
        self.at.checked_duration_since(Instant::now())
    }

    pub fn expired(&self) -> bool {
        self.remaining().is_none()
    }

    /// The earlier of two deadlines.
    pub fn min(self, other: Deadline) -> Deadline {
        if self.at <= other.at { self } else { other }
    }
}

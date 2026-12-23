use std::time::{Duration, Instant};

use super::SearchLimit;

#[derive(Debug)]
pub struct TimeManager {
    started: Instant,
    soft: Option<Duration>,
    hard: Option<Duration>,
}

impl TimeManager {
    #[cfg(test)]
    pub fn new(limit: SearchLimit) -> Self {
        Self::new_at(limit, Instant::now())
    }

    pub fn new_at(limit: SearchLimit, started: Instant) -> Self {
        let (soft, hard) = match limit {
            SearchLimit::MoveTime(duration) => (Some(duration), Some(duration)),
            SearchLimit::Clock {
                remaining,
                increment,
            } => {
                let remaining_ms = milliseconds(remaining);
                let increment_ms = milliseconds(increment);
                let usable_ms = remaining_ms.saturating_sub(20);
                let base_ms = u128::from(usable_ms / 25) + u128::from(increment_ms) * 3 / 4;
                let hard_ms = (base_ms * 2).min(u128::from(usable_ms / 3));
                let soft_ms = (base_ms * 6 / 10).min(hard_ms);
                (
                    Some(duration_from_wide_millis(soft_ms)),
                    Some(duration_from_wide_millis(hard_ms)),
                )
            }
            _ => (None, None),
        };
        Self {
            started,
            soft,
            hard,
        }
    }

    pub fn soft_exceeded(&self) -> bool {
        self.soft
            .is_some_and(|limit| self.started.elapsed() >= limit)
    }

    pub fn hard_exceeded(&self) -> bool {
        self.hard
            .is_some_and(|limit| self.started.elapsed() >= limit)
    }
}

fn milliseconds(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

fn duration_from_wide_millis(value: u128) -> Duration {
    Duration::from_millis(u64::try_from(value).unwrap_or(u64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clock(remaining_ms: u64, increment_ms: u64) -> SearchLimit {
        SearchLimit::Clock {
            remaining: Duration::from_millis(remaining_ms),
            increment: Duration::from_millis(increment_ms),
        }
    }

    #[test]
    fn explicit_zero_time_stops_and_depth_has_no_clock() {
        let immediate = TimeManager::new(SearchLimit::MoveTime(Duration::ZERO));
        assert!(immediate.soft_exceeded());
        assert!(immediate.hard_exceeded());
        let depth = TimeManager::new(SearchLimit::Depth(4));
        assert!(!depth.soft_exceeded());
        assert!(!depth.hard_exceeded());
    }

    #[test]
    fn clock_formula_applies_overhead_increment_and_distinct_limits() {
        let manager = TimeManager::new(clock(1_000, 100));
        // usable = 980; base = 980 / 25 + 100 * 3 / 4 = 114 ms.
        assert_eq!(manager.soft, Some(Duration::from_millis(68)));
        assert_eq!(manager.hard, Some(Duration::from_millis(228)));
    }

    #[test]
    fn supplied_start_time_includes_pre_worker_setup() {
        let started = Instant::now() - Duration::from_millis(100);
        let manager =
            TimeManager::new_at(SearchLimit::MoveTime(Duration::from_millis(50)), started);
        assert!(manager.soft_exceeded());
        assert!(manager.hard_exceeded());
    }

    #[test]
    fn soft_is_capped_by_hard_for_extreme_clocks_and_increments() {
        let capped = TimeManager::new(clock(100, 100));
        assert_eq!(capped.soft, Some(Duration::from_millis(26)));
        assert_eq!(capped.hard, Some(Duration::from_millis(26)));

        for (remaining, increment) in [(0, 0), (10, 0), (1_000, u64::MAX), (0, u64::MAX)] {
            let manager = TimeManager::new(clock(remaining, increment));
            let soft = manager.soft.unwrap();
            let hard = manager.hard.unwrap();
            assert!(soft <= hard, "soft {soft:?} exceeds hard {hard:?}");
        }

        let extreme = TimeManager::new(clock(1_000, u64::MAX));
        assert_eq!(extreme.soft, Some(Duration::from_millis(326)));
        assert_eq!(extreme.hard, Some(Duration::from_millis(326)));

        let wide = TimeManager::new(clock(u64::MAX, u64::MAX));
        let expected = Duration::from_millis(6_148_914_691_236_517_198);
        assert_eq!(wide.soft, Some(expected));
        assert_eq!(wide.hard, Some(expected));
    }
}

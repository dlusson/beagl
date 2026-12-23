use std::time::{Duration, Instant};

use super::SearchLimit;

#[derive(Debug)]
pub struct TimeManager {
    started: Instant,
    soft: Option<Duration>,
    hard: Option<Duration>,
}

impl TimeManager {
    pub fn new(limit: SearchLimit) -> Self {
        let limit = match limit {
            SearchLimit::MoveTime(duration) => Some(duration),
            _ => None,
        };
        Self {
            started: Instant::now(),
            soft: limit,
            hard: limit,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_zero_time_stops_and_depth_has_no_clock() {
        let immediate = TimeManager::new(SearchLimit::MoveTime(Duration::ZERO));
        assert!(immediate.soft_exceeded());
        assert!(immediate.hard_exceeded());
        let depth = TimeManager::new(SearchLimit::Depth(4));
        assert!(!depth.soft_exceeded());
        assert!(!depth.hard_exceeded());
    }
}

//! Root aspiration window state (Step 3.3).
//!
//! The window is a tiny stack value; it never allocates and only performs
//! saturating/clamped integer arithmetic so scores cannot overflow `i16`.

use crate::types::{INFINITY, MATE_BOUND, Score};

use super::params::{ASPIRATION_INITIAL_DELTA, ASPIRATION_MAX_RETRIES, ASPIRATION_MIN_DEPTH};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AspirationResult {
    InWindow,
    FailLow,
    FailHigh,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct AspirationWindow {
    alpha: Score,
    beta: Score,
    delta: i16,
    retries: u8,
    limited: bool,
}

impl AspirationWindow {
    pub(super) const fn full() -> Self {
        Self {
            alpha: Score(-INFINITY.0),
            beta: INFINITY,
            delta: ASPIRATION_INITIAL_DELTA,
            retries: 0,
            limited: false,
        }
    }

    /// Build the root window for a depth. Unsuitable scores (before the
    /// minimum depth, mate/near-mate scores, and non-finite scores) keep a full
    /// window so they cannot be misclassified or narrowed around a mate band.
    pub(super) fn for_depth(previous: Score, depth: u32) -> Self {
        let lower = i32::from(previous.0) - i32::from(ASPIRATION_INITIAL_DELTA);
        let upper = i32::from(previous.0) + i32::from(ASPIRATION_INITIAL_DELTA);
        let suitable = depth >= ASPIRATION_MIN_DEPTH
            && !previous.is_mate()
            && previous.0 > -INFINITY.0
            && previous.0 < INFINITY.0
            && upper < i32::from(MATE_BOUND.0)
            && lower > -i32::from(MATE_BOUND.0);
        if !suitable {
            return Self::full();
        }
        Self {
            alpha: Score(clamp_bound(lower)),
            beta: Score(clamp_bound(upper)),
            delta: ASPIRATION_INITIAL_DELTA,
            retries: 0,
            limited: true,
        }
    }

    pub(super) const fn alpha(&self) -> Score {
        self.alpha
    }

    pub(super) const fn beta(&self) -> Score {
        self.beta
    }

    pub(super) fn classify(&self, score: Score) -> AspirationResult {
        if score <= self.alpha {
            AspirationResult::FailLow
        } else if score >= self.beta {
            AspirationResult::FailHigh
        } else {
            AspirationResult::InWindow
        }
    }

    /// Widen after a fail-low. The upper bound moves to the midpoint of the
    /// old bounds (Stockfish-style), the lower bound widens by `delta`, and
    /// `delta` doubles. Once retries are exhausted or a bound cannot widen,
    /// fall back to the full window.
    pub(super) fn widen_low(&mut self, score: Score) {
        if !self.limited || self.retries >= ASPIRATION_MAX_RETRIES || self.alpha.0 <= -INFINITY.0 {
            *self = Self::full();
            return;
        }
        let old_alpha = self.alpha.0;
        let widened = (i32::from(old_alpha) - i32::from(self.delta))
            .min(i32::from(score.0) - i32::from(self.delta));
        let new_alpha = clamp_bound(widened);
        let midpoint = ((i32::from(old_alpha) + i32::from(self.beta.0)) / 2) as i16;
        self.alpha = Score(new_alpha);
        if midpoint > new_alpha && midpoint < self.beta.0 {
            self.beta = Score(midpoint);
        }
        self.delta = self.delta.saturating_mul(2);
        self.retries += 1;
    }

    /// Widen after a fail-high; the lower bound is unchanged.
    pub(super) fn widen_high(&mut self, score: Score) {
        if !self.limited || self.retries >= ASPIRATION_MAX_RETRIES || self.beta.0 >= INFINITY.0 {
            *self = Self::full();
            return;
        }
        let widened = (i32::from(self.beta.0) + i32::from(self.delta))
            .max(i32::from(score.0) + i32::from(self.delta));
        self.beta = Score(clamp_bound(widened));
        self.delta = self.delta.saturating_mul(2);
        self.retries += 1;
    }

    #[cfg(test)]
    pub(super) const fn retries(&self) -> u8 {
        self.retries
    }

    #[cfg(test)]
    pub(super) const fn is_full(&self) -> bool {
        !self.limited && self.alpha.0 == -INFINITY.0 && self.beta.0 == INFINITY.0
    }
}

fn clamp_bound(value: i32) -> i16 {
    value.clamp(i32::from(-INFINITY.0), i32::from(INFINITY.0)) as i16
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_window_is_used_before_minimum_depth_and_for_unsuitable_scores() {
        assert_eq!(
            AspirationWindow::for_depth(Score(50), 3),
            AspirationWindow::full()
        );
        for previous in [
            Score(MATE_BOUND.0),
            Score(-MATE_BOUND.0),
            Score::mated_at(3),
            Score(MATE_BOUND.0 - 5),
            Score(-MATE_BOUND.0 + 5),
            INFINITY,
            Score(-INFINITY.0),
        ] {
            let window = AspirationWindow::for_depth(previous, 8);
            assert!(window.is_full(), "{previous:?} must keep the full window");
        }
    }

    #[test]
    fn bounded_window_centers_on_previous_score_at_depth_four() {
        let window = AspirationWindow::for_depth(Score(100), 4);
        assert!(!window.is_full());
        assert_eq!(window.alpha(), Score(50));
        assert_eq!(window.beta(), Score(150));
        assert_eq!(window.retries(), 0);
    }

    #[test]
    fn classification_uses_inclusive_failure_bounds() {
        let window = AspirationWindow::for_depth(Score(100), 4);
        assert_eq!(window.classify(Score(49)), AspirationResult::FailLow);
        assert_eq!(window.classify(Score(50)), AspirationResult::FailLow);
        assert_eq!(window.classify(Score(51)), AspirationResult::InWindow);
        assert_eq!(window.classify(Score(149)), AspirationResult::InWindow);
        assert_eq!(window.classify(Score(150)), AspirationResult::FailHigh);
        assert_eq!(window.classify(Score(151)), AspirationResult::FailHigh);
    }

    #[test]
    fn fail_low_widens_lower_bound_and_shifts_upper_to_midpoint() {
        let mut window = AspirationWindow::for_depth(Score(100), 4);
        window.widen_low(Score(100));
        assert_eq!(window.alpha(), Score(0));
        assert_eq!(window.beta(), Score(100));
        assert_eq!(window.retries(), 1);
        window.widen_low(Score(100));
        assert_eq!(window.alpha(), Score(-100));
        assert_eq!(window.beta(), Score(50));
        assert_eq!(window.retries(), 2);
        assert!(!window.is_full());
    }

    #[test]
    fn fail_high_widens_only_upper_bound_and_doubles_delta() {
        let mut window = AspirationWindow::for_depth(Score(100), 4);
        window.widen_high(Score(100));
        assert_eq!(window.alpha(), Score(50));
        assert_eq!(window.beta(), Score(200));
        assert_eq!(window.retries(), 1);
        window.widen_high(Score(100));
        assert_eq!(window.alpha(), Score(50));
        assert_eq!(window.beta(), Score(300));
        assert_eq!(window.retries(), 2);
        assert!(!window.is_full());
    }

    #[test]
    fn retry_cap_falls_back_to_full_window_in_both_directions() {
        let mut low = AspirationWindow::for_depth(Score(100), 4);
        for _ in 0..ASPIRATION_MAX_RETRIES {
            assert!(!low.is_full());
            low.widen_low(Score(100));
        }
        assert!(!low.is_full());
        assert_eq!(low.retries(), ASPIRATION_MAX_RETRIES);
        low.widen_low(Score(100));
        assert!(low.is_full());

        let mut high = AspirationWindow::for_depth(Score(100), 4);
        for _ in 0..ASPIRATION_MAX_RETRIES {
            assert!(!high.is_full());
            high.widen_high(Score(100));
        }
        high.widen_high(Score(100));
        assert!(high.is_full());
    }

    #[test]
    fn extreme_bounds_clamp_without_overflow_or_inversion() {
        let mut low = AspirationWindow {
            alpha: Score(-INFINITY.0 + 1),
            beta: Score(100),
            delta: 500,
            retries: 0,
            limited: true,
        };
        low.widen_low(Score(100));
        assert_eq!(low.alpha(), Score(-INFINITY.0));
        assert!(low.beta() > low.alpha());
        low.widen_low(Score(100));
        assert!(low.is_full());

        let mut high = AspirationWindow {
            alpha: Score(-100),
            beta: Score(INFINITY.0 - 1),
            delta: 500,
            retries: 0,
            limited: true,
        };
        high.widen_high(Score(100));
        assert_eq!(high.beta(), INFINITY);
        assert!(high.beta() > high.alpha());
        high.widen_high(Score(100));
        assert!(high.is_full());

        let mut saturated = AspirationWindow {
            alpha: Score(-100),
            beta: Score(100),
            delta: i16::MAX,
            retries: 0,
            limited: true,
        };
        saturated.widen_high(Score(100));
        assert_eq!(saturated.beta(), INFINITY);
        assert_eq!(saturated.delta, i16::MAX);
    }

    #[test]
    fn full_window_never_adopts_limited_state() {
        let mut window = AspirationWindow::full();
        let before = window;
        window.widen_low(Score(100));
        assert_eq!(window, before);
        window.widen_high(Score(100));
        assert_eq!(window, before);
        assert!(window.is_full());
    }
}

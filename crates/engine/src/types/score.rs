use std::ops::Neg;

/// Bounded score; negation cannot overflow because values never approach i16::MIN.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct Score(pub i16);

pub const INFINITY: Score = Score(32_000);
pub const MATE_SCORE: Score = Score(30_000);
// Root AGENTS.md fixes MATE_SCORE at 30,000. The lower bound preserves a
// distinct mate band for TT normalization at every supported ply.
pub const MATE_BOUND: Score = Score(29_000);
pub const DRAW_SCORE: Score = Score(0);

impl Score {
    pub const fn mated_at(ply: usize) -> Self {
        Self(-MATE_SCORE.0 + ply as i16)
    }

    pub const fn is_mate(self) -> bool {
        self.0 >= MATE_BOUND.0 || self.0 <= -MATE_BOUND.0
    }

    pub const fn decrement(self) -> Self {
        Self(self.0 - 1)
    }
}

impl Neg for Score {
    type Output = Self;

    fn neg(self) -> Self {
        Self(-self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mate_scores_are_bounded_and_ordered() {
        assert_eq!(Score::mated_at(0), Score(-30_000));
        assert_eq!(Score::mated_at(7), Score(-29_993));
        assert!((-Score::mated_at(7)).is_mate());
        assert!((-Score::mated_at(7)) < Score::mated_at(3).neg());
        assert_eq!((-INFINITY).0, -32_000);
        assert_eq!(DRAW_SCORE.decrement(), Score(-1));
    }
}

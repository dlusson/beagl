//! Tunable constants for the modern search heuristics.
//!
//! Constants are added here with their corresponding roadmap subsection. The
//! final Step 3 integration audit will centralize the remaining search tuning
//! values after the functional milestones have been validated independently.

/// Number of quiet killer moves retained at each ply (Step 3.1).
pub const KILLER_SLOTS: usize = 2;
/// Maximum quadratic depth bonus for a quiet beta cutoff (Step 3.1).
pub const HISTORY_BONUS_CAP: i32 = 400;
/// First completed iteration depth that uses an aspiration window (Step 3.3).
pub const ASPIRATION_MIN_DEPTH: u32 = 4;
/// Initial aspiration half-width around the previous root score, in cp (Step 3.3).
pub const ASPIRATION_INITIAL_DELTA: i16 = 50;
/// Widening retries before falling back to the full window (Step 3.3).
pub const ASPIRATION_MAX_RETRIES: u8 = 4;

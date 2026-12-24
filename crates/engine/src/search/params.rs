//! Tunable constants for the modern search heuristics.
//!
//! Constants are added here with their corresponding roadmap subsection. The
//! final Step 3 integration audit will centralize the remaining search tuning
//! values after the functional milestones have been validated independently.

/// Number of quiet killer moves retained at each ply (Step 3.1).
pub const KILLER_SLOTS: usize = 2;
/// Maximum quadratic depth bonus for a quiet beta cutoff (Step 3.1).
pub const HISTORY_BONUS_CAP: i32 = 400;

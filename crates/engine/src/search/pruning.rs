use crate::board::Board;
use crate::board::movegen::{GenMode, legal_moves};
use crate::types::Score;

use super::alphabeta::Searcher;
use super::move_picker::{MoveOrigin, PickedMove, TacticalClass};

pub(super) fn main_bad_capture_candidate(
    depth: u32,
    pv_node: bool,
    in_check: bool,
    alpha: Score,
    beta: Score,
    moves_searched: usize,
    picked: &PickedMove,
) -> bool {
    (1..=5).contains(&depth)
        && !pv_node
        && !in_check
        && !alpha.is_mate()
        && !beta.is_mate()
        && moves_searched > 0
        && picked.origin == MoveOrigin::Other
        && picked.tactical_class == Some(TacticalClass::BadCapture)
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct PruneStats {
    pub guard_calls: u64,
    pub main_skipped: u64,
    pub qsearch_skipped: u64,
    pub check_exemptions: u64,
    pub terminal_exemptions: u64,
    pub draw_exemptions: u64,
}

impl<'a> Searcher<'a> {
    /// Return true only for a noncheck, nonterminal, non-draw child. Check is
    /// tested first, terminal status before draw status, and every draw-stack
    /// push has a matching pop before this function returns.
    pub(super) fn child_allows_bad_capture_pruning(
        &mut self,
        child: &Board,
        child_ply: usize,
    ) -> bool {
        #[cfg(test)]
        {
            self.prune_stats.guard_calls += 1;
        }
        if child.in_check(child.side_to_move) {
            #[cfg(test)]
            {
                self.prune_stats.check_exemptions += 1;
            }
            return false;
        }
        if legal_moves(child, GenMode::All).is_empty() {
            #[cfg(test)]
            {
                self.prune_stats.terminal_exemptions += 1;
            }
            return false;
        }

        self.draw.push_child(child.hash, child_ply);
        let immediate_draw = self.draw.is_draw(child, child_ply);
        self.draw.pop_child(child_ply);
        #[cfg(test)]
        if immediate_draw {
            self.prune_stats.draw_exemptions += 1;
        }
        !immediate_draw
    }
}

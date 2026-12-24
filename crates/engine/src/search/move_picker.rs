use crate::board::Board;
use crate::types::{Move, MoveList};

use super::ordering::{is_quiet, tactical_score};
use super::params::{HISTORY_BONUS_CAP, KILLER_SLOTS};

pub(super) type History = [[[i32; 64]; 64]; 2];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Tt,
    Pv,
    Captures,
    Killer1,
    Killer2,
    Quiets,
    Done,
}

/// Allocation-free staged selection over one already validated legal-move
/// universe. Partitioning that list avoids generating and filtering the same
/// moves twice while preserving deterministic movegen order within each stage.
pub(super) struct MovePicker {
    legal: MoveList,
    emitted: MoveList,
    quiet_scores: [i32; 256],
    scores_ready: bool,
    stage: Stage,
    tt_move: Option<Move>,
    pv_move: Option<Move>,
    killers: [Move; KILLER_SLOTS],
}

impl MovePicker {
    pub(super) fn new(
        legal: MoveList,
        tt_move: Option<Move>,
        pv_move: Option<Move>,
        killers: [Move; KILLER_SLOTS],
    ) -> Self {
        Self {
            legal,
            emitted: MoveList::new(),
            quiet_scores: [0; 256],
            scores_ready: false,
            stage: Stage::Tt,
            tt_move,
            pv_move,
            killers,
        }
    }

    fn can_emit(&self, mv: Move) -> bool {
        self.legal.as_slice().contains(&mv) && !self.emitted.as_slice().contains(&mv)
    }

    fn emit(&mut self, mv: Move) -> Move {
        debug_assert!(
            self.can_emit(mv),
            "picker emitted an illegal or duplicate move"
        );
        self.emitted.push(mv);
        mv
    }

    fn select_tactical(&self, board: &Board) -> Option<Move> {
        let mut best: Option<(Move, i32)> = None;
        for mv in self.legal.iter().copied() {
            if !(mv.is_capture() || mv.is_promotion()) || !self.can_emit(mv) {
                continue;
            }
            let score = tactical_score(board, mv);
            if best.is_none_or(|(_, best_score)| score > best_score) {
                best = Some((mv, score));
            }
        }
        best.map(|(mv, _)| mv)
    }

    fn snapshot_quiet_scores(&mut self, board: &Board, history: &History) {
        let color = board.side_to_move.index();
        for (index, mv) in self.legal.iter().copied().enumerate() {
            self.quiet_scores[index] = if is_quiet(mv) {
                history[color][mv.from().index()][mv.to().index()]
            } else {
                0
            };
        }
        self.scores_ready = true;
    }

    fn select_quiet(&self) -> Option<Move> {
        let mut best: Option<(Move, i32)> = None;
        for (index, mv) in self.legal.iter().copied().enumerate() {
            if !is_quiet(mv) || !self.can_emit(mv) {
                continue;
            }
            let score = self.quiet_scores[index];
            if best.is_none_or(|(_, best_score)| score > best_score) {
                best = Some((mv, score));
            }
        }
        best.map(|(mv, _)| mv)
    }

    /// Return the next move, or `None` only after every legal move was emitted
    /// exactly once. History is snapshotted on entry to the quiet stage so
    /// child-node updates cannot reorder this node's remaining candidates.
    pub(super) fn next(&mut self, board: &Board, history: &History) -> Option<Move> {
        loop {
            match self.stage {
                Stage::Tt => {
                    self.stage = Stage::Pv;
                    if let Some(mv) = self.tt_move
                        && self.can_emit(mv)
                    {
                        return Some(self.emit(mv));
                    }
                }
                Stage::Pv => {
                    self.stage = Stage::Captures;
                    if let Some(mv) = self.pv_move
                        && self.can_emit(mv)
                    {
                        return Some(self.emit(mv));
                    }
                }
                Stage::Captures => {
                    if let Some(mv) = self.select_tactical(board) {
                        return Some(self.emit(mv));
                    }
                    self.stage = Stage::Killer1;
                }
                Stage::Killer1 => {
                    self.stage = Stage::Killer2;
                    let mv = self.killers[0];
                    if is_quiet(mv) && self.can_emit(mv) {
                        return Some(self.emit(mv));
                    }
                }
                Stage::Killer2 => {
                    self.stage = Stage::Quiets;
                    let mv = self.killers[1];
                    if is_quiet(mv) && self.can_emit(mv) {
                        return Some(self.emit(mv));
                    }
                }
                Stage::Quiets => {
                    if !self.scores_ready {
                        self.snapshot_quiet_scores(board, history);
                    }
                    if let Some(mv) = self.select_quiet() {
                        return Some(self.emit(mv));
                    }
                    self.stage = Stage::Done;
                }
                Stage::Done => return None,
            }
        }
    }

    /// Natural exhaustion must cover the complete legal-move universe. Beta
    /// cutoffs deliberately do not call this method because partial emission is
    /// expected in that case.
    pub(super) fn assert_complete(&self) {
        assert!(
            self.stage == Stage::Done,
            "picker ended before natural exhaustion"
        );
        assert_eq!(
            self.emitted.len(),
            self.legal.len(),
            "picker did not emit every legal move exactly once"
        );
        debug_assert!(
            self.legal
                .iter()
                .all(|mv| self.emitted.as_slice().contains(mv)),
            "picker omitted a legal move"
        );
    }
}

fn add_history(entry: &mut i32, delta: i32) {
    // Step 3.1 selects the roadmap's linear alternative. Saturation only
    // prevents integer overflow; it is not the Step 3.9 gravity update and does
    // not impose a behavioral +/-MAX_HIST clamp.
    *entry = entry.saturating_add(delta);
}

/// Apply the Step 3.1 quiet-cutoff update. Captures and all promotions are
/// ignored. The current cutoff move is never part of `earlier_quiets`.
pub(super) fn record_cutoff(
    history: &mut History,
    killers: &mut [Move; KILLER_SLOTS],
    color: crate::types::Color,
    depth: u32,
    cutoff: Move,
    earlier_quiets: &MoveList,
) {
    if !is_quiet(cutoff) {
        return;
    }
    debug_assert!(
        !earlier_quiets.as_slice().contains(&cutoff),
        "cutoff move cannot also be an earlier quiet"
    );
    let bonus = depth.saturating_mul(depth).min(HISTORY_BONUS_CAP as u32) as i32;
    let color = color.index();
    add_history(
        &mut history[color][cutoff.from().index()][cutoff.to().index()],
        bonus,
    );
    for mv in earlier_quiets.iter().copied() {
        debug_assert!(is_quiet(mv), "history malus is restricted to quiet moves");
        add_history(
            &mut history[color][mv.from().index()][mv.to().index()],
            -bonus,
        );
    }
    if killers[0] != cutoff {
        killers[1] = killers[0];
        killers[0] = cutoff;
    }
}

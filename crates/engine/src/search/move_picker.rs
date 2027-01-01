use crate::board::Board;
use crate::types::{Move, MoveList};

use super::ordering::{is_quiet, tactical_score};
use super::params::{HISTORY_BONUS_CAP, KILLER_SLOTS};
use super::see::see_ge;

pub(super) type History = [[[i32; 64]; 64]; 2];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MoveOrigin {
    Tt,
    Pv,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TacticalClass {
    GoodCapture,
    BadCapture,
    QuietPromotion,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct PickedMove {
    pub mv: Move,
    pub origin: MoveOrigin,
    pub tactical_class: Option<TacticalClass>,
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct PickerStats {
    pub tactical_total: usize,
    pub dedup_skips: usize,
    pub visited: usize,
    pub captures_classified: usize,
    pub bad_deferred: usize,
    pub quiet_promotions: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Tt,
    Pv,
    Captures,
    Killer1,
    Killer2,
    Quiets,
    BadCaptures,
    Done,
}

/// Allocation-free staged selection over one already validated legal-move
/// universe. Compact legal indices keep the picker below its stack bound.
pub(super) struct MovePicker {
    legal: MoveList,
    emitted: MoveList,
    quiet_scores: [i32; 256],
    tactical_indices: [u8; 256],
    tactical_classes: [Option<TacticalClass>; 256],
    tactical_len: usize,
    tactical_cursor: usize,
    tactical_ready: bool,
    scores_ready: bool,
    stage: Stage,
    tt_move: Option<Move>,
    pv_move: Option<Move>,
    killers: [Move; KILLER_SLOTS],
    #[cfg(test)]
    stats: PickerStats,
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
            tactical_indices: [0; 256],
            tactical_classes: [None; 256],
            tactical_len: 0,
            tactical_cursor: 0,
            tactical_ready: false,
            scores_ready: false,
            stage: Stage::Tt,
            tt_move,
            pv_move,
            killers,
            #[cfg(test)]
            stats: PickerStats::default(),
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

    fn emit_picked(
        &mut self,
        mv: Move,
        origin: MoveOrigin,
        tactical_class: Option<TacticalClass>,
    ) -> PickedMove {
        PickedMove {
            mv: self.emit(mv),
            origin,
            tactical_class,
        }
    }

    fn prepare_tactical(&mut self, board: &Board) {
        debug_assert!(!self.tactical_ready);
        self.tactical_len = 0;
        for (index, mv) in self.legal.iter().copied().enumerate() {
            if !(mv.is_capture() || mv.is_promotion()) {
                continue;
            }
            assert!(
                index <= u8::MAX as usize,
                "legal index exceeds compact storage"
            );
            let score = tactical_score(board, mv);
            let mut insertion = self.tactical_len;
            while insertion > 0 {
                let previous = self.tactical_indices[insertion - 1] as usize;
                if tactical_score(board, self.legal.as_slice()[previous]) >= score {
                    break;
                }
                self.tactical_indices[insertion] = self.tactical_indices[insertion - 1];
                insertion -= 1;
            }
            self.tactical_indices[insertion] = index as u8;
            self.tactical_len += 1;
        }
        self.tactical_cursor = 0;
        self.tactical_ready = true;
        #[cfg(test)]
        {
            self.stats.tactical_total = self.tactical_len;
        }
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

    /// Return the next move and its pruning metadata, or `None` only after
    /// every legal move was emitted exactly once. Bad captures skipped in the
    /// good pass remain unemitted for the second stable tactical pass.
    pub(super) fn next(&mut self, board: &Board, history: &History) -> Option<PickedMove> {
        loop {
            match self.stage {
                Stage::Tt => {
                    self.stage = Stage::Pv;
                    if let Some(mv) = self.tt_move
                        && self.can_emit(mv)
                    {
                        return Some(self.emit_picked(mv, MoveOrigin::Tt, None));
                    }
                }
                Stage::Pv => {
                    self.stage = Stage::Captures;
                    if let Some(mv) = self.pv_move
                        && self.can_emit(mv)
                    {
                        return Some(self.emit_picked(mv, MoveOrigin::Pv, None));
                    }
                }
                Stage::Captures => {
                    if !self.tactical_ready {
                        self.prepare_tactical(board);
                    }
                    while self.tactical_cursor < self.tactical_len {
                        let index = self.tactical_indices[self.tactical_cursor] as usize;
                        self.tactical_cursor += 1;
                        let mv = self.legal.as_slice()[index];
                        // TT/PV dedup deliberately precedes classification.
                        if !self.can_emit(mv) {
                            #[cfg(test)]
                            {
                                self.stats.dedup_skips += 1;
                            }
                            continue;
                        }
                        #[cfg(test)]
                        {
                            self.stats.visited += 1;
                        }
                        if !mv.is_capture() && mv.is_promotion() {
                            self.tactical_classes[index] = Some(TacticalClass::QuietPromotion);
                            #[cfg(test)]
                            {
                                self.stats.quiet_promotions += 1;
                            }
                            return Some(self.emit_picked(
                                mv,
                                MoveOrigin::Other,
                                Some(TacticalClass::QuietPromotion),
                            ));
                        }
                        assert!(mv.is_capture(), "tactical list contained a quiet move");
                        let class = match self.tactical_classes[index] {
                            Some(class) => class,
                            None => {
                                #[cfg(test)]
                                {
                                    self.stats.captures_classified += 1;
                                }
                                let class = if see_ge(board, mv, 0) {
                                    TacticalClass::GoodCapture
                                } else {
                                    TacticalClass::BadCapture
                                };
                                self.tactical_classes[index] = Some(class);
                                class
                            }
                        };
                        if class == TacticalClass::GoodCapture {
                            return Some(self.emit_picked(
                                mv,
                                MoveOrigin::Other,
                                Some(TacticalClass::GoodCapture),
                            ));
                        }
                        #[cfg(test)]
                        {
                            self.stats.bad_deferred += 1;
                        }
                        // A bad capture is classified but not marked emitted.
                    }
                    self.stage = Stage::Killer1;
                }
                Stage::Killer1 => {
                    self.stage = Stage::Killer2;
                    let mv = self.killers[0];
                    if is_quiet(mv) && self.can_emit(mv) {
                        return Some(self.emit_picked(mv, MoveOrigin::Other, None));
                    }
                }
                Stage::Killer2 => {
                    self.stage = Stage::Quiets;
                    let mv = self.killers[1];
                    if is_quiet(mv) && self.can_emit(mv) {
                        return Some(self.emit_picked(mv, MoveOrigin::Other, None));
                    }
                }
                Stage::Quiets => {
                    if !self.scores_ready {
                        self.snapshot_quiet_scores(board, history);
                    }
                    if let Some(mv) = self.select_quiet() {
                        return Some(self.emit_picked(mv, MoveOrigin::Other, None));
                    }
                    self.tactical_cursor = 0;
                    self.stage = Stage::BadCaptures;
                }
                Stage::BadCaptures => {
                    while self.tactical_cursor < self.tactical_len {
                        let index = self.tactical_indices[self.tactical_cursor] as usize;
                        self.tactical_cursor += 1;
                        let mv = self.legal.as_slice()[index];
                        if !self.can_emit(mv) {
                            continue;
                        }
                        let class = self.tactical_classes[index]
                            .expect("unclassified tactical move reached bad pass");
                        assert!(
                            class == TacticalClass::BadCapture,
                            "good tactical move reached bad pass unemitted"
                        );
                        return Some(self.emit_picked(
                            mv,
                            MoveOrigin::Other,
                            Some(TacticalClass::BadCapture),
                        ));
                    }
                    self.stage = Stage::Done;
                }
                Stage::Done => return None,
            }
        }
    }

    #[cfg(test)]
    pub(super) fn next_move(&mut self, board: &Board, history: &History) -> Option<Move> {
        self.next(board, history).map(|picked| picked.mv)
    }

    #[cfg(test)]
    pub(super) fn stats(&self) -> PickerStats {
        self.stats
    }

    #[cfg(test)]
    pub(super) fn tactical_progress(&self) -> (usize, usize) {
        (self.tactical_cursor, self.tactical_len)
    }

    /// Natural exhaustion must cover the complete legal-move universe. Beta
    /// cutoffs deliberately do not call this method because partial emission
    /// and an unclassified suffix are expected in that case.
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
    // prevents integer overflow; this is not the Step 3.9 gravity update.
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

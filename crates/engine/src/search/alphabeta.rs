use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use crate::board::Board;
use crate::board::movegen::{GenMode, legal_moves};
use crate::eval::evaluate;
use crate::types::{DRAW_SCORE, INFINITY, Move, MoveList, Score};

use super::SearchLimit;
use super::draw::DrawTracker;
use super::move_picker::{History, MovePicker, record_cutoff};
use super::ordering::is_quiet;
use super::params::KILLER_SLOTS;
#[cfg(test)]
use super::pruning::PruneStats;
use super::pruning::main_bad_capture_candidate;
use super::time::TimeManager;
use super::tt::{FLAG_EXACT, FLAG_LOWER, FLAG_UPPER, TTEntry, TranspositionTable, score_from_tt};

pub const MAX_PLY: usize = 128;

pub(super) struct PVTable {
    moves: [[Move; MAX_PLY]; MAX_PLY],
    lengths: [usize; MAX_PLY],
}

impl PVTable {
    const fn new() -> Self {
        Self {
            moves: [[Move::NULL; MAX_PLY]; MAX_PLY],
            lengths: [0; MAX_PLY],
        }
    }

    pub(super) fn preferred(&self, ply: usize) -> Option<Move> {
        (self.lengths[ply] != 0).then_some(self.moves[ply][0])
    }

    pub(super) fn clear(&mut self, ply: usize) {
        self.lengths[ply] = 0;
    }

    pub(super) fn record(&mut self, ply: usize, mv: Move) {
        assert!(ply + 1 < MAX_PLY, "PV record exceeds the ply ceiling");
        let child_length = self.lengths[ply + 1];
        assert!(
            child_length < MAX_PLY - ply,
            "PV line exceeds the remaining ply budget"
        );
        self.moves[ply][0] = mv;
        for index in 0..child_length {
            self.moves[ply][index + 1] = self.moves[ply + 1][index];
        }
        self.lengths[ply] = child_length + 1;
    }

    fn line(&self, ply: usize) -> MoveList {
        let mut line = MoveList::new();
        for mv in &self.moves[ply][..self.lengths[ply]] {
            line.push(*mv);
        }
        line
    }
}

pub struct Searcher<'a> {
    stop: &'a AtomicBool,
    pub time: TimeManager,
    node_limit: Option<u64>,
    pub nodes: u64,
    pub seldepth: usize,
    pub aborted: bool,
    pub(super) pv: PVTable,
    pub(super) tt: &'a mut TranspositionTable,
    pub(super) draw: DrawTracker<'a>,
    history: History,
    killers: [[Move; KILLER_SLOTS]; MAX_PLY],
    #[cfg(test)]
    pub(super) prune_stats: PruneStats,
}

impl<'a> Searcher<'a> {
    #[cfg(test)]
    pub fn new(limit: SearchLimit, stop: &'a AtomicBool, tt: &'a mut TranspositionTable) -> Self {
        Self::new_at(limit, stop, tt, Instant::now())
    }

    pub fn new_at(
        limit: SearchLimit,
        stop: &'a AtomicBool,
        tt: &'a mut TranspositionTable,
        started: Instant,
    ) -> Self {
        let node_limit = match limit {
            SearchLimit::Nodes(nodes) => Some(nodes),
            _ => None,
        };
        Self {
            stop,
            time: TimeManager::new_at(limit, started),
            node_limit,
            nodes: 0,
            seldepth: 0,
            aborted: false,
            pv: PVTable::new(),
            tt,
            draw: DrawTracker::new(),
            history: [[[0; 64]; 64]; 2],
            killers: [[Move::NULL; KILLER_SLOTS]; MAX_PLY],
            #[cfg(test)]
            prune_stats: PruneStats::default(),
        }
    }

    pub(super) fn limits_exceeded(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
            || self.time.soft_exceeded()
            || self.time.hard_exceeded()
            || self.node_limit == Some(self.nodes)
    }

    pub(super) fn visit_node(&mut self, ply: usize) -> bool {
        if self.aborted {
            return false;
        }
        if self.node_limit == Some(self.nodes) {
            self.aborted = true;
            return false;
        }
        if self.nodes == 0 && (self.stop.load(Ordering::Relaxed) || self.time.hard_exceeded()) {
            self.aborted = true;
            return false;
        }
        self.nodes += 1;
        self.seldepth = self.seldepth.max(ply);
        if self.nodes.is_multiple_of(2048)
            && (self.stop.load(Ordering::Relaxed) || self.time.hard_exceeded())
        {
            self.aborted = true;
        }
        !self.aborted
    }

    pub fn line(&self, ply: usize) -> MoveList {
        self.pv.line(ply)
    }

    pub(super) fn horizon_score(&self, board: &Board, ply: usize) -> Score {
        if legal_moves(board, GenMode::All).is_empty() {
            return if board.in_check(board.side_to_move) {
                Score::mated_at(ply)
            } else {
                DRAW_SCORE
            };
        }
        if self.draw.is_draw(board, ply) {
            return DRAW_SCORE;
        }
        evaluate(board)
    }

    pub fn negamax(
        &mut self,
        board: &Board,
        depth: u32,
        ply: usize,
        alpha: Score,
        beta: Score,
    ) -> Score {
        self.draw.ensure_root(board, ply);
        self.negamax_inner(board, depth, ply, alpha, beta, true)
    }

    fn negamax_child(
        &mut self,
        child: &Board,
        depth: u32,
        ply: usize,
        alpha: Score,
        beta: Score,
        pv_node: bool,
    ) -> Score {
        self.draw.push_child(child.hash, ply);
        let score = -self.negamax_inner(child, depth, ply, alpha, beta, pv_node);
        self.draw.pop_child(ply);
        score
    }

    fn negamax_inner(
        &mut self,
        board: &Board,
        depth: u32,
        ply: usize,
        mut alpha: Score,
        beta: Score,
        pv_node: bool,
    ) -> Score {
        if depth == 0 {
            return self.qsearch(board, ply, alpha, beta);
        }
        let original_alpha = alpha;
        if !self.visit_node(ply) {
            return DRAW_SCORE;
        }
        if ply + 1 >= MAX_PLY {
            return self.horizon_score(board, ply);
        }
        let preferred = self.pv.preferred(ply);
        self.pv.clear(ply);
        let in_check = board.in_check(board.side_to_move);
        let moves = legal_moves(board, GenMode::All);
        if moves.is_empty() {
            return if in_check {
                Score::mated_at(ply)
            } else {
                DRAW_SCORE
            };
        }
        if self.draw.is_draw(board, ply) {
            return DRAW_SCORE;
        }

        let tt_hash = self.draw.tt_hash(board, ply);
        let entry = self.tt.probe(tt_hash);
        if let Some(entry) = entry
            && let Some(score) = tt_cutoff(&entry, depth, ply, alpha, beta, pv_node)
        {
            return score;
        }
        let tt_move = entry
            .map(|entry| entry.best_move)
            .filter(|mv| !mv.is_null());
        let mut picker = MovePicker::new(moves, tt_move, preferred, self.killers[ply]);
        let mut best_score = -INFINITY;
        let mut best_move = Move::NULL;
        let mut earlier_quiets = MoveList::new();
        let mut moves_searched = 0_usize;
        let mut cutoff = false;

        while let Some(picked) = picker.next(board, &self.history) {
            let mv = picked.mv;
            let child = board.make_move(mv);
            let prune_candidate = main_bad_capture_candidate(
                depth,
                pv_node,
                in_check,
                alpha,
                beta,
                moves_searched,
                &picked,
            );
            if prune_candidate && self.child_allows_bad_capture_pruning(&child, ply + 1) {
                #[cfg(test)]
                {
                    self.prune_stats.main_skipped += 1;
                }
                continue;
            }
            let score = if moves_searched == 0 {
                self.negamax_child(&child, depth - 1, ply + 1, -beta, -alpha, pv_node)
            } else {
                let child_beta = -alpha;
                let child_alpha = child_beta.decrement();
                let mut score =
                    self.negamax_child(&child, depth - 1, ply + 1, child_alpha, child_beta, false);
                if score > alpha && score < beta {
                    score = self.negamax_child(&child, depth - 1, ply + 1, -beta, -alpha, pv_node);
                }
                score
            };
            moves_searched += 1;
            if self.aborted {
                return DRAW_SCORE;
            }
            if score > best_score || best_move.is_null() {
                best_score = score;
                best_move = mv;
                self.pv.record(ply, mv);
            }
            if score > alpha {
                alpha = score;
            }
            if alpha >= beta {
                record_cutoff(
                    &mut self.history,
                    &mut self.killers[ply],
                    board.side_to_move,
                    depth,
                    mv,
                    &earlier_quiets,
                );
                cutoff = true;
                break;
            }
            if is_quiet(mv) {
                // This is deliberately independent of picker stage: quiet moves
                // emitted through TT, PV, killer, and ordinary quiet stages all
                // receive malus when a later quiet cuts off this node.
                earlier_quiets.push(mv);
            }
        }
        if !cutoff {
            picker.assert_complete();
            assert!(
                moves_searched != 0,
                "nonempty legal proof searched no moves"
            );
        }
        assert!(!best_move.is_null(), "completed node has no best move");

        let flag = if best_score <= original_alpha {
            FLAG_UPPER
        } else if best_score >= beta {
            FLAG_LOWER
        } else {
            FLAG_EXACT
        };
        self.tt.store(
            tt_hash,
            best_move,
            best_score,
            depth.min(u32::from(u8::MAX)) as u8,
            ply,
            flag,
        );
        best_score
    }
}

fn tt_cutoff(
    entry: &TTEntry,
    depth: u32,
    ply: usize,
    alpha: Score,
    beta: Score,
    pv_node: bool,
) -> Option<Score> {
    if pv_node || u32::from(entry.depth) < depth {
        return None;
    }
    let score = score_from_tt(entry.score, ply);
    match entry.flag {
        FLAG_EXACT => Some(score),
        FLAG_LOWER if score >= beta => Some(score),
        FLAG_UPPER if score <= alpha => Some(score),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::MATE_SCORE;

    #[test]
    fn finds_mate_in_one_with_correct_score_and_pv() {
        let board = Board::from_fen("7k/8/5KQ1/8/8/8/8/8 w - - 0 1").unwrap();
        let stop = AtomicBool::new(false);
        let mut tt = TranspositionTable::new(1);
        let mut searcher = Searcher::new(SearchLimit::Depth(1), &stop, &mut tt);
        let score = searcher.negamax(&board, 1, 0, -INFINITY, INFINITY);
        assert_eq!(score, Score(MATE_SCORE.0 - 1));
        let pv = searcher.line(0);
        assert_eq!(pv.len(), 1);
        assert_eq!(pv.as_slice()[0].to_string(), "g6g7");
    }

    #[test]
    fn fixed_depth_search_is_deterministic_with_identical_tt_state() {
        let board = Board::startpos();
        let stop = AtomicBool::new(false);
        let mut first_tt = TranspositionTable::new(1);
        let mut second_tt = TranspositionTable::new(1);
        let mut first = Searcher::new(SearchLimit::Depth(2), &stop, &mut first_tt);
        let first_score = first.negamax(&board, 2, 0, -INFINITY, INFINITY);
        let first_pv = first.line(0);
        let first_nodes = first.nodes;
        let mut second = Searcher::new(SearchLimit::Depth(2), &stop, &mut second_tt);
        let second_score = second.negamax(&board, 2, 0, -INFINITY, INFINITY);
        assert_eq!(first_score, second_score);
        assert_eq!(first_pv, second.line(0));
        assert_eq!(first_nodes, second.nodes);
    }

    #[test]
    fn cutoffs_respect_depth_flags_windows_and_pv_nodes() {
        let exact = TTEntry {
            key: 0,
            best_move: Move::NULL,
            score: 100,
            depth: 4,
            flag: FLAG_EXACT,
        };
        assert_eq!(
            tt_cutoff(&exact, 4, 0, Score(-50), Score(50), false),
            Some(Score(100))
        );
        assert_eq!(tt_cutoff(&exact, 5, 0, Score(-50), Score(50), false), None);
        assert_eq!(tt_cutoff(&exact, 4, 0, Score(-50), Score(50), true), None);
        let lower = TTEntry {
            flag: FLAG_LOWER,
            ..exact
        };
        assert_eq!(
            tt_cutoff(&lower, 4, 0, Score(-50), Score(100), false),
            Some(Score(100))
        );
        assert_eq!(tt_cutoff(&lower, 4, 0, Score(-50), Score(101), false), None);
        let upper = TTEntry {
            flag: FLAG_UPPER,
            ..exact
        };
        assert_eq!(
            tt_cutoff(&upper, 4, 0, Score(100), Score(150), false),
            Some(Score(100))
        );
        assert_eq!(tt_cutoff(&upper, 4, 0, Score(99), Score(150), false), None);
    }

    #[test]
    fn completed_root_search_stores_an_exact_entry() {
        let board = Board::startpos();
        let stop = AtomicBool::new(false);
        let mut tt = TranspositionTable::new(1);
        let mut searcher = Searcher::new(SearchLimit::Depth(2), &stop, &mut tt);
        let score = searcher.negamax(&board, 2, 0, -INFINITY, INFINITY);
        let pv = searcher.line(0);
        let tt_hash = searcher.draw.tt_hash(&board, 0);
        let entry = tt.probe(tt_hash).unwrap();
        assert_eq!(entry.depth, 2);
        assert_eq!(entry.flag, FLAG_EXACT);
        assert_eq!(entry.best_move, pv.as_slice()[0]);
        assert_eq!(score_from_tt(entry.score, 0), score);
    }

    #[test]
    fn aborted_search_does_not_store_an_entry() {
        let board = Board::startpos();
        let stop = AtomicBool::new(true);
        let mut tt = TranspositionTable::new(1);
        let mut searcher = Searcher::new(SearchLimit::Depth(2), &stop, &mut tt);
        searcher.negamax(&board, 2, 0, -INFINITY, INFINITY);
        let tt_hash = searcher.draw.tt_hash(&board, 0);
        assert!(tt.probe(tt_hash).is_none());
    }

    #[test]
    fn mid_search_node_abort_does_not_store_a_root_entry() {
        let board = Board::startpos();
        let stop = AtomicBool::new(false);
        let mut tt = TranspositionTable::new(1);
        let mut searcher = Searcher::new(SearchLimit::Nodes(1), &stop, &mut tt);
        let history_before = searcher.history;
        let killers_before = searcher.killers;
        searcher.negamax(&board, 2, 0, -INFINITY, INFINITY);
        assert!(searcher.aborted);
        assert_eq!(searcher.nodes, 1);
        assert_eq!(searcher.history, history_before);
        assert_eq!(searcher.killers, killers_before);
        let tt_hash = searcher.draw.tt_hash(&board, 0);
        assert!(tt.probe(tt_hash).is_none());
    }

    fn depth_one_move_score(board: &Board, mv: Move) -> Score {
        let stop = AtomicBool::new(false);
        let mut tt = TranspositionTable::new(1);
        let mut searcher = Searcher::new(SearchLimit::Depth(1), &stop, &mut tt);
        searcher.draw.ensure_root(board, 0);
        let child = board.make_move(mv);
        // negamax_child already returns the score from the parent's perspective.
        searcher.negamax_child(&child, 0, 1, -INFINITY, INFINITY, true)
    }

    #[test]
    fn real_negamax_cutoff_updates_malus_bonus_killers_and_the_correct_color() {
        for board in [
            Board::startpos(),
            Board::from_fen("rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq e3 0 1").unwrap(),
        ] {
            let legal = legal_moves(&board, GenMode::All);
            assert!(legal.iter().all(|mv| is_quiet(*mv)));
            let scored: Vec<(Move, i16)> = legal
                .iter()
                .copied()
                .map(|mv| (mv, depth_one_move_score(&board, mv).0))
                .collect();
            let low = *scored.iter().min_by_key(|entry| entry.1).unwrap();
            let high = *scored.iter().max_by_key(|entry| entry.1).unwrap();
            assert!(high.1 > low.1, "test position needs distinct move scores");
            let beta = Score(low.1 + 1);

            let stop = AtomicBool::new(false);
            let mut tt = TranspositionTable::new(1);
            let mut searcher = Searcher::new(SearchLimit::Depth(1), &stop, &mut tt);
            // With no tactical moves in these positions, killer1 is searched
            // first and fails low; killer2 is searched second and cuts off.
            searcher.killers[0] = [low.0, high.0];
            let score = searcher.negamax(&board, 1, 0, -INFINITY, beta);
            assert!(!searcher.aborted);
            assert!(score >= beta);
            assert_eq!(searcher.line(0).as_slice()[0], high.0);
            assert_eq!(searcher.killers[0], [high.0, low.0]);

            let color = board.side_to_move.index();
            let other = board.side_to_move.opposite().index();
            for (mv, expected) in [(low.0, -1), (high.0, 1)] {
                let from = mv.from().index();
                let to = mv.to().index();
                assert_eq!(searcher.history[color][from][to], expected);
                assert_eq!(searcher.history[other][from][to], 0);
            }
        }
    }

    #[test]
    fn ordering_tables_are_not_reinitialized_between_iterations_and_reset_for_fresh_search() {
        let board = Board::startpos();
        let legal = legal_moves(&board, GenMode::All);
        let sentinel = legal.as_slice()[0];
        let stop = AtomicBool::new(false);
        {
            let mut tt = TranspositionTable::new(1);
            let mut searcher = Searcher::new(SearchLimit::Depth(1), &stop, &mut tt);
            searcher.history[1][63][63] = 777;
            searcher.killers[MAX_PLY - 1] = [sentinel, sentinel];
            searcher.negamax(&board, 1, 0, -INFINITY, INFINITY);
            searcher.negamax(&board, 2, 0, -INFINITY, INFINITY);
            assert_eq!(searcher.history[1][63][63], 777);
            assert_eq!(searcher.killers[MAX_PLY - 1], [sentinel, sentinel]);
        }
        {
            let mut tt = TranspositionTable::new(1);
            let fresh = Searcher::new(SearchLimit::Depth(1), &stop, &mut tt);
            assert!(
                fresh
                    .history
                    .iter()
                    .all(|plane| plane.iter().all(|row| row.iter().all(|entry| *entry == 0)))
            );
            assert!(
                fresh
                    .killers
                    .iter()
                    .all(|slots| slots.iter().all(|mv| mv.is_null()))
            );
        }
    }

    #[test]
    fn warm_tt_does_not_reuse_draw_scores_across_halfmove_clocks() {
        let early = Board::from_fen("4k3/8/8/8/8/8/8/R3K3 w - - 0 1").unwrap();
        let late = Board::from_fen("4k3/8/8/8/8/8/8/R3K3 w - - 99 80").unwrap();
        assert_eq!(early.hash, late.hash);
        let stop = AtomicBool::new(false);
        let mut tt = TranspositionTable::new(1);

        let late_hash = {
            let mut searcher = Searcher::new(SearchLimit::Depth(1), &stop, &mut tt);
            let history = [late.hash];
            searcher.draw.set_history(&history, late.hash);
            let hash = searcher.draw.tt_hash(&late, 0);
            let score = searcher.negamax_inner(&late, 1, 0, -INFINITY, INFINITY, false);
            assert_eq!(score, DRAW_SCORE, "quiet children reach clock 100");
            hash
        };
        assert!(tt.probe(late_hash).is_some());

        let (early_hash, early_nodes) = {
            let mut searcher = Searcher::new(SearchLimit::Depth(1), &stop, &mut tt);
            let history = [early.hash];
            searcher.draw.set_history(&history, early.hash);
            let hash = searcher.draw.tt_hash(&early, 0);
            let _ = searcher.negamax_inner(&early, 1, 0, Score(-1), Score(1), false);
            (hash, searcher.nodes)
        };
        assert_ne!(early_hash, late_hash);
        assert!(
            early_nodes > 1,
            "the clock-zero root must not cut off to the clock-99 draw entry"
        );
    }

    #[test]
    fn warm_tt_does_not_reuse_entries_across_the_emergency_horizon() {
        let board = Board::from_fen("4k3/8/8/8/8/8/q7/R3K3 w - - 0 1").unwrap();
        let stop = AtomicBool::new(false);
        let mut tt = TranspositionTable::new(1);
        let far_ply = MAX_PLY - 2;
        let far_hash = {
            let history = [board.hash];
            let mut searcher = Searcher::new(SearchLimit::Depth(1), &stop, &mut tt);
            searcher.draw.set_history(&history, board.hash);
            for index in 1..=far_ply {
                let hash = if index == far_ply {
                    board.hash
                } else {
                    0x9e37_79b9_7f4a_7c15 ^ index as u64
                };
                searcher.draw.push_child(hash, index);
            }
            let hash = searcher.draw.tt_hash(&board, far_ply);
            let _ = searcher.negamax_inner(&board, 1, far_ply, -INFINITY, INFINITY, false);
            assert!(searcher.nodes > 1);
            hash
        };
        assert!(tt.probe(far_hash).is_some());

        let (near_hash, near_nodes) = {
            let history = [board.hash];
            let mut searcher = Searcher::new(SearchLimit::Depth(1), &stop, &mut tt);
            searcher.draw.set_history(&history, board.hash);
            for index in 1..=10 {
                let hash = if index == 10 {
                    board.hash
                } else {
                    0x9e37_79b9_7f4a_7c15 ^ index as u64
                };
                searcher.draw.push_child(hash, index);
            }
            let hash = searcher.draw.tt_hash(&board, 10);
            let _ = searcher.negamax_inner(&board, 1, 10, -INFINITY, INFINITY, false);
            (hash, searcher.nodes)
        };
        assert_ne!(far_hash, near_hash);
        assert!(
            near_nodes > 1,
            "a horizon entry must not replace a normal qsearch below MAX_PLY"
        );
    }

    #[test]
    fn warm_tt_does_not_reuse_entries_across_positions_at_clock_zero() {
        let root = Board::startpos();
        let first =
            Board::from_fen("rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq e3 0 1").unwrap();
        let second =
            Board::from_fen("rnbqkbnr/pppppppp/8/8/3P4/8/PPP1PPPP/RNBQKBNR b KQkq d3 0 1").unwrap();
        assert_eq!(first.halfmove_clock, 0);
        assert_eq!(second.halfmove_clock, 0);
        assert_ne!(first.hash, second.hash);
        let stop = AtomicBool::new(false);
        let mut tt = TranspositionTable::new(1);
        let history = [root.hash];

        let first_hash = {
            let mut searcher = Searcher::new(SearchLimit::Depth(1), &stop, &mut tt);
            searcher.draw.set_history(&history, root.hash);
            searcher.draw.push_child(first.hash, 1);
            let hash = searcher.draw.tt_hash(&first, 1);
            let _ = searcher.negamax_inner(&first, 1, 1, -INFINITY, INFINITY, false);
            assert!(searcher.nodes > 1);
            hash
        };
        assert!(tt.probe(first_hash).is_some());

        let (second_hash, second_nodes) = {
            let mut searcher = Searcher::new(SearchLimit::Depth(1), &stop, &mut tt);
            searcher.draw.set_history(&history, root.hash);
            searcher.draw.push_child(second.hash, 1);
            let hash = searcher.draw.tt_hash(&second, 1);
            let _ = searcher.negamax_inner(&second, 1, 1, -INFINITY, INFINITY, false);
            (hash, searcher.nodes)
        };
        assert_ne!(first_hash, second_hash);
        assert!(
            second_nodes > 1,
            "an unrelated clock-zero position must not cut off to the first entry"
        );
    }

    #[test]
    fn history_less_searcher_can_be_reused_at_a_new_direct_root() {
        let first = Board::startpos();
        let second =
            Board::from_fen("rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq e3 0 1").unwrap();
        let stop = AtomicBool::new(false);
        let mut tt = TranspositionTable::new(1);
        let mut searcher = Searcher::new(SearchLimit::Depth(1), &stop, &mut tt);
        let _ = searcher.negamax(&first, 1, 0, -INFINITY, INFINITY);
        let first_nodes = searcher.nodes;
        let _ = searcher.negamax(&second, 1, 0, -INFINITY, INFINITY);
        let second_nodes = searcher.nodes;
        assert!(second_nodes > first_nodes);
        let _ = searcher.negamax(&first, 1, 2, -INFINITY, INFINITY);
        assert!(searcher.nodes > second_nodes);
    }

    #[test]
    fn warm_tt_preserves_the_result_and_reduces_nodes() {
        let board = Board::startpos();
        let stop = AtomicBool::new(false);
        let mut tt = TranspositionTable::new(1);
        let (first_score, first_pv, first_nodes) = {
            let mut searcher = Searcher::new(SearchLimit::Depth(3), &stop, &mut tt);
            let score = searcher.negamax(&board, 3, 0, -INFINITY, INFINITY);
            (score, searcher.line(0), searcher.nodes)
        };
        let (second_score, second_pv, second_nodes) = {
            let mut searcher = Searcher::new(SearchLimit::Depth(3), &stop, &mut tt);
            let score = searcher.negamax(&board, 3, 0, -INFINITY, INFINITY);
            (score, searcher.line(0), searcher.nodes)
        };
        assert_eq!(first_score, second_score);
        assert_eq!(first_pv, second_pv);
        assert!(second_nodes > 1, "the PV root must not take a TT cutoff");
        assert!(second_nodes < first_nodes);
    }
}

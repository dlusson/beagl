use std::sync::atomic::{AtomicBool, Ordering};

use crate::board::Board;
use crate::board::movegen::{GenMode, legal_moves};
use crate::eval::evaluate;
use crate::types::{DRAW_SCORE, INFINITY, Move, MoveList, Score};

use super::SearchLimit;
use super::time::TimeManager;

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
}

impl<'a> Searcher<'a> {
    pub fn new(limit: SearchLimit, stop: &'a AtomicBool) -> Self {
        let node_limit = match limit {
            SearchLimit::Nodes(nodes) => Some(nodes),
            _ => None,
        };
        Self {
            stop,
            time: TimeManager::new(limit),
            node_limit,
            nodes: 0,
            seldepth: 0,
            aborted: false,
            pv: PVTable::new(),
        }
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

    pub fn negamax(
        &mut self,
        board: &Board,
        depth: u32,
        ply: usize,
        mut alpha: Score,
        beta: Score,
    ) -> Score {
        if depth == 0 {
            return self.qsearch(board, ply, alpha, beta);
        }
        if !self.visit_node(ply) {
            return DRAW_SCORE;
        }
        if ply + 1 >= MAX_PLY {
            return terminal_or_evaluate(board, ply);
        }
        let preferred = self.pv.preferred(ply);
        self.pv.clear(ply);
        let mut moves = legal_moves(board, GenMode::All);
        move_to_front(&mut moves, preferred);
        if moves.is_empty() {
            return if board.in_check(board.side_to_move) {
                Score::mated_at(ply)
            } else {
                DRAW_SCORE
            };
        }

        let mut best_score = -INFINITY;
        for (index, mv) in moves.iter().enumerate() {
            let child = board.make_move(*mv);
            let score = if index == 0 {
                -self.negamax(&child, depth - 1, ply + 1, -beta, -alpha)
            } else {
                let child_beta = -alpha;
                let child_alpha = child_beta.decrement();
                let mut score = -self.negamax(&child, depth - 1, ply + 1, child_alpha, child_beta);
                if score > alpha && score < beta {
                    score = -self.negamax(&child, depth - 1, ply + 1, -beta, -alpha);
                }
                score
            };
            if self.aborted {
                return DRAW_SCORE;
            }
            if score > best_score {
                best_score = score;
                self.pv.record(ply, *mv);
            }
            if score > alpha {
                alpha = score;
            }
            if alpha >= beta {
                break;
            }
        }
        best_score
    }
}

pub(super) fn terminal_or_evaluate(board: &Board, ply: usize) -> Score {
    if legal_moves(board, GenMode::All).is_empty() {
        return if board.in_check(board.side_to_move) {
            Score::mated_at(ply)
        } else {
            DRAW_SCORE
        };
    }
    evaluate(board)
}

pub(super) fn move_to_front(moves: &mut MoveList, preferred: Option<Move>) {
    let Some(preferred) = preferred else {
        return;
    };
    if let Some(index) = moves.iter().position(|mv| *mv == preferred) {
        moves.as_mut_slice().swap(0, index);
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
        let mut searcher = Searcher::new(SearchLimit::Depth(1), &stop);
        let score = searcher.negamax(&board, 1, 0, -INFINITY, INFINITY);
        assert_eq!(score, Score(MATE_SCORE.0 - 1));
        let pv = searcher.line(0);
        assert_eq!(pv.len(), 1);
        assert_eq!(pv.as_slice()[0].to_string(), "g6g7");
    }

    #[test]
    fn fixed_depth_search_is_deterministic() {
        let board = Board::startpos();
        let stop = AtomicBool::new(false);
        let mut first = Searcher::new(SearchLimit::Depth(2), &stop);
        let first_score = first.negamax(&board, 2, 0, -INFINITY, INFINITY);
        let first_pv = first.line(0);
        let first_nodes = first.nodes;
        let mut second = Searcher::new(SearchLimit::Depth(2), &stop);
        let second_score = second.negamax(&board, 2, 0, -INFINITY, INFINITY);
        assert_eq!(first_score, second_score);
        assert_eq!(first_pv, second.line(0));
        assert_eq!(first_nodes, second.nodes);
    }
}

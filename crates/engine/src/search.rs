use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use crate::board::movegen::{GenMode, legal_moves};
use crate::position::Position;
use crate::types::{DRAW_SCORE, INFINITY, Move, MoveList, Score};

mod alphabeta;
mod qsearch;
mod time;
mod tt;

use alphabeta::{MAX_PLY, Searcher};
pub use tt::TranspositionTable;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchLimit {
    Depth(u32),
    Nodes(u64),
    MoveTime(Duration),
    Infinite,
}

#[derive(Clone, Copy, Debug)]
pub struct SearchResult {
    pub depth: u32,
    pub seldepth: usize,
    pub score: Score,
    pub nodes: u64,
    pub time_ms: u64,
    pub nps: u64,
    pub best_move: Move,
    pub pv: MoveList,
}

#[derive(Clone, Copy, Debug)]
pub struct SearchInfo<'a> {
    pub depth: u32,
    pub seldepth: usize,
    pub score: Score,
    pub nodes: u64,
    pub time_ms: u64,
    pub nps: u64,
    pub pv: &'a [Move],
}

pub fn search(
    position: &Position,
    limit: SearchLimit,
    stop: &AtomicBool,
    tt: &mut TranspositionTable,
) -> SearchResult {
    search_with_callback(position, limit, stop, tt, |_| {})
}

pub fn search_with_callback<F>(
    position: &Position,
    limit: SearchLimit,
    stop: &AtomicBool,
    tt: &mut TranspositionTable,
    mut callback: F,
) -> SearchResult
where
    F: FnMut(SearchInfo<'_>),
{
    let started = Instant::now();
    let board = position.board();
    let mut searcher = Searcher::new(limit, stop, tt);
    let root_moves = legal_moves(&board, GenMode::All);
    let fallback = root_moves.iter().next().copied().unwrap_or(Move::NULL);
    let mut best_move = fallback;
    let mut best_pv = MoveList::new();
    if !fallback.is_null() {
        best_pv.push(fallback);
    }
    let mut best_score = DRAW_SCORE;
    let mut completed_depth = 0;
    let max_depth = match limit {
        SearchLimit::Depth(depth) => depth.min(MAX_PLY as u32 - 1),
        _ => MAX_PLY as u32 - 1,
    };

    for depth in 1..=max_depth {
        if searcher.aborted || searcher.time.soft_exceeded() {
            break;
        }
        let score = searcher.negamax(&board, depth, 0, -INFINITY, INFINITY);
        if searcher.aborted {
            break;
        }
        completed_depth = depth;
        best_score = score;
        let line = searcher.line(0);
        if !line.is_empty() {
            best_move = line.as_slice()[0];
            best_pv = line;
        }
        let elapsed = started.elapsed();
        let micros = elapsed.as_micros().max(1);
        let nps =
            ((u128::from(searcher.nodes) * 1_000_000) / micros).min(u128::from(u64::MAX)) as u64;
        callback(SearchInfo {
            depth,
            seldepth: searcher.seldepth,
            score,
            nodes: searcher.nodes,
            time_ms: elapsed.as_millis().min(u128::from(u64::MAX)) as u64,
            nps,
            pv: best_pv.as_slice(),
        });
        if best_score.is_mate() || searcher.time.soft_exceeded() {
            break;
        }
    }

    let elapsed = started.elapsed();
    let micros = elapsed.as_micros().max(1);
    let nps = ((u128::from(searcher.nodes) * 1_000_000) / micros).min(u128::from(u64::MAX)) as u64;
    SearchResult {
        depth: completed_depth,
        seldepth: searcher.seldepth,
        score: best_score,
        nodes: searcher.nodes,
        time_ms: elapsed.as_millis().min(u128::from(u64::MAX)) as u64,
        nps,
        best_move,
        pv: best_pv,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_depth_search_is_deterministic() {
        let stop = AtomicBool::new(false);
        let position = Position::startpos();
        let mut first_tt = TranspositionTable::new(1);
        let mut second_tt = TranspositionTable::new(1);
        let first = search(&position, SearchLimit::Depth(3), &stop, &mut first_tt);
        let second = search(&position, SearchLimit::Depth(3), &stop, &mut second_tt);
        assert_eq!(first.nodes, second.nodes);
        assert_eq!(first.best_move, second.best_move);
        assert_eq!(first.score, second.score);
        assert_eq!(first.pv, second.pv);
        assert!(first.nodes > 0);
    }

    #[test]
    fn pre_set_stop_still_returns_a_legal_fallback() {
        let stop = AtomicBool::new(true);
        let mut tt = TranspositionTable::new(1);
        let result = search(&Position::startpos(), SearchLimit::Infinite, &stop, &mut tt);
        assert_eq!(result.nodes, 0);
        assert!(!result.best_move.is_null());
    }

    #[test]
    fn node_limit_is_exact_and_deterministic() {
        let stop = AtomicBool::new(false);
        let position = Position::startpos();
        let mut first_tt = TranspositionTable::new(1);
        let mut second_tt = TranspositionTable::new(1);
        let first = search(&position, SearchLimit::Nodes(32), &stop, &mut first_tt);
        let second = search(&position, SearchLimit::Nodes(32), &stop, &mut second_tt);
        assert_eq!(first.nodes, 32);
        assert_eq!(first.nodes, second.nodes);
        assert_eq!(first.best_move, second.best_move);
        assert!(!first.best_move.is_null());
    }

    #[test]
    fn terminal_position_has_no_best_move() {
        let position = Position::from_uci("position fen 7k/6Q1/6K1/8/8/8/8/8 b - - 0 1").unwrap();
        let stop = AtomicBool::new(false);
        let mut tt = TranspositionTable::new(1);
        let result = search(&position, SearchLimit::Depth(1), &stop, &mut tt);
        assert!(result.best_move.is_null());
        assert!(result.score.is_mate());
    }
}

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::board::movegen::{GenMode, legal_moves};
use crate::position::Position;
use crate::types::{Move, MoveList};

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
    pub score_cp: i32,
    pub nodes: u64,
    pub time_ms: u64,
    pub nps: u64,
    pub best_move: Move,
    pub pv: MoveList,
}

/// Legal first-move baseline used to validate the initial material-search PR.
pub fn search(position: &Position, limit: SearchLimit, stop: &AtomicBool) -> SearchResult {
    let started = Instant::now();
    let board = position.board();
    let moves = legal_moves(&board, GenMode::All);
    let best_move = moves.iter().next().copied().unwrap_or(Move::NULL);
    let mut pv = MoveList::new();
    if !best_move.is_null() {
        pv.push(best_move);
    }
    let nodes = if stop.load(Ordering::Relaxed) || best_move.is_null() {
        0
    } else {
        1
    };
    let elapsed = started.elapsed();
    let micros = elapsed.as_micros().max(1);
    let nps = ((u128::from(nodes) * 1_000_000) / micros).min(u128::from(u64::MAX)) as u64;
    let depth = match limit {
        SearchLimit::Depth(depth) => depth,
        _ => 1,
    };
    SearchResult {
        depth,
        score_cp: 0,
        nodes,
        time_ms: elapsed.as_millis().min(u128::from(u64::MAX)) as u64,
        nps,
        best_move,
        pv,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legal_baseline_is_deterministic() {
        let stop = AtomicBool::new(false);
        let position = Position::startpos();
        let first = search(&position, SearchLimit::Nodes(4096), &stop);
        let second = search(&position, SearchLimit::Nodes(4096), &stop);
        assert_eq!(first.nodes, second.nodes);
        assert_eq!(first.best_move, second.best_move);
        assert_eq!(first.score_cp, second.score_cp);
        assert_eq!(first.pv, second.pv);
        assert!(!first.best_move.is_null());
    }

    #[test]
    fn pre_set_stop_still_returns_a_legal_fallback() {
        let stop = AtomicBool::new(true);
        let result = search(&Position::startpos(), SearchLimit::Infinite, &stop);
        assert_eq!(result.nodes, 0);
        assert!(!result.best_move.is_null());
    }

    #[test]
    fn terminal_position_has_no_best_move() {
        let position = Position::from_uci("position fen 7k/6Q1/6K1/8/8/8/8/8 b - - 0 1").unwrap();
        let stop = AtomicBool::new(false);
        let result = search(&position, SearchLimit::Depth(1), &stop);
        assert!(result.best_move.is_null());
        assert_eq!(result.nodes, 0);
    }
}

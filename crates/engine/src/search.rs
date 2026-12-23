use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub const PLACEHOLDER_BEST_MOVE: &str = "e2e4";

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
    pub best_move: &'static str,
}

/// Deterministic Step-0 placeholder. Real Copy-Make search replaces this in Steps 1–2.
pub fn search_stub(_position: &str, limit: SearchLimit, stop: &AtomicBool) -> SearchResult {
    let started = Instant::now();
    let node_limit = match limit {
        SearchLimit::Depth(depth) => u64::from(depth),
        SearchLimit::Nodes(nodes) => nodes,
        SearchLimit::MoveTime(_) | SearchLimit::Infinite => u64::MAX,
    };
    let move_time = match limit {
        SearchLimit::MoveTime(duration) => Some(duration),
        _ => None,
    };

    let mut nodes = 0_u64;
    while nodes < node_limit {
        if nodes.is_multiple_of(1024) {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            if move_time.is_some_and(|duration| started.elapsed() >= duration) {
                break;
            }
        }
        nodes += 1;
    }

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
        best_move: PLACEHOLDER_BEST_MOVE,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_node_search_is_deterministic() {
        let stop = AtomicBool::new(false);
        let first = search_stub("startpos", SearchLimit::Nodes(4096), &stop);
        let second = search_stub("startpos", SearchLimit::Nodes(4096), &stop);
        assert_eq!(first.nodes, 4096);
        assert_eq!(first.nodes, second.nodes);
        assert_eq!(first.best_move, second.best_move);
        assert_eq!(first.score_cp, second.score_cp);
    }

    #[test]
    fn pre_set_stop_flag_prevents_work() {
        let stop = AtomicBool::new(true);
        let result = search_stub("startpos", SearchLimit::Infinite, &stop);
        assert_eq!(result.nodes, 0);
    }
}

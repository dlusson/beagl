use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use crate::board::movegen::{GenMode, legal_moves};
use crate::position::Position;
use crate::types::{DRAW_SCORE, Move, MoveList, Score};

mod alphabeta;
mod aspiration;
#[cfg(test)]
mod aspiration_tests;
mod draw;
mod move_picker;
#[cfg(test)]
mod move_picker_tests;
mod ordering;
mod params;
mod qsearch;
mod time;
mod tt;
#[cfg(test)]
mod zero_depth_tests;

use alphabeta::{MAX_PLY, Searcher};
use aspiration::{AspirationResult, AspirationWindow};
pub use tt::TranspositionTable;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchLimit {
    Depth(u32),
    Nodes(u64),
    MoveTime(Duration),
    Clock {
        remaining: Duration,
        increment: Duration,
    },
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
    #[cfg(test)]
    pub(crate) aspiration_fail_lows: u32,
    #[cfg(test)]
    pub(crate) aspiration_fail_highs: u32,
    #[cfg(test)]
    pub(crate) aspiration_fallbacks: u32,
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
    callback: F,
) -> SearchResult
where
    F: FnMut(SearchInfo<'_>),
{
    search_with_callback_at(position, limit, stop, tt, Instant::now(), callback)
}

/// Run a search whose clock started when the UCI `go` command was received.
/// Setup work before the worker starts therefore consumes the same budget.
pub fn search_with_callback_at<F>(
    position: &Position,
    limit: SearchLimit,
    stop: &AtomicBool,
    tt: &mut TranspositionTable,
    started: Instant,
    mut callback: F,
) -> SearchResult
where
    F: FnMut(SearchInfo<'_>),
{
    let board = position.board();
    let mut searcher = Searcher::new_at(limit, stop, tt, started);
    searcher.draw.set_history(position.history(), board.hash);
    let root_moves = legal_moves(&board, GenMode::All);
    let fallback = root_moves.iter().next().copied().unwrap_or(Move::NULL);
    let mut best_move = fallback;
    let mut best_pv = MoveList::new();
    if !fallback.is_null() {
        best_pv.push(fallback);
    }
    let root_terminal = root_moves.is_empty().then(|| {
        if board.in_check(board.side_to_move) {
            Score::mated_at(0)
        } else {
            DRAW_SCORE
        }
    });
    let root_draw = root_terminal.is_none() && searcher.draw.is_draw(&board, 0);
    let mut best_score = root_terminal.unwrap_or(DRAW_SCORE);
    let mut completed_depth = 0;
    let max_depth = if root_terminal.is_some() || root_draw {
        0
    } else {
        match limit {
            SearchLimit::Depth(depth) => depth.min(MAX_PLY as u32 - 1),
            _ => MAX_PLY as u32 - 1,
        }
    };

    #[cfg(test)]
    let mut aspiration_fail_lows = 0_u32;
    #[cfg(test)]
    let mut aspiration_fail_highs = 0_u32;
    #[cfg(test)]
    let mut aspiration_fallbacks = 0_u32;
    'iterations: for depth in 1..=max_depth {
        if searcher.aborted || searcher.limits_exceeded() {
            break;
        }
        let mut window = AspirationWindow::for_depth(best_score, depth);
        let score = loop {
            let attempt = searcher.negamax(&board, depth, 0, window.alpha(), window.beta());
            if searcher.aborted {
                break 'iterations;
            }
            match window.classify(attempt) {
                AspirationResult::InWindow => break attempt,
                AspirationResult::FailLow => {
                    #[cfg(test)]
                    {
                        aspiration_fail_lows += 1;
                    }
                    window.widen_low(attempt);
                    #[cfg(test)]
                    if window.is_full() {
                        aspiration_fallbacks += 1;
                    }
                }
                AspirationResult::FailHigh => {
                    #[cfg(test)]
                    {
                        aspiration_fail_highs += 1;
                    }
                    window.widen_high(attempt);
                    #[cfg(test)]
                    if window.is_full() {
                        aspiration_fallbacks += 1;
                    }
                }
            }
        };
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
        if best_score.is_mate() || searcher.limits_exceeded() {
            break;
        }
    }

    // No iteration completed: report a truthful depth-zero static root score,
    // preserving terminal and root-draw scores. This work is excluded from all
    // completed-search paths and is included in the reported elapsed time.
    if completed_depth == 0 && root_terminal.is_none() && !root_draw {
        best_score = crate::eval::evaluate(&board);
    }

    let elapsed = started.elapsed();
    let micros = elapsed.as_micros().max(1);
    let nps = ((u128::from(searcher.nodes) * 1_000_000) / micros).min(u128::from(u64::MAX)) as u64;
    if completed_depth == 0 {
        callback(SearchInfo {
            depth: 0,
            seldepth: searcher.seldepth,
            score: best_score,
            nodes: searcher.nodes,
            time_ms: elapsed.as_millis().min(u128::from(u64::MAX)) as u64,
            nps,
            pv: best_pv.as_slice(),
        });
    }
    SearchResult {
        depth: completed_depth,
        seldepth: searcher.seldepth,
        score: best_score,
        nodes: searcher.nodes,
        time_ms: elapsed.as_millis().min(u128::from(u64::MAX)) as u64,
        nps,
        best_move,
        pv: best_pv,
        #[cfg(test)]
        aspiration_fail_lows,
        #[cfg(test)]
        aspiration_fail_highs,
        #[cfg(test)]
        aspiration_fallbacks,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eval::evaluate;
    use crate::types::MATE_SCORE;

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
    fn callback_stop_between_iterations_preserves_the_completed_result() {
        let position = Position::startpos();
        let baseline_stop = AtomicBool::new(false);
        let mut baseline_tt = TranspositionTable::new(1);
        let baseline = search(
            &position,
            SearchLimit::Depth(1),
            &baseline_stop,
            &mut baseline_tt,
        );

        let stop = AtomicBool::new(false);
        let mut tt = TranspositionTable::new(1);
        let mut callbacks = 0;
        let result =
            search_with_callback(&position, SearchLimit::Depth(4), &stop, &mut tt, |info| {
                callbacks += 1;
                assert_eq!(info.depth, 1);
                stop.store(true, std::sync::atomic::Ordering::Relaxed);
            });
        assert_eq!(callbacks, 1);
        assert_eq!(result.depth, 1);
        assert_eq!(result.nodes, baseline.nodes);
        assert_eq!(result.best_move, baseline.best_move);
        assert_eq!(result.pv, baseline.pv);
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
    fn terminal_position_has_no_best_move_even_at_fifty_moves() {
        let stop = AtomicBool::new(false);
        for fen in [
            "7k/6Q1/6K1/8/8/8/8/8 b - - 0 1",
            "7k/6Q1/6K1/8/8/8/8/8 b - - 100 80",
        ] {
            let position = Position::from_uci(&format!("position fen {fen}")).unwrap();
            let mut tt = TranspositionTable::new(1);
            let result = search(&position, SearchLimit::Depth(1), &stop, &mut tt);
            assert!(result.best_move.is_null());
            assert_eq!(result.score, Score::mated_at(0));
            assert_eq!(result.depth, 0);
            assert_eq!(result.nodes, 0);
        }
    }

    #[test]
    fn mate_delivered_on_the_fifty_move_clock_beats_a_draw() {
        let position = Position::from_uci("position fen 7k/8/5KQ1/8/8/8/8/8 w - - 99 80").unwrap();
        let stop = AtomicBool::new(false);
        let mut tt = TranspositionTable::new(1);
        let result = search(&position, SearchLimit::Depth(1), &stop, &mut tt);
        assert_eq!(result.score, Score(MATE_SCORE.0 - 1));
        assert_eq!(result.best_move.to_string(), "g6g7");
    }

    #[test]
    fn root_stalemate_returns_immediately() {
        let position = Position::from_uci("position fen 7k/5Q2/6K1/8/8/8/8/8 b - - 0 1").unwrap();
        let stop = AtomicBool::new(false);
        let mut tt = TranspositionTable::new(1);
        let result = search(&position, SearchLimit::Infinite, &stop, &mut tt);
        assert_eq!(result.score, DRAW_SCORE);
        assert_eq!(result.depth, 0);
        assert_eq!(result.nodes, 0);
        assert!(result.best_move.is_null());
    }

    #[test]
    fn root_insufficient_material_keeps_a_legal_fallback() {
        let position = Position::from_uci("position fen 4k3/8/8/8/8/8/8/4K3 w - - 0 1").unwrap();
        let stop = AtomicBool::new(false);
        let mut tt = TranspositionTable::new(1);
        let result = search(&position, SearchLimit::Infinite, &stop, &mut tt);
        assert_eq!(result.score, DRAW_SCORE);
        assert_eq!(result.depth, 0);
        assert_eq!(result.nodes, 0);
        assert!(!result.best_move.is_null());
    }

    #[test]
    fn only_game_threefold_short_circuits_the_root() {
        let stop = AtomicBool::new(false);
        let one_cycle = Position::from_uci("position startpos moves g1f3 g8f6 f3g1 f6g8").unwrap();
        let mut first_tt = TranspositionTable::new(1);
        let result = search(&one_cycle, SearchLimit::Depth(2), &stop, &mut first_tt);
        assert!(result.depth > 0);
        assert!(result.nodes > 0);

        let two_cycles =
            Position::from_uci("position startpos moves g1f3 g8f6 f3g1 f6g8 g1f3 g8f6 f3g1 f6g8")
                .unwrap();
        let mut second_tt = TranspositionTable::new(1);
        let result = search(&two_cycles, SearchLimit::Depth(2), &stop, &mut second_tt);
        assert_eq!(result.score, DRAW_SCORE);
        assert_eq!(result.depth, 0);
        assert_eq!(result.nodes, 0);
        assert!(!result.best_move.is_null());
    }

    #[test]
    fn lichess_mate_in_two_has_the_exact_score_and_move() {
        // Puzzle 01MOR; Stockfish 19 independently returns the same mate/PV.
        let position = Position::from_uci(
            "position fen 1k6/1p2R3/2p1B1r1/p6p/N4r2/8/PPP5/3R3K w - - 2 32 moves a4c5",
        )
        .unwrap();
        let stop = AtomicBool::new(false);
        let mut tt = TranspositionTable::new(1);
        let result = search(&position, SearchLimit::Depth(3), &stop, &mut tt);
        assert_eq!(result.score, Score(MATE_SCORE.0 - 3));
        assert_eq!(result.best_move.to_string(), "f4h4");
        assert_eq!(result.pv.len(), 3);
        assert_eq!(result.pv.as_slice()[2].to_string(), "h4h3");
    }

    #[test]
    fn lichess_mate_in_three_has_the_exact_score_and_move() {
        // Puzzle 0MAoG; Stockfish 19 independently returns the same mate/PV.
        let position = Position::from_uci(
            "position fen 8/pp1r2bk/2p3pp/2P2p2/1PQ3nq/2N1P3/PB3PPP/3R2K1 w - - 0 26 moves d1d7",
        )
        .unwrap();
        let stop = AtomicBool::new(false);
        let mut tt = TranspositionTable::new(1);
        let result = search(&position, SearchLimit::Depth(5), &stop, &mut tt);
        assert_eq!(result.score, Score(MATE_SCORE.0 - 5));
        assert_eq!(result.best_move.to_string(), "h4f2");
        assert_eq!(result.pv.len(), 5);
        assert_eq!(result.pv.as_slice()[4].to_string(), "e1f1");
    }

    #[test]
    fn down_a_queen_the_engine_finds_an_exact_bare_kings_drawing_line() {
        // Stockfish 19 also selects e1a1 and finds the same rook-for-queen
        // drawing motif. Step 3.1 capture ordering changes the exact line from
        // the old perpetual check to this bare-kings draw. The test proves the
        // exact legal line and its final draw, not every possible defense.
        let fen = "8/8/1Q6/K7/7k/8/8/4r3 b - - 0 1";
        let position = Position::from_uci(&format!("position fen {fen}")).unwrap();
        assert!(evaluate(&position.board()) < DRAW_SCORE);
        let stop = AtomicBool::new(false);
        let mut tt = TranspositionTable::new(1);
        let result = search(&position, SearchLimit::Depth(5), &stop, &mut tt);
        assert_eq!(result.score, DRAW_SCORE);
        assert_eq!(result.best_move.to_string(), "e1a1");
        let expected = ["e1a1", "a5b4", "a1b1", "b4a5", "b1b6", "a5b6"];
        assert_eq!(result.pv.len(), expected.len());
        for (mv, expected) in result.pv.iter().zip(expected) {
            assert_eq!(mv.to_string(), expected);
        }

        // Independently replay every exact PV move with shakmaty and require
        // the claimed draw, rather than weakening the old line-specific test.
        use shakmaty::uci::UciMove;
        use shakmaty::{CastlingMode, EnPassantMode, Position as _, fen::Fen};
        let mut oracle: shakmaty::Chess = fen
            .parse::<Fen>()
            .unwrap()
            .into_position(CastlingMode::Standard)
            .unwrap();
        let mut replay = position.board();
        for mv in result.pv.iter() {
            let uci = mv.to_string();
            let oracle_moves = oracle.legal_moves();
            let oracle_move = oracle_moves
                .iter()
                .copied()
                .find(|candidate| UciMove::from_standard(*candidate).to_string() == uci)
                .unwrap_or_else(|| panic!("oracle rejected PV move {uci}"));
            replay = replay.make_move(*mv);
            oracle.play_unchecked(oracle_move);
            assert_eq!(
                replay.to_fen(),
                Fen::from_position(&oracle, EnPassantMode::Always).to_string()
            );
        }
        assert!(oracle.is_insufficient_material());
    }

    #[test]
    fn winning_side_avoids_threefold_and_takes_mate() {
        let position = Position::from_uci(
            "position fen 1n6/8/8/8/8/5KQ1/N7/7k b - - 0 1 moves b8c6 a2b4 c6b8 b4a2 b8c6 a2b4 c6b8",
        )
        .unwrap();
        assert!(
            legal_moves(&position.board(), GenMode::All)
                .iter()
                .any(|mv| mv.to_string() == "b4a2")
        );
        let stop = AtomicBool::new(false);
        let mut tt = TranspositionTable::new(1);
        let result = search(&position, SearchLimit::Depth(1), &stop, &mut tt);
        assert_eq!(result.score, Score(MATE_SCORE.0 - 1));
        assert_eq!(result.best_move.to_string(), "g3g2");

        let repetition = Position::from_uci(
            "position fen 1n6/8/8/8/8/5KQ1/N7/7k b - - 0 1 moves b8c6 a2b4 c6b8 b4a2 b8c6 a2b4 c6b8 b4a2",
        )
        .unwrap();
        let mut draw_tt = TranspositionTable::new(1);
        let draw = search(&repetition, SearchLimit::Depth(1), &stop, &mut draw_tt);
        assert_eq!(draw.score, DRAW_SCORE);
        assert_eq!(draw.depth, 0);
        assert_eq!(draw.nodes, 0);
        assert!(!draw.best_move.is_null());
    }
}

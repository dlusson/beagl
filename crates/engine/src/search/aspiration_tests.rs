use std::sync::atomic::AtomicBool;

use super::*;
use crate::board::movegen::{GenMode, legal_moves};
use crate::types::INFINITY;

fn reference_full_window_score(position: &Position, depth: u32) -> Score {
    let stop = AtomicBool::new(false);
    let mut tt = TranspositionTable::new(16);
    let board = position.board();
    let mut searcher = Searcher::new(SearchLimit::Depth(depth), &stop, &mut tt);
    searcher.draw.set_history(position.history(), board.hash);
    searcher.negamax(&board, depth, 0, -INFINITY, INFINITY)
}

fn search_window_loop(
    position: &Position,
    depth: u32,
    window: &mut AspirationWindow,
) -> (Score, u32, u32, u32) {
    let stop = AtomicBool::new(false);
    let mut tt = TranspositionTable::new(16);
    let board = position.board();
    let mut searcher = Searcher::new(SearchLimit::Depth(depth), &stop, &mut tt);
    searcher.draw.set_history(position.history(), board.hash);
    let mut attempts = 0_u32;
    let mut fail_lows = 0_u32;
    let mut fail_highs = 0_u32;
    loop {
        attempts += 1;
        let score = searcher.negamax(&board, depth, 0, window.alpha(), window.beta());
        assert!(!searcher.aborted);
        match window.classify(score) {
            AspirationResult::InWindow => return (score, attempts, fail_lows, fail_highs),
            AspirationResult::FailLow => {
                fail_lows += 1;
                window.widen_low(score);
            }
            AspirationResult::FailHigh => {
                fail_highs += 1;
                window.widen_high(score);
            }
        }
    }
}

fn assert_legal_pv_and_move(position: &Position, result: &SearchResult) {
    assert_eq!(result.pv.as_slice().first(), Some(&result.best_move));
    let mut board = position.board();
    for mv in result.pv.iter() {
        assert!(
            legal_moves(&board, GenMode::All).as_slice().contains(mv),
            "illegal PV move {mv}"
        );
        board = board.make_move(*mv);
    }
}

#[test]
fn fixed_depth_aspiration_scores_match_full_window_reference() {
    let stop = AtomicBool::new(false);
    let positions = [
        "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1",
        "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1",
        "rnbq1k1r/pp1Pbppp/2p5/8/2B5/8/PPP1NnPP/RNBQK2R w KQ - 1 8",
        "7k/8/8/8/8/8/R7/K7 w - - 0 1",
        "8/2p5/3p4/KP5r/1R3p1k/8/4P1P1/8 w - - 99 80",
    ];
    for fen in positions {
        let position = Position::from_uci(&format!("position fen {fen}")).unwrap();
        for depth in [4, 5] {
            let reference = reference_full_window_score(&position, depth);
            let mut tt = TranspositionTable::new(16);
            let result = search(&position, SearchLimit::Depth(depth), &stop, &mut tt);
            assert_eq!(result.depth, depth, "{fen} depth {depth}");
            assert_eq!(result.score, reference, "{fen} depth {depth}");
            assert_legal_pv_and_move(&position, &result);
            assert!(!result.best_move.is_null(), "{fen} depth {depth}");
        }
    }
}

#[test]
fn aspiration_fail_low_retries_then_matches_full_window() {
    let position = Position::startpos();
    let depth = 4;
    let reference = reference_full_window_score(&position, depth);
    let mut window = AspirationWindow::for_depth(Score(reference.0 + 60), depth);
    let (score, attempts, fail_lows, fail_highs) =
        search_window_loop(&position, depth, &mut window);
    assert_eq!(score, reference);
    assert_eq!(fail_lows, 1);
    assert_eq!(fail_highs, 0);
    assert_eq!(attempts, 2);
    assert_eq!(window.retries(), 1);
    assert!(!window.is_full());
}

#[test]
fn aspiration_fail_high_retries_then_matches_full_window() {
    let position = Position::startpos();
    let depth = 4;
    let reference = reference_full_window_score(&position, depth);
    let mut window = AspirationWindow::for_depth(Score(reference.0 - 60), depth);
    let (score, attempts, fail_lows, fail_highs) =
        search_window_loop(&position, depth, &mut window);
    assert_eq!(score, reference);
    assert_eq!(fail_lows, 0);
    assert_eq!(fail_highs, 1);
    assert_eq!(attempts, 2);
    assert_eq!(window.retries(), 1);
    assert!(!window.is_full());
}

#[test]
fn aspiration_caps_retries_and_falls_back_to_full_window() {
    let position = Position::startpos();
    let depth = 4;
    let reference = reference_full_window_score(&position, depth);
    let mut window = AspirationWindow::for_depth(Score(reference.0 + 10_000), depth);
    let (score, attempts, fail_lows, fail_highs) =
        search_window_loop(&position, depth, &mut window);
    assert_eq!(score, reference);
    assert_eq!(attempts, 6);
    assert_eq!(fail_lows, 5);
    assert_eq!(fail_highs, 0);
    assert!(window.is_full());
}

#[test]
fn deep_mate_through_aspiration_keeps_exact_score_and_legal_pv() {
    let position = Position::from_uci(
        "position fen 8/pp1r2bk/2p3pp/2P2p2/1PQ3nq/2N1P3/PB3PPP/3R2K1 w - - 0 26 moves d1d7",
    )
    .unwrap();
    let stop = AtomicBool::new(false);
    let reference = reference_full_window_score(&position, 5);
    let mut tt = TranspositionTable::new(16);
    let result = search(&position, SearchLimit::Depth(5), &stop, &mut tt);
    assert!(reference.is_mate());
    assert_eq!(result.score, reference);
    assert!((3..=5).contains(&result.depth));
    assert_legal_pv_and_move(&position, &result);
    assert_eq!(result.best_move.to_string(), "h4f2");
}

#[test]
fn natural_aspiration_failure_directions_match_full_window_reference() {
    let stop = AtomicBool::new(false);
    for (fen, expect_low, expect_high) in [
        (
            "2r3k1/3q1p1r/5Qp1/8/4P3/5RP1/5P1p/4R2K w - - 2 47",
            true,
            false,
        ),
        ("7k/8/8/P7/8/8/8/K7 w - - 0 1", false, true),
    ] {
        let position = Position::from_uci(&format!("position fen {fen}")).unwrap();
        let reference = reference_full_window_score(&position, 4);
        let mut first_tt = TranspositionTable::new(16);
        let first = search(&position, SearchLimit::Depth(4), &stop, &mut first_tt);
        let mut second_tt = TranspositionTable::new(16);
        let second = search(&position, SearchLimit::Depth(4), &stop, &mut second_tt);

        assert_eq!(first.depth, 4, "{fen}");
        assert_eq!(first.score, reference, "{fen}");
        assert!(first.best_move == second.best_move, "{fen}");
        assert!(first.pv == second.pv, "{fen}");
        assert_eq!(first.nodes, second.nodes, "{fen}");
        assert_eq!(first.score, second.score, "{fen}");
        assert_eq!(
            first.aspiration_fail_lows, second.aspiration_fail_lows,
            "{fen}"
        );
        assert_eq!(
            first.aspiration_fail_highs, second.aspiration_fail_highs,
            "{fen}"
        );
        assert_eq!(
            first.aspiration_fallbacks, second.aspiration_fallbacks,
            "{fen}"
        );
        assert_eq!(first.aspiration_fail_lows > 0, expect_low, "{fen}");
        assert_eq!(first.aspiration_fail_highs > 0, expect_high, "{fen}");
        assert_legal_pv_and_move(&position, &first);
    }
}

#[test]
fn interrupted_aspiration_retry_preserves_previous_completed_result() {
    let position =
        Position::from_uci("position fen 2r3k1/3q1p1r/5Qp1/8/4P3/5RP1/5P1p/4R2K w - - 2 47")
            .unwrap();
    let stop = AtomicBool::new(false);
    let mut full4_tt = TranspositionTable::new(16);
    let full4 = search(&position, SearchLimit::Depth(4), &stop, &mut full4_tt);
    assert_eq!(full4.depth, 4);
    assert!(
        full4.aspiration_fail_lows > 0,
        "position must retry at depth four to exercise mid-retry abort"
    );

    let mut base3_tt = TranspositionTable::new(16);
    let base3 = search(&position, SearchLimit::Depth(3), &stop, &mut base3_tt);
    assert_eq!(base3.depth, 3);
    let abort_nodes = full4.nodes - 1;
    assert!(abort_nodes > base3.nodes);

    let mut tt = TranspositionTable::new(16);
    let mut reports = Vec::new();
    let mut report_scores = Vec::new();
    let mut report_pvs = Vec::new();
    let result = search_with_callback(
        &position,
        SearchLimit::Nodes(abort_nodes),
        &stop,
        &mut tt,
        |info| {
            reports.push((info.depth, info.nodes));
            report_scores.push(info.score);
            report_pvs.push(info.pv.to_vec());
        },
    );
    assert_eq!(reports.len(), 3);
    assert_eq!(result.depth, 3);
    assert_eq!(result.nodes, abort_nodes);
    assert_eq!(result.score, base3.score);
    assert_eq!(result.best_move, base3.best_move);
    assert_eq!(result.pv, base3.pv);
    assert!(result.aspiration_fail_lows > 0);
    assert_eq!(reports.last().copied(), Some((3, base3.nodes)));
    assert_eq!(report_scores.last().copied(), Some(base3.score));
    assert_eq!(
        report_pvs.last().map(Vec::as_slice),
        Some(base3.pv.as_slice())
    );
    assert_legal_pv_and_move(&position, &result);
}

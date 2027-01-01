use std::sync::atomic::AtomicBool;

use super::alphabeta::Searcher;
use super::move_picker::{MoveOrigin, PickedMove, TacticalClass};
use super::pruning::main_bad_capture_candidate;
use super::see::see_ge;
use super::tt::{FLAG_EXACT, FLAG_LOWER, FLAG_UPPER, score_from_tt};
use super::{SearchLimit, TranspositionTable};
use crate::board::Board;
use crate::board::movegen::{GenMode, legal_moves};
use crate::eval::evaluate;
use crate::types::{INFINITY, MATE_BOUND, Move, Score, Square, flag};

fn new_searcher<'a>(stop: &'a AtomicBool, tt: &'a mut TranspositionTable) -> Searcher<'a> {
    Searcher::new(SearchLimit::Depth(1), stop, tt)
}

fn play(board: &Board, uci: &str) -> (Move, Board) {
    let mv = legal_moves(board, GenMode::All)
        .iter()
        .copied()
        .find(|mv| mv.to_string() == uci)
        .unwrap();
    (mv, board.make_move(mv))
}

fn picked(origin: MoveOrigin, class: Option<TacticalClass>) -> PickedMove {
    PickedMove {
        mv: Move::new(Square::A1, Square::A2, flag::CAPTURE),
        origin,
        tactical_class: class,
    }
}

#[test]
fn main_predicate_enforces_every_exemption() {
    let bad = picked(MoveOrigin::Other, Some(TacticalClass::BadCapture));
    assert!(main_bad_capture_candidate(
        3,
        false,
        false,
        Score(-100),
        Score(100),
        1,
        &bad
    ));
    for depth in [1, 5] {
        assert!(main_bad_capture_candidate(
            depth,
            false,
            false,
            Score(-100),
            Score(100),
            1,
            &bad
        ));
    }
    for depth in [0, 6] {
        assert!(!main_bad_capture_candidate(
            depth,
            false,
            false,
            Score(-100),
            Score(100),
            1,
            &bad
        ));
    }
    assert!(!main_bad_capture_candidate(
        3,
        true,
        false,
        Score(-100),
        Score(100),
        1,
        &bad
    ));
    assert!(!main_bad_capture_candidate(
        3,
        false,
        true,
        Score(-100),
        Score(100),
        1,
        &bad
    ));
    assert!(!main_bad_capture_candidate(
        3,
        false,
        false,
        Score(-100),
        Score(100),
        0,
        &bad
    ));
    for (alpha, beta) in [
        (-INFINITY, INFINITY),
        (MATE_BOUND, Score(100)),
        (Score(-100), MATE_BOUND),
        (-MATE_BOUND, Score(100)),
        (Score(-100), -MATE_BOUND),
    ] {
        assert!(!main_bad_capture_candidate(
            3, false, false, alpha, beta, 1, &bad
        ));
    }
    for origin in [MoveOrigin::Tt, MoveOrigin::Pv] {
        let exempt = picked(origin, Some(TacticalClass::BadCapture));
        assert!(!main_bad_capture_candidate(
            3,
            false,
            false,
            Score(-100),
            Score(100),
            1,
            &exempt
        ));
    }
    for class in [
        None,
        Some(TacticalClass::GoodCapture),
        Some(TacticalClass::QuietPromotion),
    ] {
        let exempt = picked(MoveOrigin::Other, class);
        assert!(!main_bad_capture_candidate(
            3,
            false,
            false,
            Score(-100),
            Score(100),
            1,
            &exempt
        ));
    }
}

#[test]
fn checking_bad_capture_child_is_exempt_and_stack_is_balanced() {
    let board = Board::from_fen("rr5k/8/8/8/8/8/8/1Q5K w - - 0 1").unwrap();
    let (mv, child) = play(&board, "b1b8");
    assert!(!see_ge(&board, mv, 0));
    assert!(child.in_check(child.side_to_move));
    let stop = AtomicBool::new(false);
    let mut tt = TranspositionTable::new(1);
    let mut searcher = new_searcher(&stop, &mut tt);
    searcher.draw.ensure_root(&board, 0);
    assert!(!searcher.child_allows_bad_capture_pruning(&child, 1));
    assert_eq!(searcher.prune_stats.check_exemptions, 1);
    assert_eq!(searcher.prune_stats.terminal_exemptions, 0);
    assert_eq!(searcher.prune_stats.draw_exemptions, 0);
    assert_eq!(searcher.draw.debug_len(), 1);
}

#[test]
fn noncheck_terminal_child_is_exempt() {
    let board = Board::from_fen("7k/5Q2/6p1/6K1/8/8/8/8 w - - 0 1").unwrap();
    let (_, child) = play(&board, "g5g6");
    assert!(!child.in_check(child.side_to_move));
    assert!(legal_moves(&child, GenMode::All).is_empty());
    let stop = AtomicBool::new(false);
    let mut tt = TranspositionTable::new(1);
    let mut searcher = new_searcher(&stop, &mut tt);
    searcher.draw.ensure_root(&board, 0);
    assert!(!searcher.child_allows_bad_capture_pruning(&child, 1));
    assert_eq!(searcher.prune_stats.check_exemptions, 0);
    assert_eq!(searcher.prune_stats.terminal_exemptions, 1);
    assert_eq!(searcher.prune_stats.draw_exemptions, 0);
    assert_eq!(searcher.draw.debug_len(), 1);
}

#[test]
fn immediate_material_draw_child_is_exempt() {
    let board = Board::from_fen("8/8/4k3/3p4/1N6/8/8/4K3 w - - 0 1").unwrap();
    let (mv, child) = play(&board, "b4d5");
    assert!(!see_ge(&board, mv, 0));
    assert!(!child.in_check(child.side_to_move));
    assert!(!legal_moves(&child, GenMode::All).is_empty());
    let stop = AtomicBool::new(false);
    let mut tt = TranspositionTable::new(1);
    let mut searcher = new_searcher(&stop, &mut tt);
    searcher.draw.ensure_root(&board, 0);
    assert!(!searcher.child_allows_bad_capture_pruning(&child, 1));
    assert_eq!(searcher.prune_stats.draw_exemptions, 1);
    assert_eq!(searcher.prune_stats.terminal_exemptions, 0);
    assert_eq!(searcher.draw.debug_len(), 1);
}

#[test]
fn repetition_draw_guard_restores_the_existing_stack() {
    let root = Board::startpos();
    let stop = AtomicBool::new(false);
    let mut tt = TranspositionTable::new(1);
    let mut searcher = new_searcher(&stop, &mut tt);
    searcher.draw.ensure_root(&root, 0);
    let mut board = root;
    for (index, uci) in ["g1f3", "g8f6", "f3g1"].into_iter().enumerate() {
        board = play(&board, uci).1;
        searcher.draw.push_child(board.hash, index + 1);
    }
    let child = play(&board, "f6g8").1;
    assert_eq!(child.hash, root.hash);
    assert!(!child.in_check(child.side_to_move));
    assert!(!legal_moves(&child, GenMode::All).is_empty());
    assert!(!searcher.child_allows_bad_capture_pruning(&child, 4));
    assert_eq!(searcher.prune_stats.draw_exemptions, 1);
    assert_eq!(searcher.draw.debug_len(), 4);
}

#[test]
fn qsearch_skip_preserves_stand_pat_and_does_not_recurse() {
    let board = Board::from_fen("4k3/8/8/8/8/8/q6p/4K2R w - - 0 1").unwrap();
    let (mv, _) = play(&board, "h1h2");
    assert!(!see_ge(&board, mv, 0));
    assert_eq!(legal_moves(&board, GenMode::Captures).len(), 1);
    let stop = AtomicBool::new(false);
    let mut tt = TranspositionTable::new(1);
    let mut searcher = new_searcher(&stop, &mut tt);
    searcher.draw.ensure_root(&board, 0);
    let score = searcher.qsearch(&board, 0, -INFINITY, INFINITY);
    assert_eq!(score, evaluate(&board));
    assert_eq!(searcher.nodes, 1);
    assert_eq!(searcher.prune_stats.qsearch_skipped, 1);
    assert_eq!(searcher.prune_stats.guard_calls, 1);
    assert_eq!(searcher.draw.debug_len(), 1);
}

#[test]
fn qsearch_searches_a_checking_bad_capture() {
    let board = Board::from_fen("rr5k/8/8/8/8/8/8/1Q5K w - - 0 1").unwrap();
    assert_eq!(legal_moves(&board, GenMode::Captures).len(), 1);
    let stop = AtomicBool::new(false);
    let mut tt = TranspositionTable::new(1);
    let mut searcher = new_searcher(&stop, &mut tt);
    searcher.draw.ensure_root(&board, 0);
    let _ = searcher.qsearch(&board, 0, -INFINITY, INFINITY);
    assert!(searcher.nodes > 1);
    assert!(searcher.prune_stats.check_exemptions >= 1);
    assert_eq!(searcher.draw.debug_len(), 1);
}

#[test]
fn real_main_search_prunes_and_still_stores_the_root_result() {
    let board =
        Board::from_fen("r3kbnr/ppq2ppp/2n5/2ppp3/5Pb1/4PN2/PPPPB1PP/RNBQ1RK1 w kq - 0 7").unwrap();
    let stop = AtomicBool::new(false);
    let mut tt = TranspositionTable::new(1);
    let mut searcher = new_searcher(&stop, &mut tt);
    let score = searcher.negamax(&board, 3, 0, -INFINITY, INFINITY);
    println!("main pruning stats: {:?}", searcher.prune_stats);
    assert!(searcher.prune_stats.main_skipped > 0);
    assert_eq!(searcher.draw.debug_len(), 1);
    let line = searcher.line(0);
    assert!(!line.is_empty());
    let hash = searcher.draw.tt_hash(&board, 0);
    let entry = searcher.tt.probe(hash).unwrap();
    assert_eq!(entry.depth, 3);
    assert!([FLAG_EXACT, FLAG_LOWER, FLAG_UPPER].contains(&entry.flag));
    assert_eq!(entry.best_move, line.as_slice()[0]);
    assert_eq!(score_from_tt(entry.score, 0), score);

    let stop = AtomicBool::new(false);
    let mut tt = TranspositionTable::new(1);
    let mut root_pv = new_searcher(&stop, &mut tt);
    let _ = root_pv.negamax(&board, 1, 0, -INFINITY, INFINITY);
    assert_eq!(root_pv.prune_stats.main_skipped, 0);
    assert_eq!(root_pv.draw.debug_len(), 1);
}

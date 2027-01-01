use crate::board::Board;
use crate::board::movegen::{GenMode, legal_moves};
use crate::types::Move;

use super::see::see_ge;
use super::see_reference::{ReferenceStats, reference_total, reference_total_counted};
use super::see_stats::{reset_stats, stats as production_stats};

fn legal_move(fen: &str, uci: &str) -> (Board, Move) {
    let board = Board::from_fen(fen).unwrap();
    let mv = legal_moves(&board, GenMode::All)
        .iter()
        .copied()
        .find(|mv| mv.to_string() == uci)
        .unwrap_or_else(|| panic!("illegal test move {uci} in {fen}"));
    (board, mv)
}

fn assert_thresholds(board: &Board, mv: Move, expected: i64) {
    let before = *board;
    assert!(i64::from(i32::MIN) <= expected && expected <= i64::from(i32::MAX));
    let expected_i32 = expected as i32;
    for threshold in [
        i32::MIN,
        expected_i32 - 1,
        expected_i32,
        expected_i32 + 1,
        i32::MAX,
    ] {
        let actual = see_ge(board, mv, threshold);
        assert_eq!(
            actual,
            i64::from(threshold) <= expected,
            "SEE mismatch: FEN {} move {mv} threshold {threshold} reference {expected}",
            board.to_fen()
        );
        assert_eq!(*board, before, "SEE mutated its input Board");
        assert_eq!(
            see_ge(board, mv, threshold),
            actual,
            "SEE repeated call was not deterministic"
        );
    }
}

fn assert_matches_reference(board: &Board, mv: Move) -> i64 {
    let expected = reference_total(board, mv);
    assert_thresholds(board, mv, expected);
    expected
}

#[test]
fn frozen_corpus_matches_independent_full_board_reference() {
    reset_stats();
    let corpus = include_str!("../../tests/fixtures/see_captures.tsv");
    let mut rows = 0_usize;
    let mut totals = ReferenceStats::default();
    let mut tie_examples = 0_usize;
    let mut promotion_examples = 0_usize;
    for line in corpus.lines() {
        let (fen, uci) = line.split_once('\t').expect("corpus row has FEN and move");
        let (board, mv) = legal_move(fen, uci);
        let mut stats = ReferenceStats::default();
        let expected = reference_total_counted(&board, mv, &mut stats);
        assert_thresholds(&board, mv, expected);
        totals.calls += stats.calls;
        totals.states += stats.states;
        totals.legal_recaptures += stats.legal_recaptures;
        totals.selected_options += stats.selected_options;
        totals.tied_states += stats.tied_states;
        totals.nb_tied_states += stats.nb_tied_states;
        totals.square_tied_states += stats.square_tied_states;
        totals.max_tied_options = totals.max_tied_options.max(stats.max_tied_options);
        totals.promotion_branches += stats.promotion_branches;
        totals.max_depth = totals.max_depth.max(stats.max_depth);
        if stats.tied_states > 0 && tie_examples < 12 {
            println!("TIE {fen} {uci} value={expected} stats={stats:?}");
            tie_examples += 1;
        }
        if stats.promotion_branches > 0 && promotion_examples < 12 {
            println!("PROMOTION {fen} {uci} value={expected} stats={stats:?}");
            promotion_examples += 1;
        }
        rows += 1;
    }
    assert_eq!(rows, 512);
    assert_eq!(totals.tied_states, 32);
    assert_eq!(totals.nb_tied_states, 17);
    assert_eq!(totals.square_tied_states, 15);
    assert_eq!(totals.max_tied_options, 2);
    assert_eq!(totals.promotion_branches, 0);
    assert_eq!(totals.max_depth, 6);
    println!("CORPUS REFERENCE TOTALS {totals:?}");
    let production = production_stats();
    println!("CORPUS PRODUCTION TOTALS {production:?}");
    assert_eq!(production.calls, 5_120);
    assert!(production.transitions >= production.calls);
    assert!(production.recursive_states >= production.calls);
    assert!(production.tied_states > 0);
    assert!(production.max_attackers_at_state >= 2);
    assert_eq!(production.promotion_branches, 0);
    assert_eq!(production.promotion_mask, 0);
}

#[test]
fn extreme_negative_threshold_does_not_overflow() {
    let (board, mv) = legal_move("4k3/8/8/8/8/8/4p3/4R1K1 w - - 0 1", "e1e2");
    assert_eq!(assert_matches_reference(&board, mv), 100);
    assert!(see_ge(&board, mv, i32::MIN));
    assert!(see_ge(&board, mv, 100));
    assert!(!see_ge(&board, mv, 101));
}

#[test]
fn reference_counts_actual_recapture_branches() {
    let (board, mv) = legal_move("4k3/8/8/8/8/8/4p3/4R1K1 w - - 0 1", "e1e2");
    let mut stats = ReferenceStats::default();
    assert_eq!(reference_total_counted(&board, mv, &mut stats), 100);
    assert_eq!(stats.calls, 1);
    assert!(stats.states >= 1);
    assert_eq!(stats.selected_options, 0);
    assert_eq!(stats.promotion_branches, 0);
}

#[test]
fn preserved_synthetic_controls_match_new_policy() {
    for (fen, uci, expected) in [
        ("4k3/8/8/3pP3/8/8/K7/3r4 w - d6 0 2", "e5d6", 0),
        ("1r2k3/P7/8/8/8/8/8/4K3 w - - 0 1", "a7b8q", 1300),
        ("1r2k3/P7/8/8/8/8/8/4K3 w - - 0 1", "a7b8r", 900),
        ("1r2k3/P7/8/8/8/8/8/4K3 w - - 0 1", "a7b8n", 700),
        ("1r2k3/P7/8/8/8/8/8/4K3 w - - 0 1", "a7b8b", 700),
        ("4k3/8/4p3/r2p3R/8/8/8/3RR2K w - - 0 1", "d1d5", 100),
        ("4k3/8/8/8/8/8/q6p/R3K2R w - - 0 1", "h1h2", -400),
        ("rr5k/8/8/8/8/8/8/1Q5K w - - 0 1", "b1b8", -400),
        ("1q5k/8/8/8/8/8/8/RR5K b - - 0 1", "b8b1", -400),
        ("8/8/4k3/3p4/1N6/8/8/4K3 w - - 0 1", "b4d5", -200),
    ] {
        let (board, mv) = legal_move(fen, uci);
        assert_eq!(
            assert_matches_reference(&board, mv),
            expected,
            "{fen} {uci}"
        );
    }
}

#[test]
fn preserved_real_replay_captures_match_new_policy() {
    for (fen, moves, expected) in [
        (
            "r3kbnr/ppq2ppp/2n5/2ppp3/5Pb1/4PN2/PPPPB1PP/RNBQ1RK1 w kq - 0 7",
            &["f4e5", "c6e5", "f3e5", "g4e2", "d1e2"][..],
            &[0, 100, 0, 0, 300][..],
        ),
        (
            "3r1rk1/2q2ppp/p1n2n2/1p6/3PN3/P1N1BP1b/1PP1B2b/R2QR2K w - - 2 20",
            &["e4f6"][..],
            &[0][..],
        ),
        (
            "4B1k1/1b2pp1p/1q1p2p1/2rn4/3b4/P1N5/1PP2PPP/1R1QR1K1 b - - 0 18",
            &["d4f2", "g1f2", "c5c3"][..],
            &[-200, 300, 300][..],
        ),
        (
            "r5k1/1bp3p1/pp1p3b/4pr1P/1nP1N3/2NP4/PP3PBP/3R1RK1 w - - 0 21",
            &["e4d6", "c7d6", "g2b7"][..],
            &[-200, 300, 300][..],
        ),
        (
            "8/1p6/2P5/1P6/P7/5Kpk/8/8 b - - 0 44",
            &["b7c6", "b5c6", "g3g2", "c6c7", "g2g1n"][..],
            &[0, 100][..],
        ),
        (
            "8/8/8/2k4p/R6P/4K1P1/p7/1r6 b - - 7 61",
            &["a2a1r", "a4a1", "b1a1"][..],
            &[0, 500][..],
        ),
    ] {
        let mut board = Board::from_fen(fen).unwrap();
        let mut capture_index = 0_usize;
        for uci in moves {
            let mv = legal_moves(&board, GenMode::All)
                .iter()
                .copied()
                .find(|mv| mv.to_string() == *uci)
                .unwrap();
            if mv.is_capture() {
                let actual = assert_matches_reference(&board, mv);
                assert_eq!(actual, expected[capture_index], "{fen} {uci}");
                capture_index += 1;
            }
            board = board.make_move(mv);
        }
        assert_eq!(capture_index, expected.len(), "{fen}");
    }
}

#[test]
fn ep_dual_removal_reveals_bishop_and_rook_recaptures() {
    for fen in [
        "4k3/8/8/5pP1/7b/8/8/K7 w - f6 0 1",
        "4k3/8/8/5pP1/8/8/K7/5r2 w - f6 0 1",
    ] {
        let (board, mv) = legal_move(fen, "g5f6");
        let mut stats = ReferenceStats::default();
        let expected = reference_total_counted(&board, mv, &mut stats);
        assert_eq!(expected, 0, "{fen}");
        assert!(stats.legal_recaptures > 0, "{fen}: {stats:?}");
        assert!(stats.selected_options > 0, "{fen}: {stats:?}");
        assert_matches_reference(&board, mv);
    }
}

#[test]
fn horizontally_pinned_ep_capture_is_not_legal() {
    let board = Board::from_fen("4k3/8/8/r4pPK/8/8/8/8 w - f6 0 1").unwrap();
    assert!(board.ep_square.is_some());
    assert!(
        !legal_moves(&board, GenMode::All)
            .iter()
            .any(|mv| mv.to_string() == "g5f6")
    );
}

#[test]
fn adjacent_kings_reject_an_unsafe_king_recapture() {
    let (board, mv) = legal_move("8/8/8/8/8/5k2/R4p2/5K2 w - - 0 1", "a2f2");
    let mut stats = ReferenceStats::default();
    let expected = reference_total_counted(&board, mv, &mut stats);
    assert_eq!(expected, 100);
    assert_eq!(stats.legal_recaptures, 0, "{stats:?}");
    assert_matches_reference(&board, mv);
}

#[test]
fn simulated_recapture_promotions_branch_for_both_colors() {
    for (fen, uci) in [
        ("7k/8/8/8/8/8/p7/Rr5K w - - 0 1", "a1b1"),
        ("rR5k/P7/8/8/8/8/8/7K b - - 0 1", "a8b8"),
    ] {
        let (board, mv) = legal_move(fen, uci);
        let mut stats = ReferenceStats::default();
        let expected = reference_total_counted(&board, mv, &mut stats);
        assert_eq!(expected, -800, "{fen} {uci}");
        assert_eq!(stats.promotion_branches, 4, "{fen} {uci}: {stats:?}");
        reset_stats();
        assert!(see_ge(&board, mv, expected as i32));
        let production = production_stats();
        println!("PROMOTION PRODUCTION {fen} {uci} {production:?}");
        assert_eq!(production.calls, 1);
        assert_eq!(production.promotion_branches, 4);
        assert_eq!(production.promotion_mask, 0b1111);
        assert_eq!(production.selected_options, 4);
        assert!(production.recursive_states >= 5);
        assert_matches_reference(&board, mv);
    }
}

#[test]
#[should_panic(expected = "SEE requires an actual capture")]
fn quiet_capture_promotion_domain_is_explicit() {
    let (board, mv) = legal_move("1r2k3/P7/8/8/8/8/8/4K3 w - - 0 1", "a7a8q");
    see_ge(&board, mv, 0);
}

#[test]
#[should_panic(expected = "SEE requires an actual capture")]
fn quiet_underpromotion_domain_is_explicit() {
    let (board, mv) = legal_move("8/2P5/8/8/P7/5K1k/6p1/8 b - - 0 46", "g2g1n");
    see_ge(&board, mv, 0);
}

#[test]
#[should_panic(expected = "SEE requires an actual capture")]
fn castling_domain_is_explicit() {
    let (board, mv) = legal_move("r3k2r/8/8/8/8/8/8/R3K2R w KQkq - 0 1", "e1g1");
    see_ge(&board, mv, 0);
}

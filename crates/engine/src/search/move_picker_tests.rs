use super::move_picker::{History, MovePicker, record_cutoff};
use super::ordering::{is_quiet, tactical_score};
use super::params::KILLER_SLOTS;
use crate::board::Board;
use crate::board::movegen::{GenMode, legal_moves};
use crate::types::{Color, Move, MoveList, PieceKind, Square, flag};

fn find(moves: &MoveList, uci: &str) -> Move {
    moves
        .iter()
        .copied()
        .find(|mv| mv.to_string() == uci)
        .unwrap_or_else(|| panic!("missing test move {uci} in {moves:?}"))
}

fn drain(
    board: &Board,
    legal: MoveList,
    tt_move: Option<Move>,
    pv_move: Option<Move>,
    killers: [Move; KILLER_SLOTS],
    history: &History,
) -> MoveList {
    let mut picker = MovePicker::new(legal, tt_move, pv_move, killers);
    let mut output = MoveList::new();
    while let Some(mv) = picker.next_move(board, history) {
        output.push(mv);
    }
    picker.assert_complete();
    output
}

// Most picker unit tests use White to move. Real negamax integration tests
// index both color planes explicitly rather than relying on this helper.
fn white_history_index(mv: Move) -> (usize, usize, usize) {
    (0, mv.from().index(), mv.to().index())
}

#[test]
fn natural_exhaustion_covers_special_and_ordinary_moves_exactly_once() {
    let fens = [
        "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1",
        "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1",
        "1r2k3/P7/8/8/8/8/8/4K3 w - - 0 1",
        "4k3/8/8/3pP3/8/8/8/4K3 w - d6 0 2",
        "r3k2r/8/8/8/8/8/8/R3K2R w KQkq - 0 1",
        "4r2k/8/8/8/8/8/8/R3K3 w - - 0 1",
    ];
    let mut saw_ep = false;
    let mut saw_castle = false;
    let mut saw_promotions = [false; 4];
    for fen in fens {
        let board = Board::from_fen(fen).unwrap();
        let legal = legal_moves(&board, GenMode::All);
        let mut history = [[[0; 64]; 64]; 2];
        for mv in legal.iter().copied() {
            let (color, from, to) = white_history_index(mv);
            history[color][from][to] = -300 + 7 * from as i32 + to as i32;
        }
        let output = drain(
            &board,
            legal,
            None,
            None,
            [Move::NULL; KILLER_SLOTS],
            &history,
        );
        assert_eq!(output.len(), legal.len(), "coverage for {fen}");
        for (index, mv) in output.iter().copied().enumerate() {
            assert!(legal.as_slice().contains(&mv));
            assert!(!output.as_slice()[..index].contains(&mv), "duplicate {mv}");
            saw_ep |= mv.is_en_passant();
            saw_castle |= mv.is_castle();
            match mv.promotion_kind() {
                Some(PieceKind::Knight) => saw_promotions[0] = true,
                Some(PieceKind::Bishop) => saw_promotions[1] = true,
                Some(PieceKind::Rook) => saw_promotions[2] = true,
                Some(PieceKind::Queen) => saw_promotions[3] = true,
                _ => {}
            }
        }
    }
    assert!(saw_ep && saw_castle);
    assert_eq!(saw_promotions, [true; 4]);
}

#[test]
fn stage_order_is_tt_pv_tactical_killers_then_stable_history_quiets() {
    let board = Board::from_fen("4k3/8/8/3p4/4P3/8/8/4K3 w - - 0 1").unwrap();
    let legal = legal_moves(&board, GenMode::All);
    let quiet: Vec<Move> = legal.iter().copied().filter(|mv| is_quiet(*mv)).collect();
    assert!(quiet.len() >= 5);
    let tt = quiet[0];
    let pv = quiet[1];
    let killers = [quiet[2], quiet[3]];
    let capture = find(&legal, "e4d5");
    let history = [[[0; 64]; 64]; 2];
    let output = drain(&board, legal, Some(tt), Some(pv), killers, &history);

    let mut expected = vec![tt, pv, capture, killers[0], killers[1]];
    for mv in legal.iter().copied() {
        if is_quiet(mv) && !expected.contains(&mv) {
            expected.push(mv);
        }
    }
    assert_eq!(output.as_slice(), expected.as_slice());
}

#[test]
fn invalid_special_moves_are_ignored_and_full_move_dedup_keeps_promotions_distinct() {
    let board = Board::from_fen("1r2k3/P7/8/8/8/8/8/4K3 w - - 0 1").unwrap();
    let legal = legal_moves(&board, GenMode::All);
    let queen = find(&legal, "a7a8q");
    let knight = find(&legal, "a7a8n");
    assert_eq!(queen.from(), knight.from());
    assert_eq!(queen.to(), knight.to());
    assert_ne!(queen, knight);
    let outside = Move::new(Square::A1, Square::A2, flag::QUIET);
    let capture_promotion = find(&legal, "a7b8q");
    let history = [[[0; 64]; 64]; 2];

    let output = drain(
        &board,
        legal,
        Some(queen),
        Some(knight),
        [capture_promotion, queen],
        &history,
    );
    assert_eq!(output.as_slice()[0], queen);
    assert_eq!(output.as_slice()[1], knight);
    assert_eq!(output.len(), legal.len());

    let output = drain(
        &board,
        legal,
        Some(outside),
        Some(outside),
        [capture_promotion, queen],
        &history,
    );
    assert_eq!(output.len(), legal.len());
    for (index, mv) in output.iter().enumerate() {
        assert!(!output.as_slice()[..index].contains(mv));
    }
}

#[test]
fn equal_scores_keep_movegen_order_and_negative_history_has_no_sentinel_bug() {
    let board = Board::startpos();
    let legal = legal_moves(&board, GenMode::All);
    let zero = [[[0; 64]; 64]; 2];
    let output = drain(&board, legal, None, None, [Move::NULL; KILLER_SLOTS], &zero);
    assert_eq!(output, legal, "zero-score ties must be stable");

    let mut history = [[[0; 64]; 64]; 2];
    for mv in legal.iter().copied() {
        let (_, from, to) = white_history_index(mv);
        history[0][from][to] = -1_000;
    }
    for (mv, score) in legal.iter().copied().zip([-5, -10, -20]) {
        let (_, from, to) = white_history_index(mv);
        history[0][from][to] = score;
    }
    let output = drain(
        &board,
        legal,
        None,
        None,
        [Move::NULL; KILLER_SLOTS],
        &history,
    );
    assert_eq!(output.as_slice()[0], legal.as_slice()[0]);
    assert_eq!(output.as_slice()[1], legal.as_slice()[1]);
    assert_eq!(output.as_slice()[2], legal.as_slice()[2]);
}

#[test]
fn tactical_ties_are_stable() {
    let board = Board::from_fen("4k3/8/8/R1p1p2R/8/8/8/4K3 w - - 0 1").unwrap();
    let legal = legal_moves(&board, GenMode::All);
    let tactical: Vec<Move> = legal
        .iter()
        .copied()
        .filter(|mv| mv.is_capture() || mv.is_promotion())
        .collect();
    assert_eq!(tactical.len(), 2);
    let history = [[[0; 64]; 64]; 2];
    let output = drain(
        &board,
        legal,
        None,
        None,
        [Move::NULL; KILLER_SLOTS],
        &history,
    );
    assert_eq!(&output.as_slice()[..2], tactical.as_slice());
}

#[test]
fn good_tactical_precedes_quiets_and_bad_capture_follows() {
    let board = Board::from_fen("4k3/8/8/8/8/8/q6p/R3K2R w - - 0 1").unwrap();
    let legal = legal_moves(&board, GenMode::All);
    let queen_capture = find(&legal, "a1a2");
    let pawn_capture = find(&legal, "h1h2");
    assert!(tactical_score(&board, queen_capture) > tactical_score(&board, pawn_capture));
    let mut reordered = MoveList::new();
    reordered.push(pawn_capture);
    reordered.push(queen_capture);
    for mv in legal.iter().copied() {
        if mv != queen_capture && mv != pawn_capture {
            reordered.push(mv);
        }
    }
    assert_eq!(reordered.as_slice()[0], pawn_capture);
    let history = [[[0; 64]; 64]; 2];
    let output = drain(
        &board,
        reordered,
        None,
        None,
        [Move::NULL; KILLER_SLOTS],
        &history,
    );
    assert_eq!(output.len(), reordered.len());
    assert_eq!(output.as_slice()[0], queen_capture);
    assert_eq!(output.as_slice()[output.len() - 1], pawn_capture);
    assert_eq!(
        &output.as_slice()[1..output.len() - 1],
        &reordered.as_slice()[2..],
        "all quiets must be emitted before the bad capture in stable order"
    );
}

#[test]
fn quiet_scores_are_snapshotted_at_stage_entry() {
    let board =
        Board::from_fen("r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1")
            .unwrap();
    let legal = legal_moves(&board, GenMode::All);
    let quiet: Vec<Move> = legal.iter().copied().filter(|mv| is_quiet(*mv)).collect();
    assert!(quiet.len() >= 7);
    let tt = quiet[0];
    let pv = quiet[1];
    let killers = [quiet[2], quiet[3]];
    let first = quiet[4];
    let second = quiet[5];
    let third = quiet[6];
    let mut history = [[[0; 64]; 64]; 2];
    for (mv, score) in [(first, 30), (second, 20), (third, 10)] {
        let (_, from, to) = white_history_index(mv);
        history[0][from][to] = score;
    }
    let mut picker = MovePicker::new(legal, Some(tt), Some(pv), killers);

    // Mutate after construction but before the quiet stage. Constructor-time
    // snapshotting would choose `first` (30); stage-entry snapshotting must
    // observe these newer values and choose `third` (100).
    let (_, from, to) = white_history_index(first);
    history[0][from][to] = -100;
    let (_, from, to) = white_history_index(third);
    history[0][from][to] = 100;
    assert_eq!(picker.next_move(&board, &history), Some(tt));
    assert_eq!(picker.next_move(&board, &history), Some(pv));
    loop {
        let mv = picker.next_move(&board, &history).unwrap();
        if mv == killers[0] {
            break;
        }
        assert!(!is_quiet(mv), "unexpected quiet {mv} before killer stages");
    }
    assert_eq!(picker.next_move(&board, &history), Some(killers[1]));
    assert_eq!(picker.next_move(&board, &history), Some(third));

    // Once the quiet stage has started, later child updates must not reorder
    // its remaining moves. Live scoring would choose `first` (1000), while the
    // stage-entry snapshot chooses `second` (20).
    let (_, from, to) = white_history_index(first);
    history[0][from][to] = 1_000;
    let (_, from, to) = white_history_index(second);
    history[0][from][to] = -1_000;
    assert_eq!(picker.next_move(&board, &history), Some(second));
    while picker.next_move(&board, &history).is_some() {}
    picker.assert_complete();
}

#[test]
fn newly_written_cutoff_history_changes_the_next_iteration_order() {
    let board = Board::startpos();
    let legal = legal_moves(&board, GenMode::All);
    let cutoff = legal.as_slice()[2];
    let mut earlier = MoveList::new();
    earlier.push(legal.as_slice()[0]);
    earlier.push(legal.as_slice()[1]);
    let mut history = [[[0; 64]; 64]; 2];
    let mut killers = [Move::NULL; KILLER_SLOTS];
    record_cutoff(
        &mut history,
        &mut killers,
        Color::White,
        2,
        cutoff,
        &earlier,
    );

    // Isolate history from the killer slots: the newly written +4 entry must
    // beat all untouched zero entries in the next iterative-deepening picker.
    let mut next_iteration = MovePicker::new(legal, None, None, [Move::NULL; KILLER_SLOTS]);
    assert_eq!(next_iteration.next_move(&board, &history), Some(cutoff));
    while next_iteration.next_move(&board, &history).is_some() {}
    next_iteration.assert_complete();

    let fresh_history = [[[0; 64]; 64]; 2];
    let mut fresh_search = MovePicker::new(legal, None, None, [Move::NULL; KILLER_SLOTS]);
    assert_eq!(
        fresh_search.next_move(&board, &fresh_history),
        Some(legal.as_slice()[0])
    );
}

#[test]
fn cutoff_updates_are_linear_capped_by_depth_and_saturating_only_at_integer_limits() {
    let board = Board::startpos();
    let legal = legal_moves(&board, GenMode::All);
    let earlier = legal.as_slice()[0];
    let cutoff = legal.as_slice()[1];
    let mut earlier_quiets = MoveList::new();
    earlier_quiets.push(earlier);
    let mut history = [[[0; 64]; 64]; 2];
    let mut killers = [Move::NULL; KILLER_SLOTS];
    record_cutoff(
        &mut history,
        &mut killers,
        Color::White,
        3,
        cutoff,
        &earlier_quiets,
    );
    let (_, from, to) = white_history_index(cutoff);
    assert_eq!(history[0][from][to], 9);
    let (_, from, to) = white_history_index(earlier);
    assert_eq!(history[0][from][to], -9);
    assert_eq!(killers, [cutoff, Move::NULL]);

    let (_, from, to) = white_history_index(cutoff);
    history[0][from][to] = 16_000;
    let (_, from, to) = white_history_index(earlier);
    history[0][from][to] = -16_000;
    record_cutoff(
        &mut history,
        &mut killers,
        Color::White,
        21,
        cutoff,
        &earlier_quiets,
    );
    let (_, from, to) = white_history_index(cutoff);
    assert_eq!(history[0][from][to], 16_400, "no gravity or MAX_HIST clamp");
    let (_, from, to) = white_history_index(earlier);
    assert_eq!(history[0][from][to], -16_400);

    let (_, from, to) = white_history_index(cutoff);
    history[0][from][to] = i32::MAX - 100;
    let (_, from, to) = white_history_index(earlier);
    history[0][from][to] = i32::MIN + 100;
    record_cutoff(
        &mut history,
        &mut killers,
        Color::White,
        21,
        cutoff,
        &earlier_quiets,
    );
    let (_, from, to) = white_history_index(cutoff);
    assert_eq!(history[0][from][to], i32::MAX);
    let (_, from, to) = white_history_index(earlier);
    assert_eq!(history[0][from][to], i32::MIN);
}

#[test]
fn tactical_cutoffs_do_not_update_history_or_killers() {
    let board = Board::from_fen("1r2k3/P7/8/8/8/8/8/4K3 w - - 0 1").unwrap();
    let legal = legal_moves(&board, GenMode::All);
    let quiet = legal.iter().copied().find(|mv| is_quiet(*mv)).unwrap();
    let mut earlier = MoveList::new();
    earlier.push(quiet);
    for cutoff in [find(&legal, "a7b8q"), find(&legal, "a7a8q")] {
        let mut history = [[[7; 64]; 64]; 2];
        let before = history;
        let mut killers = [quiet, quiet];
        record_cutoff(
            &mut history,
            &mut killers,
            Color::White,
            8,
            cutoff,
            &earlier,
        );
        assert_eq!(history, before);
        assert_eq!(killers, [quiet, quiet]);
    }
}

#[test]
fn killer_replacement_is_deterministic_and_duplicate_free() {
    let board = Board::startpos();
    let legal = legal_moves(&board, GenMode::All);
    let a = legal.as_slice()[0];
    let b = legal.as_slice()[1];
    let c = legal.as_slice()[2];
    let empty = MoveList::new();
    for (initial, cutoff, expected) in [
        ([Move::NULL, Move::NULL], c, [c, Move::NULL]),
        ([a, b], a, [a, b]),
        ([a, b], b, [b, a]),
        ([a, a], c, [c, a]),
    ] {
        let mut history = [[[0; 64]; 64]; 2];
        let mut killers = initial;
        record_cutoff(&mut history, &mut killers, Color::White, 1, cutoff, &empty);
        assert_eq!(killers, expected);
        assert!(killers[1].is_null() || killers[0] != killers[1]);
    }
}

#[test]
#[should_panic(expected = "picker ended before natural exhaustion")]
fn completeness_assertion_rejects_partial_emission() {
    let board = Board::startpos();
    let legal = legal_moves(&board, GenMode::All);
    let picker = MovePicker::new(legal, None, None, [Move::NULL; KILLER_SLOTS]);
    picker.assert_complete();
}

#[test]
fn picker_stack_footprint_is_bounded() {
    assert!(size_of::<MovePicker>() <= 4096);
}

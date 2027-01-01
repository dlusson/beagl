use super::move_picker::{MoveOrigin, MovePicker, PickedMove, PickerStats, TacticalClass};
use super::ordering::is_quiet;
use super::params::KILLER_SLOTS;
use crate::board::Board;
use crate::board::movegen::{GenMode, legal_moves};
use crate::types::{Move, MoveList};

fn find(moves: &MoveList, uci: &str) -> Move {
    moves
        .iter()
        .copied()
        .find(|mv| mv.to_string() == uci)
        .unwrap()
}

fn drain(
    board: &Board,
    legal: MoveList,
    tt_move: Option<Move>,
    pv_move: Option<Move>,
) -> (Vec<PickedMove>, PickerStats) {
    let history = [[[0; 64]; 64]; 2];
    let mut picker = MovePicker::new(legal, tt_move, pv_move, [Move::NULL; KILLER_SLOTS]);
    let mut output = Vec::new();
    while let Some(picked) = picker.next(board, &history) {
        output.push(picked);
    }
    picker.assert_complete();
    (output, picker.stats())
}

fn assert_exactly_once(output: &[PickedMove], legal: &MoveList) {
    assert_eq!(output.len(), legal.len());
    for (index, picked) in output.iter().enumerate() {
        assert!(legal.as_slice().contains(&picked.mv));
        assert!(
            !output[..index]
                .iter()
                .any(|earlier| earlier.mv == picked.mv)
        );
    }
}

#[test]
fn metadata_and_counters_distinguish_good_bad_and_quiet_moves() {
    let board = Board::from_fen("4k3/8/8/8/8/8/q6p/R3K2R w - - 0 1").unwrap();
    let legal = legal_moves(&board, GenMode::All);
    let (output, stats) = drain(&board, legal, None, None);
    assert_exactly_once(&output, &legal);
    let good = output
        .iter()
        .find(|picked| picked.mv == find(&legal, "a1a2"))
        .unwrap();
    let bad = output
        .iter()
        .find(|picked| picked.mv == find(&legal, "h1h2"))
        .unwrap();
    assert_eq!(good.origin, MoveOrigin::Other);
    assert_eq!(good.tactical_class, Some(TacticalClass::GoodCapture));
    assert_eq!(bad.origin, MoveOrigin::Other);
    assert_eq!(bad.tactical_class, Some(TacticalClass::BadCapture));
    assert!(
        output
            .iter()
            .filter(|picked| is_quiet(picked.mv))
            .all(|picked| picked.origin == MoveOrigin::Other && picked.tactical_class.is_none())
    );
    assert_eq!(
        stats,
        PickerStats {
            tactical_total: 2,
            dedup_skips: 0,
            visited: 2,
            captures_classified: 2,
            bad_deferred: 1,
            quiet_promotions: 0,
        }
    );
}

#[test]
fn tt_pv_dedup_precedes_any_see_classification() {
    let board = Board::from_fen("4k3/8/8/8/8/8/q6p/R3K2R w - - 0 1").unwrap();
    let legal = legal_moves(&board, GenMode::All);
    let bad = find(&legal, "h1h2");
    let good = find(&legal, "a1a2");
    let history = [[[0; 64]; 64]; 2];
    let mut picker = MovePicker::new(legal, Some(bad), Some(good), [Move::NULL; KILLER_SLOTS]);
    let first = picker.next(&board, &history).unwrap();
    assert_eq!(first.mv, bad);
    assert_eq!(first.origin, MoveOrigin::Tt);
    assert_eq!(first.tactical_class, None);
    assert_eq!(picker.stats(), PickerStats::default());
    let second = picker.next(&board, &history).unwrap();
    assert_eq!(second.mv, good);
    assert_eq!(second.origin, MoveOrigin::Pv);
    assert_eq!(second.tactical_class, None);

    let mut output = vec![first, second];
    while let Some(picked) = picker.next(&board, &history) {
        output.push(picked);
    }
    picker.assert_complete();
    assert_exactly_once(&output, &legal);
    assert_eq!(
        picker.stats(),
        PickerStats {
            tactical_total: 2,
            dedup_skips: 2,
            visited: 0,
            captures_classified: 0,
            bad_deferred: 0,
            quiet_promotions: 0,
        }
    );
}

#[test]
fn quiet_and_capture_promotions_are_explicit_and_distinct() {
    let board = Board::from_fen("1r2k3/P7/8/8/8/8/8/4K3 w - - 0 1").unwrap();
    let legal = legal_moves(&board, GenMode::All);
    let (output, stats) = drain(&board, legal, None, None);
    assert_exactly_once(&output, &legal);
    let quiet_promotions: Vec<_> = output
        .iter()
        .filter(|picked| picked.tactical_class == Some(TacticalClass::QuietPromotion))
        .collect();
    let good_captures: Vec<_> = output
        .iter()
        .filter(|picked| picked.tactical_class == Some(TacticalClass::GoodCapture))
        .collect();
    assert_eq!(quiet_promotions.len(), 4);
    assert_eq!(good_captures.len(), 4);
    assert!(
        quiet_promotions
            .iter()
            .all(|picked| !picked.mv.is_capture())
    );
    assert!(good_captures.iter().all(|picked| picked.mv.is_capture()));
    assert_eq!(stats.tactical_total, 8);
    assert_eq!(stats.visited, 8);
    assert_eq!(stats.captures_classified, 4);
    assert_eq!(stats.quiet_promotions, 4);
    assert_eq!(stats.bad_deferred, 0);
}

#[test]
fn early_good_cutoff_leaves_a_real_unclassified_suffix() {
    let board = Board::from_fen("4k3/8/8/8/8/8/q6p/R3K2R w - - 0 1").unwrap();
    let legal = legal_moves(&board, GenMode::All);
    let history = [[[0; 64]; 64]; 2];
    let mut picker = MovePicker::new(legal, None, None, [Move::NULL; KILLER_SLOTS]);
    let first = picker.next(&board, &history).unwrap();
    assert_eq!(first.mv, find(&legal, "a1a2"));
    assert_eq!(first.tactical_class, Some(TacticalClass::GoodCapture));
    assert_eq!(picker.tactical_progress(), (1, 2));
    assert_eq!(picker.stats().captures_classified, 1);
    assert_eq!(picker.stats().bad_deferred, 0);

    let mut output = vec![first];
    while let Some(picked) = picker.next(&board, &history) {
        output.push(picked);
    }
    picker.assert_complete();
    assert_exactly_once(&output, &legal);
    assert_eq!(picker.stats().captures_classified, 2);
    assert_eq!(picker.stats().bad_deferred, 1);
}

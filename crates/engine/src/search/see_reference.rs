use crate::board::Board;
use crate::board::movegen::{GenMode, legal_moves};
use crate::types::{Color, Move, PieceKind, Square};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct ReferenceStats {
    pub calls: u64,
    pub states: u64,
    pub legal_recaptures: u64,
    pub selected_options: u64,
    pub tied_states: u64,
    pub nb_tied_states: u64,
    pub square_tied_states: u64,
    pub max_tied_options: usize,
    pub promotion_branches: u64,
    pub max_depth: usize,
}

// Deliberately independent of production SEE values and state transitions.
const fn value(kind: PieceKind) -> i64 {
    match kind {
        PieceKind::Pawn => 100,
        PieceKind::Knight | PieceKind::Bishop => 300,
        PieceKind::Rook => 500,
        PieceKind::Queen => 900,
        PieceKind::King => 20_000,
    }
}

fn promotion_delta(mv: Move) -> i64 {
    mv.promotion_kind().map_or(0, |kind| value(kind) - 100)
}

pub(super) fn reference_total(board: &Board, mv: Move) -> i64 {
    reference_total_counted(board, mv, &mut ReferenceStats::default())
}

pub(super) fn reference_total_counted(board: &Board, mv: Move, stats: &mut ReferenceStats) -> i64 {
    stats.calls += 1;
    assert!(mv.is_capture() && !mv.is_castle());
    assert!(
        legal_moves(board, GenMode::All).as_slice().contains(&mv),
        "reference initial move must be legal: {mv}"
    );
    let moving = board.piece_on(mv.from()).expect("reference mover");
    let victim_square = if mv.is_en_passant() {
        Square::from_coords(mv.to().file(), mv.from().rank())
    } else {
        mv.to()
    };
    let victim = board.piece_on(victim_square).expect("reference victim");
    assert_ne!(victim.kind(), PieceKind::King);
    let initial_gain = value(victim.kind()) + promotion_delta(mv);
    let child = board.make_move(mv);
    initial_gain + reference_value(&child, moving.color(), mv.to(), stats, 1)
}

fn reference_value(
    board: &Board,
    initial_side: Color,
    target: Square,
    stats: &mut ReferenceStats,
    depth: usize,
) -> i64 {
    stats.states += 1;
    stats.max_depth = stats.max_depth.max(depth);
    let victim = board.piece_on(target).expect("reference target occupant");
    if victim.kind() == PieceKind::King {
        return 0;
    }

    let legal = legal_moves(board, GenMode::All);
    let mut recaptures = Vec::new();
    for mv in legal.iter().copied() {
        if !mv.is_capture() || mv.to() != target {
            continue;
        }
        assert!(
            !mv.is_en_passant(),
            "occupied target cannot be an EP recapture"
        );
        let attacker = board.piece_on(mv.from()).expect("reference attacker");
        assert_eq!(attacker.color(), board.side_to_move);
        recaptures.push((mv, value(attacker.kind()), attacker.kind()));
    }
    stats.legal_recaptures += recaptures.len() as u64;
    let Some(minimum) = recaptures.iter().map(|(_, value, _)| *value).min() else {
        return 0;
    };

    let mut tied_count = 0_usize;
    let mut has_knight = false;
    let mut has_bishop = false;
    let mut square_tie = false;
    for (index, (mv, attacker_value, kind)) in recaptures.iter().enumerate() {
        if *attacker_value != minimum {
            continue;
        }
        tied_count += 1;
        has_knight |= *kind == PieceKind::Knight;
        has_bishop |= *kind == PieceKind::Bishop;
        for (other_mv, other_value, other_kind) in &recaptures[..index] {
            if *other_value == minimum && *other_kind == *kind && other_mv.from() != mv.from() {
                square_tie = true;
            }
        }
    }
    if tied_count > 1 {
        stats.tied_states += 1;
        stats.nb_tied_states += u64::from(has_knight && has_bishop);
        stats.square_tied_states += u64::from(square_tie);
        stats.max_tied_options = stats.max_tied_options.max(tied_count);
    }
    stats.selected_options += tied_count as u64;

    // Zero is optional stopping. The initial side maximizes; its opponent
    // minimizes. Every legal minimum-value tie and every encoded promotion is
    // a distinct option, exactly as in the design contract.
    let mut best = 0_i64;
    for (mv, attacker_value, _) in recaptures {
        if attacker_value != minimum {
            continue;
        }
        stats.promotion_branches += u64::from(mv.promotion_kind().is_some());
        let gain = value(victim.kind()) + promotion_delta(mv);
        let child = board.make_move(mv);
        let continuation = reference_value(&child, initial_side, target, stats, depth + 1);
        let total = if board.side_to_move == initial_side {
            gain + continuation
        } else {
            -gain + continuation
        };
        if board.side_to_move == initial_side {
            best = best.max(total);
        } else {
            best = best.min(total);
        }
    }
    best
}

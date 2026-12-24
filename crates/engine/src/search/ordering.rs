use crate::board::Board;
use crate::eval::piece_value;
use crate::types::{Move, MoveList, PieceKind};

/// Quiet for killers, history, and the later pruning heuristics excludes every
/// promotion, including quiet promotions, as well as every capture.
pub(super) fn is_quiet(mv: Move) -> bool {
    !mv.is_capture() && !mv.is_promotion()
}

pub(super) fn tactical_score(board: &Board, mv: Move) -> i32 {
    let attacker = board
        .piece_on(mv.from())
        .map_or(0, |piece| piece_value(piece.kind()));
    let victim = if mv.is_en_passant() {
        piece_value(PieceKind::Pawn)
    } else {
        board
            .piece_on(mv.to())
            .map_or(0, |piece| piece_value(piece.kind()))
    };
    victim * 16 - attacker
}

/// Stable, allocation-free MVV-LVA ordering. Equal-scored moves retain their
/// deterministic movegen order.
pub(super) fn order_by_mvv_lva(board: &Board, moves: &mut MoveList) {
    for index in 1..moves.len() {
        let mv = moves.as_slice()[index];
        let score = tactical_score(board, mv);
        let mut insertion = index;
        while insertion > 0 {
            let previous = moves.as_slice()[insertion - 1];
            if tactical_score(board, previous) >= score {
                break;
            }
            moves.as_mut_slice()[insertion] = previous;
            insertion -= 1;
        }
        moves.as_mut_slice()[insertion] = mv;
    }
}

pub(super) fn move_to_front(moves: &mut MoveList, preferred: Option<Move>) {
    let Some(preferred) = preferred else {
        return;
    };
    if let Some(index) = moves.iter().position(|mv| *mv == preferred) {
        moves.as_mut_slice().swap(0, index);
    }
}

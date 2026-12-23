use crate::board::Board;
#[cfg(test)]
use crate::types::Square;
use crate::types::{Color, PieceKind, Score};

pub const fn piece_value(kind: PieceKind) -> i32 {
    match kind {
        PieceKind::Pawn => 100,
        PieceKind::Knight => 320,
        PieceKind::Bishop => 330,
        PieceKind::Rook => 500,
        PieceKind::Queen => 900,
        PieceKind::King => 0,
    }
}

fn from_white_perspective(score: i32, side: Color) -> Score {
    Score(if side == Color::White { score } else { -score } as i16)
}

pub fn evaluate(board: &Board) -> Score {
    let mut score = 0_i32;
    for color in Color::ALL {
        for kind in PieceKind::ALL {
            let material = board.piece_bb(color, kind).count() as i32 * piece_value(kind);
            score += if color == Color::White {
                material
            } else {
                -material
            };
        }
    }
    from_white_perspective(score, board.side_to_move)
}

#[cfg(test)]
pub fn evaluate_fresh(board: &Board) -> Score {
    let mut score = 0_i32;
    for square in Square::ALL {
        if let Some(piece) = board.piece_on(square) {
            let value = piece_value(piece.kind());
            score += if piece.color() == Color::White {
                value
            } else {
                -value
            };
        }
    }
    from_white_perspective(score, board.side_to_move)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn material_is_symmetric_and_side_relative() {
        let start = Board::startpos();
        assert_eq!(evaluate(&start), Score(0));
        let white_queen = Board::from_fen("4k3/8/8/8/8/8/8/4K2Q w - - 0 1").unwrap();
        assert_eq!(evaluate(&white_queen), Score(900));
        let black_to_move = Board::from_fen("4k3/8/8/8/8/8/8/4K2Q b - - 0 1").unwrap();
        assert_eq!(evaluate(&black_to_move), Score(-900));
    }

    #[test]
    fn bitboard_and_mailbox_evaluation_match() {
        for fen in [
            crate::fen::START_FEN,
            "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1",
            "8/2p5/3p4/KP5r/1R3p1k/8/4P1P1/8 w - - 0 1",
        ] {
            let board = Board::from_fen(fen).unwrap();
            assert_eq!(evaluate(&board), evaluate_fresh(&board));
        }
    }
}

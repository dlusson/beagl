mod pesto;

use crate::board::Board;
use crate::types::{Color, MATE_BOUND, PieceKind, Score, Square};
use pesto::{EG_PSQT, EG_VALUE, MAX_PHASE, MG_PSQT, MG_VALUE};

/// Middlegame PeSTO value, also suitable for basic capture ordering.
pub const fn piece_value(kind: PieceKind) -> i32 {
    MG_VALUE[kind.index()]
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Accumulator {
    mg: i32,
    eg: i32,
    phase: i32,
}

impl Accumulator {
    fn add(&mut self, color: Color, kind: PieceKind, square: Square) {
        let kind_index = kind.index();
        let table_square = pesto::table_square(color, square).index();
        let sign = if color == Color::White { 1 } else { -1 };
        self.mg += sign * (MG_VALUE[kind_index] + MG_PSQT[kind_index][table_square]);
        self.eg += sign * (EG_VALUE[kind_index] + EG_PSQT[kind_index][table_square]);
        self.phase += pesto::phase_weight(kind);
    }

    fn taper(self, side: Color) -> Score {
        let mg_phase = self.phase.clamp(0, MAX_PHASE);
        let eg_phase = MAX_PHASE - mg_phase;
        let white_perspective = (self.mg * mg_phase + self.eg * eg_phase) / MAX_PHASE;
        let score = if side == Color::White {
            white_perspective
        } else {
            -white_perspective
        };
        // Evaluation must remain outside the mate band even for malformed FENs
        // with extreme material. Legal positions are many orders below this.
        let limit = i32::from(MATE_BOUND.0 - 1);
        Score(score.clamp(-limit, limit) as i16)
    }
}

fn accumulate_bitboards(board: &Board) -> Accumulator {
    let mut accumulated = Accumulator::default();
    for color in Color::ALL {
        for kind in PieceKind::ALL {
            for square in board.piece_bb(color, kind) {
                accumulated.add(color, kind, square);
            }
        }
    }
    accumulated
}

#[cfg(any(test, debug_assertions))]
fn accumulate_fresh(board: &Board) -> Accumulator {
    let mut accumulated = Accumulator::default();
    for square in Square::ALL {
        if let Some(piece) = board.piece_on(square) {
            accumulated.add(piece.color(), piece.kind(), square);
        }
    }
    accumulated
}

fn evaluate_bitboards(board: &Board) -> Score {
    accumulate_bitboards(board).taper(board.side_to_move)
}

#[cfg(any(test, debug_assertions))]
fn evaluate_fresh(board: &Board) -> Score {
    accumulate_fresh(board).taper(board.side_to_move)
}

pub fn evaluate(board: &Board) -> Score {
    let score = evaluate_bitboards(board);
    #[cfg(debug_assertions)]
    debug_assert_eq!(
        score,
        evaluate_fresh(board),
        "bitboard/mailbox PeSTO evaluation mismatch"
    );
    score
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaluation_is_symmetric_and_side_relative() {
        let start = Board::startpos();
        assert_eq!(evaluate(&start), Score(0));

        let white_to_move = Board::from_fen("4k3/8/8/8/8/8/8/4K2Q w - - 0 1").unwrap();
        let black_to_move = Board::from_fen("4k3/8/8/8/8/8/8/4K2Q b - - 0 1").unwrap();
        // Kings cancel after black's rank mirroring. The h1 queen is
        // MG=(1025-50), EG=(936-41), phase=4:
        // (975*4 + 895*20) / 24 = 908 (integer truncation).
        assert_eq!(evaluate(&white_to_move), Score(908));
        assert_eq!(evaluate(&white_to_move), -evaluate(&black_to_move));

        let mirrored_pawns = Board::from_fen("4k3/p7/8/8/8/8/P7/4K3 w - - 0 1").unwrap();
        assert_eq!(evaluate(&mirrored_pawns), Score(0));
    }

    #[test]
    fn color_mirrored_positions_have_the_same_side_relative_score() {
        let original = Board::from_fen("4k3/P7/8/8/8/8/8/4K3 w - - 0 1").unwrap();
        let mirrored = Board::from_fen("4k3/8/8/8/8/8/p7/4K3 b - - 0 1").unwrap();
        assert_eq!(evaluate(&original), evaluate(&mirrored));
        assert!(evaluate(&original) > Score(0));
    }

    #[test]
    fn phase_counts_both_colors_and_taper_is_exact() {
        assert_eq!(accumulate_bitboards(&Board::startpos()).phase, 24);
        let kings = Board::from_fen("4k3/8/8/8/8/8/8/4K3 w - - 0 1").unwrap();
        assert_eq!(accumulate_bitboards(&kings).phase, 0);
        let pieces = Board::from_fen("rnbqk3/8/8/8/8/8/8/RNBQK3 w - - 0 1").unwrap();
        assert_eq!(accumulate_bitboards(&pieces).phase, 16);

        let halfway = Accumulator {
            mg: 240,
            eg: 120,
            phase: 12,
        };
        assert_eq!(halfway.taper(Color::White), Score(180));
        assert_eq!(halfway.taper(Color::Black), Score(-180));
        assert_eq!(
            Accumulator {
                phase: 99,
                ..halfway
            }
            .taper(Color::White),
            Score(240)
        );
        assert_eq!(
            Accumulator {
                phase: 0,
                ..halfway
            }
            .taper(Color::White),
            Score(120)
        );
    }

    #[test]
    fn extreme_material_stays_bounded_and_outside_the_mate_band() {
        let score = Accumulator {
            mg: 2_000_000,
            eg: 2_000_000,
            phase: 24,
        }
        .taper(Color::White);
        assert_eq!(score, Score(MATE_BOUND.0 - 1));
        assert!(!score.is_mate());
    }

    #[test]
    fn bitboard_and_mailbox_evaluation_match() {
        for fen in [
            crate::fen::START_FEN,
            "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1",
            "8/2p5/3p4/KP5r/1R3p1k/8/4P1P1/8 w - - 0 1",
            "rnbqk3/8/8/8/8/8/8/RNBQK3 b - - 0 1",
        ] {
            let board = Board::from_fen(fen).unwrap();
            assert_eq!(accumulate_bitboards(&board), accumulate_fresh(&board));
            assert_eq!(evaluate(&board), evaluate_fresh(&board));
        }
    }

    #[test]
    fn capture_ordering_values_use_pesto_middlegame_values() {
        assert_eq!(piece_value(PieceKind::Pawn), 82);
        assert_eq!(piece_value(PieceKind::Knight), 337);
        assert_eq!(piece_value(PieceKind::Queen), 1025);
        assert_eq!(piece_value(PieceKind::King), 0);
    }
}

pub mod attacks;
mod magics;
mod zobrist;

use crate::types::{Bitboard, Color, Piece, PieceKind, Square};
use zobrist::{CASTLING_KEYS, EP_FILE_KEYS, PIECE_KEYS, SIDE_KEY};

pub mod castling {
    pub const WHITE_KING: u8 = 1;
    pub const WHITE_QUEEN: u8 = 2;
    pub const BLACK_KING: u8 = 4;
    pub const BLACK_QUEEN: u8 = 8;
}

pub const CASTLING_MASK: [u8; 64] = {
    let mut masks = [0xff; 64];
    masks[Square::A1.index()] = !castling::WHITE_QUEEN;
    masks[Square::E1.index()] = !(castling::WHITE_KING | castling::WHITE_QUEEN);
    masks[Square::H1.index()] = !castling::WHITE_KING;
    masks[Square::A8.index()] = !castling::BLACK_QUEEN;
    masks[Square::E8.index()] = !(castling::BLACK_KING | castling::BLACK_QUEEN);
    masks[Square::H8.index()] = !castling::BLACK_KING;
    masks
};

/// Compact Copy-Make position. Mutable operations work on a stack copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Board {
    pub pieces: [Bitboard; 6],
    pub colors: [Bitboard; 2],
    pub mailbox: [Option<Piece>; 64],
    pub side_to_move: Color,
    pub castling_rights: u8,
    pub ep_square: Option<Square>,
    pub halfmove_clock: u8,
    pub fullmove_number: u16,
    pub hash: u64,
}

impl Board {
    pub const fn empty() -> Self {
        Self {
            pieces: [Bitboard::EMPTY; 6],
            colors: [Bitboard::EMPTY; 2],
            mailbox: [None; 64],
            side_to_move: Color::White,
            castling_rights: 0,
            ep_square: None,
            halfmove_clock: 0,
            fullmove_number: 1,
            hash: 0,
        }
    }

    pub fn startpos() -> Self {
        Self::from_fen(crate::fen::START_FEN).expect("the built-in start FEN is valid")
    }

    pub const fn piece_on(&self, square: Square) -> Option<Piece> {
        self.mailbox[square.index()]
    }

    pub const fn piece_bb(&self, color: Color, kind: PieceKind) -> Bitboard {
        Bitboard(self.pieces[kind.index()].0 & self.colors[color.index()].0)
    }

    pub const fn color_bb(&self, color: Color) -> Bitboard {
        self.colors[color.index()]
    }

    pub const fn occupied(&self) -> Bitboard {
        Bitboard(self.colors[0].0 | self.colors[1].0)
    }

    pub fn king_square(&self, color: Color) -> Square {
        let kings = self.pieces[PieceKind::King.index()] & self.colors[color.index()];
        debug_assert_eq!(kings.count(), 1, "each side must have exactly one king");
        let mut squares = kings;
        squares.pop_lsb()
    }

    pub fn is_square_attacked(&self, square: Square, by_color: Color) -> bool {
        let occupied = self.occupied();
        if !(attacks::pawn_attacks(by_color.opposite(), square)
            & self.piece_bb(by_color, PieceKind::Pawn))
        .is_empty()
        {
            return true;
        }
        if !(attacks::knight_attacks(square) & self.piece_bb(by_color, PieceKind::Knight))
            .is_empty()
        {
            return true;
        }
        if !(attacks::king_attacks(square) & self.piece_bb(by_color, PieceKind::King)).is_empty() {
            return true;
        }
        let diagonal = attacks::bishop_attacks(square, occupied)
            & (self.piece_bb(by_color, PieceKind::Bishop)
                | self.piece_bb(by_color, PieceKind::Queen));
        if !diagonal.is_empty() {
            return true;
        }
        !(attacks::rook_attacks(square, occupied)
            & (self.piece_bb(by_color, PieceKind::Rook)
                | self.piece_bb(by_color, PieceKind::Queen)))
        .is_empty()
    }

    pub fn in_check(&self, color: Color) -> bool {
        self.is_square_attacked(self.king_square(color), color.opposite())
    }

    pub fn compute_hash_from_scratch(&self) -> u64 {
        let mut hash = 0_u64;
        for square in Square::ALL {
            if let Some(piece) = self.piece_on(square) {
                hash ^= PIECE_KEYS[piece.index()][square.index()];
            }
        }
        hash ^= CASTLING_KEYS[self.castling_rights as usize];
        if let Some(square) = self.ep_square {
            hash ^= EP_FILE_KEYS[square.file() as usize];
        }
        if self.side_to_move == Color::Black {
            hash ^= SIDE_KEY;
        }
        hash
    }

    pub(crate) fn put_piece(&mut self, square: Square, piece: Piece) {
        debug_assert_eq!(self.piece_on(square), None);
        self.mailbox[square.index()] = Some(piece);
        self.pieces[piece.kind().index()].set(square);
        self.colors[piece.color().index()].set(square);
        self.hash ^= PIECE_KEYS[piece.index()][square.index()];
    }

    #[cfg(debug_assertions)]
    pub fn debug_assert_invariants(&self) {
        for first in 0..6 {
            for second in first + 1..6 {
                assert_eq!((self.pieces[first] & self.pieces[second]).0, 0);
            }
        }
        for kind in PieceKind::ALL {
            let mut expected = Bitboard::EMPTY;
            for square in Square::ALL {
                if self
                    .piece_on(square)
                    .is_some_and(|piece| piece.kind() == kind)
                {
                    expected.set(square);
                }
            }
            assert_eq!(
                self.pieces[kind.index()],
                expected,
                "piece bitboard mismatch"
            );
        }
        for color in Color::ALL {
            let mut union = Bitboard::EMPTY;
            for square in Square::ALL {
                if self
                    .piece_on(square)
                    .is_some_and(|piece| piece.color() == color)
                {
                    union.set(square);
                }
            }
            assert_eq!(
                self.colors[color.index()],
                union,
                "color occupancy mismatch"
            );
        }
        for square in Square::ALL {
            let mailbox = self.piece_on(square);
            let bitboard = mailbox.is_some_and(|piece| {
                self.pieces[piece.kind().index()].contains(square)
                    && self.colors[piece.color().index()].contains(square)
            });
            assert_eq!(mailbox.is_some(), bitboard, "mailbox mismatch at {square}");
            assert_eq!(self.occupied().contains(square), mailbox.is_some());
        }
        assert_eq!(self.pieces[PieceKind::King.index()].count(), 2);
        assert_eq!(
            (self.pieces[PieceKind::King.index()] & self.colors[0]).count(),
            1
        );
        assert_eq!(
            (self.pieces[PieceKind::King.index()] & self.colors[1]).count(),
            1
        );
        assert_eq!(
            self.hash,
            self.compute_hash_from_scratch(),
            "Zobrist hash mismatch"
        );
    }

    #[cfg(not(debug_assertions))]
    #[inline(always)]
    pub fn debug_assert_invariants(&self) {}
}

impl Default for Board {
    fn default() -> Self {
        Self::startpos()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn board_is_compact_and_copy() {
        fn assert_copy<T: Copy>() {}
        assert_copy::<Board>();
        assert!(std::mem::size_of::<Board>() <= 192);
        assert_eq!(std::mem::size_of::<Option<Piece>>(), 1);
    }

    #[test]
    fn startpos_invariants_and_hash_parity() {
        let board = Board::startpos();
        board.debug_assert_invariants();
        assert_eq!(board.occupied().count(), 32);
        assert_eq!(board.king_square(Color::White), Square::E1);
        assert_eq!(board.king_square(Color::Black), Square::E8);
        assert_eq!(board.hash, board.compute_hash_from_scratch());
    }

    #[test]
    fn board_attack_queries_cover_leapers_and_sliders() {
        let board = Board::startpos();
        assert!(!board.in_check(Color::White));
        assert!(!board.in_check(Color::Black));
        assert!(board.is_square_attacked(Square::D3, Color::White));
        assert!(board.is_square_attacked(Square::from_coords(5, 2), Color::White));
        assert!(board.is_square_attacked(Square::D6, Color::Black));
        assert!(!board.is_square_attacked(Square::E4, Color::White));

        let rook_check = Board::from_fen("4k3/8/8/8/8/8/4r3/4K3 w - - 0 1").unwrap();
        assert!(rook_check.in_check(Color::White));
        assert!(!rook_check.in_check(Color::Black));
        let bishop_check = Board::from_fen("4k3/8/8/8/8/2b5/8/4K3 w - - 0 1").unwrap();
        assert!(bishop_check.in_check(Color::White));
    }
}

pub mod attacks;
mod magics;
pub mod movegen;
mod zobrist;

use crate::types::{Bitboard, Color, Move, Piece, PieceKind, Square, flag};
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
        if let Some(square) = self.ep_square
            && self.has_legal_ep_capture()
        {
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

    fn remove_piece(&mut self, square: Square) -> Option<Piece> {
        let piece = self.piece_on(square)?;
        self.mailbox[square.index()] = None;
        self.pieces[piece.kind().index()].clear(square);
        self.colors[piece.color().index()].clear(square);
        self.hash ^= PIECE_KEYS[piece.index()][square.index()];
        Some(piece)
    }

    fn xor_ep_hash(&mut self) {
        if let Some(square) = self.ep_square
            && self.has_legal_ep_capture()
        {
            self.hash ^= EP_FILE_KEYS[square.file() as usize];
        }
    }

    /// FIDE repetition identity includes EP only when a legal capture exists.
    /// The simulation deliberately avoids make_pseudo_move: hashing that path
    /// would recurse back into this check. King safety does not inspect hash.
    fn has_legal_ep_capture(&self) -> bool {
        let Some(to) = self.ep_square else {
            return false;
        };
        if self.piece_on(to).is_some() {
            return false;
        }
        let us = self.side_to_move;
        let enemy = us.opposite();
        let forward = if us == Color::White { 1 } else { -1 };
        for file_delta in [-1, 1] {
            let Some(from) = to.offset(file_delta, -forward) else {
                continue;
            };
            if self.piece_on(from) != Some(Piece::new(us, PieceKind::Pawn)) {
                continue;
            }
            let captured_square = Square::from_coords(to.file(), from.rank());
            if self.piece_on(captured_square) != Some(Piece::new(enemy, PieceKind::Pawn)) {
                continue;
            }

            let mut next = *self;
            let _ = next.remove_piece(from);
            let _ = next.remove_piece(captured_square);
            next.put_piece(to, Piece::new(us, PieceKind::Pawn));
            if !next.in_check(us) {
                return true;
            }
        }
        false
    }

    fn xor_castling_hash(&mut self) {
        self.hash ^= CASTLING_KEYS[self.castling_rights as usize];
    }

    /// Make a legal move on a copied board. Debug builds verify king safety.
    pub fn make_move(&self, mv: Move) -> Self {
        let moving_side = self.side_to_move;
        let next = self.make_pseudo_move(mv);
        debug_assert!(
            !next.in_check(moving_side),
            "side that just moved left its king in check: {mv}"
        );
        next
    }

    /// Internal pseudo-move path. Movegen must filter the result with `in_check`.
    pub(crate) fn make_pseudo_move(&self, mv: Move) -> Self {
        let mut next = *self;
        next.make_pseudo_move_in_place(mv);
        next
    }

    fn make_pseudo_move_in_place(&mut self, mv: Move) {
        assert!(!mv.is_null(), "cannot make the null move");
        let moving_side = self.side_to_move;
        let from = mv.from();
        let to = mv.to();
        let moving = self
            .piece_on(from)
            .unwrap_or_else(|| panic!("no piece on moving square {from}"));
        debug_assert_eq!(moving.color(), moving_side);
        debug_assert!(
            self.piece_on(to)
                .is_none_or(|piece| piece.color() != moving_side)
        );
        debug_assert!(
            self.piece_on(to)
                .is_none_or(|piece| piece.kind() != PieceKind::King)
        );

        self.xor_ep_hash();
        self.ep_square = None;
        self.xor_castling_hash();
        self.remove_piece(from);

        if mv.is_en_passant() {
            let captured_square = Square::from_coords(to.file(), from.rank());
            let captured = self.remove_piece(captured_square);
            debug_assert_eq!(captured.map(Piece::kind), Some(PieceKind::Pawn));
        } else {
            self.remove_piece(to);
        }

        let placed = mv
            .promotion_kind()
            .map_or(moving, |kind| Piece::new(moving_side, kind));
        self.put_piece(to, placed);

        if mv.is_castle() {
            let (rook_file, rook_target_file) = if mv.flag() == flag::KING_CASTLE {
                (7, 5)
            } else {
                (0, 3)
            };
            let rook_from = Square::from_coords(rook_file, from.rank());
            let rook_to = Square::from_coords(rook_target_file, from.rank());
            let rook = self
                .remove_piece(rook_from)
                .expect("castling rook is missing");
            debug_assert_eq!(rook, Piece::new(moving_side, PieceKind::Rook));
            self.put_piece(rook_to, rook);
        }

        self.castling_rights &= CASTLING_MASK[from.index()] & CASTLING_MASK[to.index()];
        self.xor_castling_hash();
        if mv.is_double_pawn() {
            let ep_rank = (from.rank() + to.rank()) / 2;
            self.ep_square = Some(Square::from_coords(from.file(), ep_rank));
        }

        self.halfmove_clock = if moving.kind() == PieceKind::Pawn || mv.is_capture() {
            0
        } else {
            self.halfmove_clock.saturating_add(1)
        };
        if moving_side == Color::Black {
            self.fullmove_number = self.fullmove_number.saturating_add(1);
        }
        self.side_to_move = moving_side.opposite();
        self.hash ^= SIDE_KEY;
        self.xor_ep_hash();
        self.debug_assert_invariants();
    }

    #[cfg(debug_assertions)]
    pub fn debug_assert_invariants(&self) {
        let mut expected_pieces = [Bitboard::EMPTY; 6];
        let mut expected_colors = [Bitboard::EMPTY; 2];
        for square in Square::ALL {
            if let Some(piece) = self.piece_on(square) {
                expected_pieces[piece.kind().index()].set(square);
                expected_colors[piece.color().index()].set(square);
            }
        }
        assert_eq!(
            self.pieces, expected_pieces,
            "mailbox/piece bitboard mismatch"
        );
        assert_eq!(
            self.colors, expected_colors,
            "mailbox/color occupancy mismatch"
        );
        for first in 0..6 {
            for second in first + 1..6 {
                assert_eq!((self.pieces[first] & self.pieces[second]).0, 0);
            }
        }
        assert_eq!((self.colors[0] & self.colors[1]).0, 0);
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

    #[test]
    fn ep_hash_requires_a_legal_capture() {
        let no_capturer = Board::from_fen("4k3/8/8/8/P7/8/8/4K3 b - a3 0 1").unwrap();
        let no_ep = Board::from_fen("4k3/8/8/8/P7/8/8/4K3 b - - 0 1").unwrap();
        assert!(!no_capturer.has_legal_ep_capture());
        assert_eq!(no_capturer.ep_square, Some(Square::new(16)));
        assert_eq!(no_capturer.hash, no_ep.hash);

        let legal = Board::from_fen("4k3/8/8/8/Pp6/8/8/4K3 b - a3 0 1").unwrap();
        let legal_no_ep = Board::from_fen("4k3/8/8/8/Pp6/8/8/4K3 b - - 0 1").unwrap();
        assert!(legal.has_legal_ep_capture());
        assert_ne!(legal.hash, legal_no_ep.hash);
        assert_eq!(legal.hash, legal.compute_hash_from_scratch());
    }

    #[test]
    fn double_push_hashes_ep_only_when_the_capture_is_legal() {
        let double_push = Move::new(Square::A2, Square::A4, flag::DOUBLE_PAWN);
        let without_capturer = Board::from_fen("4k3/8/8/8/8/8/P7/4K3 w - - 0 1")
            .unwrap()
            .make_move(double_push);
        let no_ep = Board::from_fen("4k3/8/8/8/P7/8/8/4K3 b - - 0 1").unwrap();
        assert_eq!(without_capturer.ep_square, Some(Square::new(16)));
        assert_eq!(without_capturer.hash, no_ep.hash);
        assert_eq!(
            without_capturer.hash,
            without_capturer.compute_hash_from_scratch()
        );

        let with_capturer = Board::from_fen("4k3/8/8/8/1p6/8/P7/4K3 w - - 0 1")
            .unwrap()
            .make_move(double_push);
        let explicit = Board::from_fen("4k3/8/8/8/Pp6/8/8/4K3 b - a3 0 1").unwrap();
        let no_ep = Board::from_fen("4k3/8/8/8/Pp6/8/8/4K3 b - - 0 1").unwrap();
        assert!(with_capturer.has_legal_ep_capture());
        assert_eq!(with_capturer.hash, explicit.hash);
        assert_ne!(with_capturer.hash, no_ep.hash);
        assert_eq!(
            with_capturer.hash,
            with_capturer.compute_hash_from_scratch()
        );
    }

    #[test]
    fn incremental_double_push_ignores_a_horizontally_pinned_ep_capture() {
        let before = Board::from_fen("4k3/6p1/8/4KP1r/8/8/8/8 b - - 0 1").unwrap();
        let mv = crate::board::movegen::legal_moves(&before, crate::board::movegen::GenMode::All)
            .iter()
            .copied()
            .find(|mv| mv.to_string() == "g7g5")
            .unwrap();
        let after = before.make_move(mv);
        let no_ep = Board::from_fen("4k3/8/8/4KPpr/8/8/8/8 w - - 0 2").unwrap();
        assert_eq!(after.ep_square, Some(Square::new(46)));
        assert!(!after.has_legal_ep_capture());
        assert_eq!(after.hash, after.compute_hash_from_scratch());
        assert_eq!(after.hash, no_ep.hash);
    }

    #[test]
    fn horizontally_pinned_ep_capture_is_not_a_repetition_change() {
        let pinned = Board::from_fen("4k3/8/8/4KPpr/8/8/8/8 w - g6 0 1").unwrap();
        let no_ep = Board::from_fen("4k3/8/8/4KPpr/8/8/8/8 w - - 0 1").unwrap();
        assert!(!pinned.has_legal_ep_capture());
        assert_eq!(pinned.hash, no_ep.hash);
        assert!(
            crate::board::movegen::legal_moves(&pinned, crate::board::movegen::GenMode::Captures)
                .iter()
                .all(|mv| !mv.is_en_passant())
        );
    }
}

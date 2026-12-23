use std::fmt;

use super::{PieceKind, Square};

pub mod flag {
    pub const QUIET: u8 = 0;
    pub const DOUBLE_PAWN: u8 = 1;
    pub const KING_CASTLE: u8 = 2;
    pub const QUEEN_CASTLE: u8 = 3;
    pub const CAPTURE: u8 = 4;
    pub const EN_PASSANT: u8 = 5;
    pub const PROMOTION_KNIGHT: u8 = 8;
    pub const PROMOTION_BISHOP: u8 = 9;
    pub const PROMOTION_ROOK: u8 = 10;
    pub const PROMOTION_QUEEN: u8 = 11;
    pub const CAPTURE_PROMOTION_KNIGHT: u8 = 12;
    pub const CAPTURE_PROMOTION_BISHOP: u8 = 13;
    pub const CAPTURE_PROMOTION_ROOK: u8 = 14;
    pub const CAPTURE_PROMOTION_QUEEN: u8 = 15;
}

/// Packed move: from bits 0..5, to bits 6..11, flag bits 12..15.
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct Move(pub u16);

impl Move {
    pub const NULL: Self = Self(0);

    pub const fn new(from: Square, to: Square, move_flag: u8) -> Self {
        assert!(move_flag < 16, "move flag must fit in four bits");
        Self((from.0 as u16) | ((to.0 as u16) << 6) | ((move_flag as u16) << 12))
    }

    pub const fn from(self) -> Square {
        Square((self.0 & 0x3f) as u8)
    }

    pub const fn to(self) -> Square {
        Square(((self.0 >> 6) & 0x3f) as u8)
    }

    pub const fn flag(self) -> u8 {
        (self.0 >> 12) as u8
    }

    pub const fn is_null(self) -> bool {
        self.0 == 0
    }

    pub const fn is_capture(self) -> bool {
        self.flag() & 0b0100 != 0
    }

    pub const fn is_promotion(self) -> bool {
        self.flag() & 0b1000 != 0
    }

    pub const fn is_en_passant(self) -> bool {
        self.flag() == flag::EN_PASSANT
    }

    pub const fn is_double_pawn(self) -> bool {
        self.flag() == flag::DOUBLE_PAWN
    }

    pub const fn is_castle(self) -> bool {
        matches!(self.flag(), flag::KING_CASTLE | flag::QUEEN_CASTLE)
    }

    pub const fn promotion_kind(self) -> Option<PieceKind> {
        match self.flag() {
            flag::PROMOTION_KNIGHT | flag::CAPTURE_PROMOTION_KNIGHT => Some(PieceKind::Knight),
            flag::PROMOTION_BISHOP | flag::CAPTURE_PROMOTION_BISHOP => Some(PieceKind::Bishop),
            flag::PROMOTION_ROOK | flag::CAPTURE_PROMOTION_ROOK => Some(PieceKind::Rook),
            flag::PROMOTION_QUEEN | flag::CAPTURE_PROMOTION_QUEEN => Some(PieceKind::Queen),
            _ => None,
        }
    }
}

impl fmt::Debug for Move {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, formatter)
    }
}

impl fmt::Display for Move {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}{}", self.from(), self.to())?;
        if let Some(kind) = self.promotion_kind() {
            let promotion = match kind {
                PieceKind::Knight => 'n',
                PieceKind::Bishop => 'b',
                PieceKind::Rook => 'r',
                PieceKind::Queen => 'q',
                PieceKind::Pawn | PieceKind::King => return Err(fmt::Error),
            };
            write!(formatter, "{promotion}")?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub struct MoveList {
    moves: [Move; 256],
    len: usize,
}

impl MoveList {
    pub const fn new() -> Self {
        Self {
            moves: [Move::NULL; 256],
            len: 0,
        }
    }

    pub fn push(&mut self, mv: Move) {
        assert!(self.len < self.moves.len(), "move list capacity exceeded");
        self.moves[self.len] = mv;
        self.len += 1;
    }

    pub const fn len(&self) -> usize {
        self.len
    }

    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn iter(&self) -> std::slice::Iter<'_, Move> {
        self.as_slice().iter()
    }

    pub fn as_slice(&self) -> &[Move] {
        &self.moves[..self.len]
    }

    pub fn as_mut_slice(&mut self) -> &mut [Move] {
        &mut self.moves[..self.len]
    }
}

impl Default for MoveList {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for MoveList {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_list().entries(self.iter()).finish()
    }
}

impl PartialEq for MoveList {
    fn eq(&self, other: &Self) -> bool {
        self.as_slice() == other.as_slice()
    }
}

impl Eq for MoveList {}

impl<'a> IntoIterator for &'a MoveList {
    type Item = &'a Move;
    type IntoIter = std::slice::Iter<'a, Move>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_move_round_trip_and_flags() {
        let mv = Move::new(Square::E2, Square::E4, flag::DOUBLE_PAWN);
        assert_eq!(mv.0, 0x1000 | 12 | (28 << 6));
        assert_eq!(mv.from(), Square::E2);
        assert_eq!(mv.to(), Square::E4);
        assert!(mv.is_double_pawn());
        assert!(!mv.is_capture());
        assert_eq!(mv.to_string(), "e2e4");

        let promotion = Move::new(Square::A7, Square::B8, flag::CAPTURE_PROMOTION_QUEEN);
        assert!(promotion.is_capture());
        assert!(promotion.is_promotion());
        assert_eq!(promotion.promotion_kind(), Some(PieceKind::Queen));
        assert_eq!(promotion.to_string(), "a7b8q");
        assert_eq!(std::mem::size_of::<Move>(), 2);
    }

    #[test]
    fn move_list_is_fixed_capacity() {
        let mut list = MoveList::new();
        list.push(Move::new(Square::E2, Square::E4, flag::DOUBLE_PAWN));
        assert_eq!(list.len(), 1);
        assert_eq!(list.iter().count(), 1);
    }
}

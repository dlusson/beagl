use std::fmt;
use std::ops::{BitAnd, BitAndAssign, BitOr, BitOrAssign, BitXor, BitXorAssign, Not};

use super::Square;

#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Bitboard(pub u64);

impl Bitboard {
    pub const EMPTY: Self = Self(0);
    pub const FULL: Self = Self(u64::MAX);
    pub const FILE_A: Self = Self(0x0101_0101_0101_0101);
    pub const FILE_H: Self = Self(0x8080_8080_8080_8080);
    pub const RANK_1: Self = Self(0xff);
    pub const RANK_8: Self = Self(0xff00_0000_0000_0000);

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub const fn contains(self, square: Square) -> bool {
        self.0 & square.to_bb().0 != 0
    }

    pub fn set(&mut self, square: Square) {
        self.0 |= square.to_bb().0;
    }

    pub fn clear(&mut self, square: Square) {
        self.0 &= !square.to_bb().0;
    }

    pub const fn count(self) -> u32 {
        self.0.count_ones()
    }

    pub fn pop_lsb(&mut self) -> Square {
        assert!(!Self::is_empty(*self), "cannot pop an empty bitboard");
        let square = Square::new(self.0.trailing_zeros() as u8);
        self.0 &= self.0 - 1;
        square
    }

    pub const fn iter(self) -> Self {
        self
    }
}

impl Iterator for Bitboard {
    type Item = Square;

    fn next(&mut self) -> Option<Self::Item> {
        if Self::is_empty(*self) {
            None
        } else {
            Some(self.pop_lsb())
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let count = self.count() as usize;
        (count, Some(count))
    }
}

impl ExactSizeIterator for Bitboard {}

impl fmt::Debug for Bitboard {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "Bitboard({:#018x})", self.0)
    }
}

impl BitOr for Bitboard {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

impl BitAnd for Bitboard {
    type Output = Self;
    fn bitand(self, rhs: Self) -> Self {
        Self(self.0 & rhs.0)
    }
}

impl BitXor for Bitboard {
    type Output = Self;
    fn bitxor(self, rhs: Self) -> Self {
        Self(self.0 ^ rhs.0)
    }
}

impl Not for Bitboard {
    type Output = Self;
    fn not(self) -> Self {
        Self(!self.0)
    }
}

impl BitOrAssign for Bitboard {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

impl BitAndAssign for Bitboard {
    fn bitand_assign(&mut self, rhs: Self) {
        self.0 &= rhs.0;
    }
}

impl BitXorAssign for Bitboard {
    fn bitxor_assign(&mut self, rhs: Self) {
        self.0 ^= rhs.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iteration_is_lsb_order_and_destructive() {
        let mut board = Square::A1.to_bb() | Square::E4.to_bb() | Square::H8.to_bb();
        assert_eq!(board.count(), 3);
        assert_eq!(
            board.by_ref().collect::<Vec<_>>(),
            vec![Square::A1, Square::E4, Square::H8]
        );
        assert!(board.is_empty());
        assert_eq!(board.next(), None);
    }
}

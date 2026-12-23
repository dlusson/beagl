use std::fmt;

use super::Bitboard;

/// Little-endian rank-file square: A1 = 0 through H8 = 63.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Square(pub u8);

impl Square {
    pub const A1: Self = Self(0);
    pub const B1: Self = Self(1);
    pub const C1: Self = Self(2);
    pub const D1: Self = Self(3);
    pub const E1: Self = Self(4);
    pub const F1: Self = Self(5);
    pub const G1: Self = Self(6);
    pub const H1: Self = Self(7);
    pub const A2: Self = Self(8);
    pub const E2: Self = Self(12);
    pub const A3: Self = Self(16);
    pub const D3: Self = Self(19);
    pub const E3: Self = Self(20);
    pub const A4: Self = Self(24);
    pub const D4: Self = Self(27);
    pub const E4: Self = Self(28);
    pub const A5: Self = Self(32);
    pub const D5: Self = Self(35);
    pub const E5: Self = Self(36);
    pub const A6: Self = Self(40);
    pub const D6: Self = Self(43);
    pub const E6: Self = Self(44);
    pub const A7: Self = Self(48);
    pub const E7: Self = Self(52);
    pub const A8: Self = Self(56);
    pub const B8: Self = Self(57);
    pub const E8: Self = Self(60);
    pub const H8: Self = Self(63);

    pub const ALL: [Self; 64] = {
        let mut squares = [Self(0); 64];
        let mut index = 0;
        while index < 64 {
            squares[index] = Self(index as u8);
            index += 1;
        }
        squares
    };

    pub const fn new(index: u8) -> Self {
        assert!(index < 64, "square index must be below 64");
        Self(index)
    }

    pub const fn from_coords(file: u8, rank: u8) -> Self {
        assert!(file < 8 && rank < 8, "invalid square coordinates");
        Self(rank * 8 + file)
    }

    pub const fn index(self) -> usize {
        self.0 as usize
    }

    pub const fn rank(self) -> u8 {
        self.0 >> 3
    }

    pub const fn file(self) -> u8 {
        self.0 & 7
    }

    pub const fn flip_rank(self) -> Self {
        Self(self.0 ^ 56)
    }

    pub const fn to_bb(self) -> Bitboard {
        Bitboard(1_u64 << self.0)
    }

    pub const fn offset(self, file_delta: i8, rank_delta: i8) -> Option<Self> {
        let file = self.file() as i16 + file_delta as i16;
        let rank = self.rank() as i16 + rank_delta as i16;
        if file < 0 || file >= 8 || rank < 0 || rank >= 8 {
            None
        } else {
            Some(Self((rank * 8 + file) as u8))
        }
    }
}

impl fmt::Display for Square {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let file = (b'a' + self.file()) as char;
        let rank = (b'1' + self.rank()) as char;
        write!(formatter, "{file}{rank}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lerf_mapping_and_offsets_are_exact() {
        assert_eq!(Square::A1.index(), 0);
        assert_eq!(Square::H8.index(), 63);
        assert_eq!(Square::from_coords(4, 3), Square::E4);
        assert_eq!(Square::E4.file(), 4);
        assert_eq!(Square::E4.rank(), 3);
        assert_eq!(Square::E4.flip_rank(), Square::E5);
        assert_eq!(Square::A1.offset(-1, 0), None);
        assert_eq!(Square::E4.offset(-1, 1), Some(Square::D5));
        assert_eq!(Square::E4.to_bb().0, 1_u64 << 28);
    }
}

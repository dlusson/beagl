use crate::types::{Bitboard, Color, Square};

use super::magics::{BISHOP_MAGICS, Magic, ROOK_MAGICS};

const ROOK_DIRECTIONS: [(i8, i8); 4] = [(1, 0), (-1, 0), (0, 1), (0, -1)];
const BISHOP_DIRECTIONS: [(i8, i8); 4] = [(1, 1), (1, -1), (-1, 1), (-1, -1)];
const KNIGHT_DELTAS: [(i8, i8); 8] = [
    (1, 2),
    (2, 1),
    (2, -1),
    (1, -2),
    (-1, -2),
    (-2, -1),
    (-2, 1),
    (-1, 2),
];
const KING_DELTAS: [(i8, i8); 8] = [
    (1, 0),
    (1, 1),
    (0, 1),
    (-1, 1),
    (-1, 0),
    (-1, -1),
    (0, -1),
    (1, -1),
];

const fn leaper_attacks(square: Square, deltas: &[(i8, i8)]) -> Bitboard {
    let mut attacks = Bitboard::EMPTY;
    let mut index = 0;
    while index < deltas.len() {
        let (file, rank) = deltas[index];
        if let Some(target) = square.offset(file, rank) {
            attacks = Bitboard(attacks.0 | target.to_bb().0);
        }
        index += 1;
    }
    attacks
}

const fn build_leapers(deltas: &[(i8, i8)]) -> [Bitboard; 64] {
    let mut tables = [Bitboard::EMPTY; 64];
    let mut square = 0;
    while square < 64 {
        tables[square] = leaper_attacks(Square(square as u8), deltas);
        square += 1;
    }
    tables
}

const fn build_pawns() -> [[Bitboard; 64]; 2] {
    let mut tables = [[Bitboard::EMPTY; 64]; 2];
    let mut index = 0;
    while index < 64 {
        let square = Square(index as u8);
        tables[0][square.index()] = leaper_attacks(square, &[(-1, 1), (1, 1)]);
        tables[1][square.index()] = leaper_attacks(square, &[(-1, -1), (1, -1)]);
        index += 1;
    }
    tables
}

const fn slow_slider(square: Square, occupied: Bitboard, directions: &[(i8, i8); 4]) -> Bitboard {
    let mut attacks = Bitboard::EMPTY;
    let mut direction = 0;
    while direction < 4 {
        let (file, rank) = directions[direction];
        let mut current = square;
        while let Some(target) = current.offset(file, rank) {
            attacks = Bitboard(attacks.0 | target.to_bb().0);
            if occupied.contains(target) {
                break;
            }
            current = target;
        }
        direction += 1;
    }
    attacks
}

const fn magic_index(magic: &Magic, occupied: Bitboard) -> usize {
    (((occupied.0 & magic.mask.0).wrapping_mul(magic.magic)) >> magic.shift) as usize
}

const fn build_square_table<const N: usize>(
    magics: &[Magic; 64],
    square: usize,
    directions: &[(i8, i8); 4],
) -> [Bitboard; N] {
    let magic = &magics[square];
    let mut table = [Bitboard::EMPTY; N];
    let mut subset = Bitboard::EMPTY;
    loop {
        let index = magic_index(magic, subset);
        table[index] = slow_slider(Square(square as u8), subset, directions);
        subset = Bitboard(subset.0.wrapping_sub(magic.mask.0) & magic.mask.0);
        if subset.0 == 0 {
            break;
        }
    }
    table
}

static PAWN_ATTACKS: [[Bitboard; 64]; 2] = build_pawns();
static KNIGHT_ATTACKS: [Bitboard; 64] = build_leapers(&KNIGHT_DELTAS);
static KING_ATTACKS: [Bitboard; 64] = build_leapers(&KING_DELTAS);

macro_rules! define_slider_tables {
    ($tables:ident, $magics:ident, $directions:ident; $($name:ident => $square:expr => $size:expr),+ $(,)?) => {
        $(
            static $name: [Bitboard; $size] =
                build_square_table(&$magics, $square, &$directions);
        )+
        static $tables: [&[Bitboard]; 64] = [$(&$name),+];
    };
}

define_slider_tables!(ROOK_TABLES, ROOK_MAGICS, ROOK_DIRECTIONS;
    R0 => 0 => 4096,
    R1 => 1 => 2048,
    R2 => 2 => 2048,
    R3 => 3 => 2048,
    R4 => 4 => 2048,
    R5 => 5 => 2048,
    R6 => 6 => 2048,
    R7 => 7 => 4096,
    R8 => 8 => 2048,
    R9 => 9 => 1024,
    R10 => 10 => 1024,
    R11 => 11 => 1024,
    R12 => 12 => 1024,
    R13 => 13 => 1024,
    R14 => 14 => 1024,
    R15 => 15 => 2048,
    R16 => 16 => 2048,
    R17 => 17 => 1024,
    R18 => 18 => 1024,
    R19 => 19 => 1024,
    R20 => 20 => 1024,
    R21 => 21 => 1024,
    R22 => 22 => 1024,
    R23 => 23 => 2048,
    R24 => 24 => 2048,
    R25 => 25 => 1024,
    R26 => 26 => 1024,
    R27 => 27 => 1024,
    R28 => 28 => 1024,
    R29 => 29 => 1024,
    R30 => 30 => 1024,
    R31 => 31 => 2048,
    R32 => 32 => 2048,
    R33 => 33 => 1024,
    R34 => 34 => 1024,
    R35 => 35 => 1024,
    R36 => 36 => 1024,
    R37 => 37 => 1024,
    R38 => 38 => 1024,
    R39 => 39 => 2048,
    R40 => 40 => 2048,
    R41 => 41 => 1024,
    R42 => 42 => 1024,
    R43 => 43 => 1024,
    R44 => 44 => 1024,
    R45 => 45 => 1024,
    R46 => 46 => 1024,
    R47 => 47 => 2048,
    R48 => 48 => 2048,
    R49 => 49 => 1024,
    R50 => 50 => 1024,
    R51 => 51 => 1024,
    R52 => 52 => 1024,
    R53 => 53 => 1024,
    R54 => 54 => 1024,
    R55 => 55 => 2048,
    R56 => 56 => 4096,
    R57 => 57 => 2048,
    R58 => 58 => 2048,
    R59 => 59 => 2048,
    R60 => 60 => 2048,
    R61 => 61 => 2048,
    R62 => 62 => 2048,
    R63 => 63 => 4096
);

define_slider_tables!(BISHOP_TABLES, BISHOP_MAGICS, BISHOP_DIRECTIONS;
    B0 => 0 => 64,
    B1 => 1 => 32,
    B2 => 2 => 32,
    B3 => 3 => 32,
    B4 => 4 => 32,
    B5 => 5 => 32,
    B6 => 6 => 32,
    B7 => 7 => 64,
    B8 => 8 => 32,
    B9 => 9 => 32,
    B10 => 10 => 32,
    B11 => 11 => 32,
    B12 => 12 => 32,
    B13 => 13 => 32,
    B14 => 14 => 32,
    B15 => 15 => 32,
    B16 => 16 => 32,
    B17 => 17 => 32,
    B18 => 18 => 128,
    B19 => 19 => 128,
    B20 => 20 => 128,
    B21 => 21 => 128,
    B22 => 22 => 32,
    B23 => 23 => 32,
    B24 => 24 => 32,
    B25 => 25 => 32,
    B26 => 26 => 128,
    B27 => 27 => 512,
    B28 => 28 => 512,
    B29 => 29 => 128,
    B30 => 30 => 32,
    B31 => 31 => 32,
    B32 => 32 => 32,
    B33 => 33 => 32,
    B34 => 34 => 128,
    B35 => 35 => 512,
    B36 => 36 => 512,
    B37 => 37 => 128,
    B38 => 38 => 32,
    B39 => 39 => 32,
    B40 => 40 => 32,
    B41 => 41 => 32,
    B42 => 42 => 128,
    B43 => 43 => 128,
    B44 => 44 => 128,
    B45 => 45 => 128,
    B46 => 46 => 32,
    B47 => 47 => 32,
    B48 => 48 => 32,
    B49 => 49 => 32,
    B50 => 50 => 32,
    B51 => 51 => 32,
    B52 => 52 => 32,
    B53 => 53 => 32,
    B54 => 54 => 32,
    B55 => 55 => 32,
    B56 => 56 => 64,
    B57 => 57 => 32,
    B58 => 58 => 32,
    B59 => 59 => 32,
    B60 => 60 => 32,
    B61 => 61 => 32,
    B62 => 62 => 32,
    B63 => 63 => 64
);

#[inline(always)]
pub fn pawn_attacks(color: Color, square: Square) -> Bitboard {
    PAWN_ATTACKS[color.index()][square.index()]
}

#[inline(always)]
pub fn knight_attacks(square: Square) -> Bitboard {
    KNIGHT_ATTACKS[square.index()]
}

#[inline(always)]
pub fn king_attacks(square: Square) -> Bitboard {
    KING_ATTACKS[square.index()]
}

#[inline(always)]
pub fn rook_attacks(square: Square, occupied: Bitboard) -> Bitboard {
    let magic = &ROOK_MAGICS[square.index()];
    ROOK_TABLES[square.index()][magic_index(magic, occupied)]
}

#[inline(always)]
pub fn bishop_attacks(square: Square, occupied: Bitboard) -> Bitboard {
    let magic = &BISHOP_MAGICS[square.index()];
    BISHOP_TABLES[square.index()][magic_index(magic, occupied)]
}

#[inline(always)]
pub fn queen_attacks(square: Square, occupied: Bitboard) -> Bitboard {
    rook_attacks(square, occupied) | bishop_attacks(square, occupied)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn verify_slider(
        magics: &[Magic; 64],
        directions: &[(i8, i8); 4],
        lookup: fn(Square, Bitboard) -> Bitboard,
    ) {
        for square in Square::ALL {
            let mask = magics[square.index()].mask;
            let mut subset = Bitboard::EMPTY;
            loop {
                let outside = Bitboard(0x9e37_79b9_7f4a_7c15) & !mask;
                for occupied in [subset, subset | outside] {
                    assert_eq!(
                        lookup(square, occupied),
                        slow_slider(square, occupied, directions),
                        "slider mismatch at {square}, occupancy {occupied:?}"
                    );
                }
                subset = Bitboard(subset.0.wrapping_sub(mask.0) & mask.0);
                if subset.0 == 0 {
                    break;
                }
            }
        }
    }

    #[test]
    fn every_magic_rook_lookup_matches_ray_tracing() {
        verify_slider(&ROOK_MAGICS, &ROOK_DIRECTIONS, rook_attacks);
    }

    #[test]
    fn every_magic_bishop_lookup_matches_ray_tracing() {
        verify_slider(&BISHOP_MAGICS, &BISHOP_DIRECTIONS, bishop_attacks);
    }

    #[test]
    fn leapers_respect_board_edges_and_pawn_color() {
        assert_eq!(knight_attacks(Square::A1).count(), 2);
        assert_eq!(knight_attacks(Square::E4).count(), 8);
        assert_eq!(king_attacks(Square::A1).count(), 3);
        assert_eq!(king_attacks(Square::E4).count(), 8);
        assert_eq!(pawn_attacks(Color::White, Square::E2).count(), 2);
        assert!(pawn_attacks(Color::White, Square::E2).contains(Square::D3));
        assert!(pawn_attacks(Color::Black, Square::E7).contains(Square::D6));
        assert_eq!(pawn_attacks(Color::White, Square::A1).count(), 1);
    }
}

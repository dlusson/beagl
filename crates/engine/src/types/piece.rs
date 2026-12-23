#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Color {
    White = 0,
    Black = 1,
}

impl Color {
    pub const ALL: [Self; 2] = [Self::White, Self::Black];

    pub const fn opposite(self) -> Self {
        match self {
            Self::White => Self::Black,
            Self::Black => Self::White,
        }
    }

    pub const fn index(self) -> usize {
        self as usize
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum PieceKind {
    Pawn = 0,
    Knight = 1,
    Bishop = 2,
    Rook = 3,
    Queen = 4,
    King = 5,
}

impl PieceKind {
    pub const ALL: [Self; 6] = [
        Self::Pawn,
        Self::Knight,
        Self::Bishop,
        Self::Rook,
        Self::Queen,
        Self::King,
    ];

    pub const fn index(self) -> usize {
        self as usize
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Piece {
    WhitePawn = 0,
    WhiteKnight = 1,
    WhiteBishop = 2,
    WhiteRook = 3,
    WhiteQueen = 4,
    WhiteKing = 5,
    BlackPawn = 6,
    BlackKnight = 7,
    BlackBishop = 8,
    BlackRook = 9,
    BlackQueen = 10,
    BlackKing = 11,
}

impl Piece {
    pub const fn new(color: Color, kind: PieceKind) -> Self {
        match (color, kind) {
            (Color::White, PieceKind::Pawn) => Self::WhitePawn,
            (Color::White, PieceKind::Knight) => Self::WhiteKnight,
            (Color::White, PieceKind::Bishop) => Self::WhiteBishop,
            (Color::White, PieceKind::Rook) => Self::WhiteRook,
            (Color::White, PieceKind::Queen) => Self::WhiteQueen,
            (Color::White, PieceKind::King) => Self::WhiteKing,
            (Color::Black, PieceKind::Pawn) => Self::BlackPawn,
            (Color::Black, PieceKind::Knight) => Self::BlackKnight,
            (Color::Black, PieceKind::Bishop) => Self::BlackBishop,
            (Color::Black, PieceKind::Rook) => Self::BlackRook,
            (Color::Black, PieceKind::Queen) => Self::BlackQueen,
            (Color::Black, PieceKind::King) => Self::BlackKing,
        }
    }

    pub const fn color(self) -> Color {
        match self {
            Self::WhitePawn
            | Self::WhiteKnight
            | Self::WhiteBishop
            | Self::WhiteRook
            | Self::WhiteQueen
            | Self::WhiteKing => Color::White,
            Self::BlackPawn
            | Self::BlackKnight
            | Self::BlackBishop
            | Self::BlackRook
            | Self::BlackQueen
            | Self::BlackKing => Color::Black,
        }
    }

    pub const fn kind(self) -> PieceKind {
        match self {
            Self::WhitePawn | Self::BlackPawn => PieceKind::Pawn,
            Self::WhiteKnight | Self::BlackKnight => PieceKind::Knight,
            Self::WhiteBishop | Self::BlackBishop => PieceKind::Bishop,
            Self::WhiteRook | Self::BlackRook => PieceKind::Rook,
            Self::WhiteQueen | Self::BlackQueen => PieceKind::Queen,
            Self::WhiteKing | Self::BlackKing => PieceKind::King,
        }
    }

    pub const fn index(self) -> usize {
        self as usize
    }

    pub const fn from_fen_char(character: u8) -> Option<Self> {
        match character {
            b'P' => Some(Self::WhitePawn),
            b'N' => Some(Self::WhiteKnight),
            b'B' => Some(Self::WhiteBishop),
            b'R' => Some(Self::WhiteRook),
            b'Q' => Some(Self::WhiteQueen),
            b'K' => Some(Self::WhiteKing),
            b'p' => Some(Self::BlackPawn),
            b'n' => Some(Self::BlackKnight),
            b'b' => Some(Self::BlackBishop),
            b'r' => Some(Self::BlackRook),
            b'q' => Some(Self::BlackQueen),
            b'k' => Some(Self::BlackKing),
            _ => None,
        }
    }

    pub const fn to_fen_char(self) -> u8 {
        match self {
            Self::WhitePawn => b'P',
            Self::WhiteKnight => b'N',
            Self::WhiteBishop => b'B',
            Self::WhiteRook => b'R',
            Self::WhiteQueen => b'Q',
            Self::WhiteKing => b'K',
            Self::BlackPawn => b'p',
            Self::BlackKnight => b'n',
            Self::BlackBishop => b'b',
            Self::BlackRook => b'r',
            Self::BlackQueen => b'q',
            Self::BlackKing => b'k',
        }
    }
}

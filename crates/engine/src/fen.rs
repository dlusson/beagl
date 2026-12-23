use std::fmt::Write as _;

use crate::board::Board;
use crate::board::castling::{BLACK_KING, BLACK_QUEEN, WHITE_KING, WHITE_QUEEN};
use crate::types::{Color, Piece, PieceKind, Square};

pub const START_FEN: &str = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";

impl Board {
    pub fn from_fen(fen: &str) -> Result<Self, String> {
        let mut fields = fen.split_whitespace();
        let placement = fields.next().ok_or("missing piece placement")?;
        let side = fields.next().ok_or("missing side to move")?;
        let castling = fields.next().ok_or("missing castling rights")?;
        let ep = fields.next().ok_or("missing en-passant square")?;
        let halfmove = fields.next().ok_or("missing halfmove clock")?;
        let fullmove = fields.next().ok_or("missing fullmove number")?;
        if fields.next().is_some() {
            return Err("too many FEN fields".to_owned());
        }

        let mut board = Board::empty();
        let mut ranks = placement.split('/');
        for rank_index in (0..8).rev() {
            let rank = ranks.next().ok_or("piece placement needs eight ranks")?;
            let mut file = 0_u8;
            for character in rank.bytes() {
                if character.is_ascii_digit() {
                    let empty = character - b'0';
                    if !(1..=8).contains(&empty) {
                        return Err(format!("invalid empty-square count {empty}"));
                    }
                    file = file.checked_add(empty).ok_or("rank overflow")?;
                } else {
                    if file >= 8 {
                        return Err("too many squares in rank".to_owned());
                    }
                    let piece = Piece::from_fen_char(character)
                        .ok_or_else(|| format!("invalid piece character {}", character as char))?;
                    board.put_piece(Square::from_coords(file, rank_index), piece);
                    file += 1;
                }
                if file > 8 {
                    return Err("too many squares in rank".to_owned());
                }
            }
            if file != 8 {
                return Err("rank does not contain eight squares".to_owned());
            }
        }
        if ranks.next().is_some() {
            return Err("piece placement has too many ranks".to_owned());
        }

        board.side_to_move = match side {
            "w" => Color::White,
            "b" => Color::Black,
            _ => return Err("side to move must be w or b".to_owned()),
        };
        if castling != "-" {
            for character in castling.bytes() {
                board.castling_rights |= match character {
                    b'K' => WHITE_KING,
                    b'Q' => WHITE_QUEEN,
                    b'k' => BLACK_KING,
                    b'q' => BLACK_QUEEN,
                    _ => return Err("invalid castling rights".to_owned()),
                };
            }
        }
        if ep != "-" {
            let square = parse_square(ep)?;
            let expected_rank = match board.side_to_move {
                Color::White => 5,
                Color::Black => 2,
            };
            if square.rank() != expected_rank {
                return Err("en-passant square is on the wrong rank".to_owned());
            }
            board.ep_square = Some(square);
        }
        board.halfmove_clock = halfmove
            .parse()
            .map_err(|_| "invalid halfmove clock".to_owned())?;
        board.fullmove_number = fullmove
            .parse()
            .map_err(|_| "invalid fullmove number".to_owned())?;
        if board.fullmove_number == 0 {
            return Err("fullmove number must be positive".to_owned());
        }
        for color in Color::ALL {
            let kings = board.pieces[PieceKind::King.index()] & board.colors[color.index()];
            if kings.count() != 1 {
                return Err(format!("{color:?} must have exactly one king"));
            }
        }
        board.hash = board.compute_hash_from_scratch();
        board.debug_assert_invariants();
        Ok(board)
    }

    pub fn to_fen(&self) -> String {
        let mut fen = String::new();
        for rank_index in (0..8).rev() {
            let mut empty = 0_u8;
            for file in 0..8 {
                let square = Square::from_coords(file, rank_index);
                if let Some(piece) = self.piece_on(square) {
                    if empty != 0 {
                        write!(fen, "{empty}").expect("writing to String cannot fail");
                        empty = 0;
                    }
                    fen.push(piece.to_fen_char() as char);
                } else {
                    empty += 1;
                }
            }
            if empty != 0 {
                write!(fen, "{empty}").expect("writing to String cannot fail");
            }
            if rank_index != 0 {
                fen.push('/');
            }
        }
        fen.push_str(if self.side_to_move == Color::White {
            " w "
        } else {
            " b "
        });
        let mut rights = String::new();
        for (mask, character) in [
            (WHITE_KING, 'K'),
            (WHITE_QUEEN, 'Q'),
            (BLACK_KING, 'k'),
            (BLACK_QUEEN, 'q'),
        ] {
            if self.castling_rights & mask != 0 {
                rights.push(character);
            }
        }
        if rights.is_empty() {
            fen.push('-');
        } else {
            fen.push_str(&rights);
        }
        fen.push(' ');
        if let Some(square) = self.ep_square {
            write!(fen, "{square}").expect("writing to String cannot fail");
        } else {
            fen.push('-');
        }
        write!(fen, " {} {}", self.halfmove_clock, self.fullmove_number)
            .expect("writing to String cannot fail");
        fen
    }
}

fn parse_square(text: &str) -> Result<Square, String> {
    let bytes = text.as_bytes();
    if bytes.len() != 2 || !(b'a'..=b'h').contains(&bytes[0]) || !(b'1'..=b'8').contains(&bytes[1])
    {
        return Err(format!("invalid square {text}"));
    }
    Ok(Square::from_coords(bytes[0] - b'a', bytes[1] - b'1'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startpos_fen_round_trip() {
        let board = Board::from_fen(START_FEN).unwrap();
        assert_eq!(board.to_fen(), START_FEN);
        assert_eq!(Board::from_fen(&board.to_fen()).unwrap(), board);
    }

    #[test]
    fn all_fields_round_trip() {
        let fen = "r3k2r/Pppp1ppp/1b3nbN/nP6/BBP1P3/q4N2/Pp1P2PP/R2Q1RK1 w kq - 17 42";
        let board = Board::from_fen(fen).unwrap();
        assert_eq!(board.to_fen(), fen);
        assert_eq!(board.halfmove_clock, 17);
        assert_eq!(board.fullmove_number, 42);
    }

    #[test]
    fn malformed_fens_are_rejected() {
        assert!(Board::from_fen("8/8/8/8/8/8/8/8 w - - 0 1").is_err());
        assert!(Board::from_fen("8/8/8/8/8/8/8/K6K w - - 0 1").is_err());
        assert!(Board::from_fen("K6k/8/8/8/8/8/8/8 x - - 0 1").is_err());
        assert!(Board::from_fen("K6k/8/8/8/8/8/8/8 w - e4 0 1").is_err());
    }
}

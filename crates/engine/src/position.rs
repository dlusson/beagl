use crate::board::Board;
use crate::board::movegen::{GenMode, legal_moves};

/// Cold-path UCI position and reversible-game history.
#[derive(Clone, Debug)]
pub struct Position {
    board: Board,
    history: Vec<u64>,
}

impl Position {
    pub fn startpos() -> Self {
        let board = Board::startpos();
        Self {
            history: vec![board.hash],
            board,
        }
    }

    pub fn from_uci(line: &str) -> Result<Self, String> {
        let mut tokens = line.split_whitespace();
        if tokens.next() != Some("position") {
            return Err("expected 'position'".to_owned());
        }
        let (mut board, moves) = match tokens.next() {
            Some("startpos") => (Board::startpos(), tokens.next()),
            Some("fen") => {
                let mut fen = String::new();
                for _ in 0..6 {
                    let field = tokens.next().ok_or("FEN needs six fields")?;
                    if !fen.is_empty() {
                        fen.push(' ');
                    }
                    fen.push_str(field);
                }
                (Board::from_fen(&fen)?, tokens.next())
            }
            Some(other) => return Err(format!("unknown position kind {other}")),
            None => return Err("missing position kind".to_owned()),
        };
        let mut history = vec![board.hash];
        if let Some(moves) = moves {
            if moves != "moves" {
                return Err(format!("expected 'moves', found {moves}"));
            }
            for uci in tokens {
                let mv = legal_moves(&board, GenMode::All)
                    .iter()
                    .copied()
                    .find(|mv| mv.to_string() == uci)
                    .ok_or_else(|| format!("illegal move {uci} in {}", board.to_fen()))?;
                board = board.make_move(mv);
                history.push(board.hash);
            }
        }
        Ok(Self { board, history })
    }

    pub const fn board(&self) -> Board {
        self.board
    }

    pub fn history(&self) -> &[u64] {
        &self.history
    }
}

impl Default for Position {
    fn default() -> Self {
        Self::startpos()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_startpos_and_move_history() {
        let position = Position::from_uci("position startpos moves e2e4 e7e5").unwrap();
        assert_eq!(position.history().len(), 3);
        assert_eq!(
            position.board().to_fen(),
            "rnbqkbnr/pppp1ppp/8/4p3/4P3/8/PPPP1PPP/RNBQKBNR w KQkq e6 0 2"
        );
    }

    #[test]
    fn parses_fen_and_rejects_illegal_moves() {
        let position = Position::from_uci(
            "position fen rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1 moves g1f3",
        )
        .unwrap();
        assert_eq!(position.history().len(), 2);
        assert!(Position::from_uci("position startpos moves e2e5").is_err());
        assert!(Position::from_uci("position fen invalid").is_err());
    }
}

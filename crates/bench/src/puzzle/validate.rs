//! Returned-move validation with shakmaty, performed in the exact current
//! position BEFORE any expected-move or alternate-mate scoring.
//!
//! Malformed, illegal (including wrong-side and null `0000`) returns are
//! structured errors that quarantine the engine; a legal but unexpected
//! move remains an ordinary miss and a legal alternate mate retains
//! credit (scoring lives in `run`).

use shakmaty::uci::UciMove;
use shakmaty::{Chess, Move};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReturnedMoveError {
    Malformed(String),
    Illegal(String),
}

impl std::fmt::Display for ReturnedMoveError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Malformed(message) | Self::Illegal(message) => write!(formatter, "{message}"),
        }
    }
}

/// Parses and validates one returned bestmove token against the current
/// position. `0000`/null, wrong-side, and otherwise illegal moves are
/// rejected here, before scoring.
pub fn validate_returned(best: &str, position: &Chess) -> Result<Move, ReturnedMoveError> {
    let parsed = UciMove::from_ascii(best.as_bytes()).map_err(|error| {
        ReturnedMoveError::Malformed(format!("malformed UCI move {best:?}: {error}"))
    })?;
    parsed.to_move(position).map_err(|error| {
        ReturnedMoveError::Illegal(format!(
            "illegal UCI move {best:?} in the current position: {error}"
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::puzzle::parse_position;

    fn start() -> Chess {
        parse_position("rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1").unwrap()
    }

    #[test]
    fn accepts_legal_moves_including_special_moves() {
        let position = start();
        assert!(validate_returned("e2e4", &position).is_ok());
        // Underpromotion is legal from the promotion rank.
        let promo = parse_position("8/4P3/8/8/8/8/8/K6k w - - 0 1").unwrap();
        assert!(validate_returned("e7e8q", &promo).is_ok());
        assert!(validate_returned("e7e8n", &promo).is_ok());
        // Castling is legal when rights and squares allow it.
        let castle = parse_position("r3k2r/8/8/8/8/8/8/R3K2R w KQkq - 0 1").unwrap();
        assert!(validate_returned("e1g1", &castle).is_ok());
        // En passant is legal in the exact EP position.
        let ep = parse_position("8/3p4/8/4P3/8/8/8/K6k b - - 0 1").unwrap();
        let ep = crate::puzzle::play_uci(ep, "d7d5").unwrap();
        assert!(validate_returned("e5d6", &ep).is_ok());
    }

    #[test]
    fn rejects_malformed_illegal_null_and_wrong_side() {
        let position = start();
        assert!(matches!(
            validate_returned("xyz", &position),
            Err(ReturnedMoveError::Malformed(_))
        ));
        assert!(matches!(
            validate_returned("e2e5", &position),
            Err(ReturnedMoveError::Illegal(_))
        ));
        assert!(matches!(
            validate_returned("0000", &position),
            Err(ReturnedMoveError::Illegal(_))
        ));
        // Wrong side to move: black move in a white-to-move position.
        assert!(matches!(
            validate_returned("e7e5", &position),
            Err(ReturnedMoveError::Illegal(_))
        ));
        assert!(matches!(
            validate_returned("", &position),
            Err(ReturnedMoveError::Malformed(_))
        ));
    }
}

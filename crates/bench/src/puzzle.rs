use std::error::Error;
use std::io;
use std::path::Path;

use csv::StringRecord;
use shakmaty::uci::UciMove;
use shakmaty::{CastlingMode, Chess, Position, fen::Fen};

use crate::error::{ErrorKind, ErrorStage, StructuredError};
use crate::uci::UciEngine;

pub const BRACKETS: [&str; 11] = [
    "1000-1199",
    "1200-1399",
    "1400-1599",
    "1600-1799",
    "1800-1999",
    "2000-2199",
    "2200-2399",
    "2400-2599",
    "2600-2799",
    "2800-2999",
    "3000+",
];

#[derive(Clone, Debug)]
pub struct Puzzle {
    pub id: String,
    pub fen: String,
    pub moves: Vec<String>,
    pub rating: u32,
    pub rating_deviation: u32,
    pub popularity: i32,
    pub themes: Vec<String>,
    pub raw: StringRecord,
}

impl Puzzle {
    pub fn from_record(record: &StringRecord) -> Result<Self, String> {
        let id = field(record, 0, "PuzzleId")?.to_owned();
        let fen = field(record, 1, "FEN")?.to_owned();
        let moves = field(record, 2, "Moves")?
            .split_whitespace()
            .map(str::to_owned)
            .collect();
        let rating = parse_field(record, 3, "Rating")?;
        let rating_deviation = parse_field(record, 4, "RatingDeviation")?;
        let popularity = parse_signed_field(record, 5, "Popularity")?;
        let themes = field(record, 7, "Themes")?
            .split_whitespace()
            .map(str::to_owned)
            .collect();
        Ok(Self {
            id,
            fen,
            moves,
            rating,
            rating_deviation,
            popularity,
            themes,
            raw: record.clone(),
        })
    }

    pub fn bracket(&self) -> &'static str {
        bracket_for_rating(self.rating)
    }
}

#[derive(Clone, Debug)]
pub struct PuzzleOutcome {
    pub id: String,
    pub rating: u32,
    pub themes: Vec<String>,
    pub first_correct: bool,
    pub full_solve: bool,
    pub tested: usize,
    pub correct: usize,
    pub nps_total: u64,
    pub nps_count: usize,
    pub error: Option<StructuredError>,
    /// Diagnostic only: which worker produced this outcome. Never semantic.
    pub worker: Option<u32>,
    /// Diagnostic only: wall time for this puzzle. Never semantic.
    pub wall_ms: u64,
}

impl PuzzleOutcome {
    fn new(puzzle: &Puzzle) -> Self {
        Self {
            id: puzzle.id.clone(),
            rating: puzzle.rating,
            themes: puzzle.themes.clone(),
            first_correct: false,
            full_solve: false,
            tested: 0,
            correct: 0,
            nps_total: 0,
            nps_count: 0,
            error: None,
            worker: None,
            wall_ms: 0,
        }
    }
}

pub fn bracket_index(rating: u32) -> Option<usize> {
    if rating < 1000 {
        None
    } else {
        Some(((rating - 1000) / 200).min(10) as usize)
    }
}

pub fn bracket_for_rating(rating: u32) -> &'static str {
    bracket_index(rating).map_or("sub-1000", |index| BRACKETS[index])
}

pub fn read_suite(path: &Path) -> Result<Vec<Puzzle>, Box<dyn Error>> {
    let mut reader = csv::Reader::from_path(path)?;
    let mut puzzles = Vec::new();
    for record in reader.records() {
        let record = record?;
        let puzzle = Puzzle::from_record(&record).map_err(io_error)?;
        puzzles.push(puzzle);
    }
    Ok(puzzles)
}

pub fn parse_position(fen: &str) -> Result<Chess, String> {
    let fen: Fen = fen
        .parse()
        .map_err(|error| format!("invalid FEN: {error}"))?;
    fen.into_position(CastlingMode::Standard)
        .map_err(|error| format!("invalid chess position: {error}"))
}

pub fn play_uci(position: Chess, uci: &str) -> Result<Chess, String> {
    let parsed = UciMove::from_ascii(uci.as_bytes())
        .map_err(|error| format!("invalid UCI move {uci}: {error}"))?;
    let mv = parsed
        .to_move(&position)
        .map_err(|error| format!("illegal UCI move {uci}: {error}"))?;
    position
        .play(mv)
        .map_err(|_| format!("illegal move {uci} in current position"))
}

pub fn run_puzzle(
    engine: &mut UciEngine,
    puzzle: &Puzzle,
    nodes: u64,
    hash: u32,
    threads: u32,
) -> PuzzleOutcome {
    run_puzzle_inner(engine, puzzle, nodes, hash, threads).unwrap_or_else(|error| {
        // Preserve the accepted base behavior: a hard error yields a fresh
        // outcome carrying only the structured error. (Partial-outcome
        // retention on mid-puzzle failure is owned by the separate lifecycle
        // branch and is intentionally unchanged here.)
        let mut outcome = PuzzleOutcome::new(puzzle);
        outcome.error = Some(error);
        outcome
    })
}

fn run_puzzle_inner(
    engine: &mut UciEngine,
    puzzle: &Puzzle,
    nodes: u64,
    hash: u32,
    threads: u32,
) -> Result<PuzzleOutcome, StructuredError> {
    engine.new_game(hash, threads).map_err(|error| {
        StructuredError::new(
            ErrorKind::UciIo,
            ErrorStage::NewGame,
            format!("UCI initialization failed: {error}"),
        )
    })?;
    let mut outcome = PuzzleOutcome::new(puzzle);
    let Some(first_move) = puzzle.moves.first() else {
        return Err(StructuredError::new(
            ErrorKind::InvalidPuzzle,
            ErrorStage::ApplyOpponentMove,
            "puzzle has no moves",
        ));
    };
    let mut position = parse_position(&puzzle.fen).map_err(|message| {
        StructuredError::new(ErrorKind::InvalidFen, ErrorStage::ParseFen, message)
    })?;
    position = play_uci(position, first_move).map_err(|message| {
        StructuredError::new(
            ErrorKind::IllegalMove,
            ErrorStage::ApplyOpponentMove,
            message,
        )
    })?;
    let mut line = vec![first_move.clone()];
    let mut index = 1_usize;

    while index < puzzle.moves.len() {
        let command = format!("position fen {} moves {}", puzzle.fen, line.join(" "));
        engine.command(&command).map_err(|error| {
            StructuredError::new(
                ErrorKind::UciIo,
                ErrorStage::SendPosition,
                format!("failed to send position: {error}"),
            )
        })?;
        let search = engine.go_nodes(nodes).map_err(|error| {
            StructuredError::new(
                ErrorKind::UciIo,
                ErrorStage::Search,
                format!("search failed: {error}"),
            )
        })?;
        if let Some(nps) = search.nps {
            outcome.nps_total = outcome.nps_total.saturating_add(nps);
            outcome.nps_count += 1;
        }
        let Some(best_move) = search.best_move else {
            outcome.error = Some(StructuredError::new(
                ErrorKind::UciProtocol,
                ErrorStage::ReadBestMove,
                "engine returned no bestmove",
            ));
            break;
        };
        outcome.tested += 1;
        let expected = &puzzle.moves[index];

        if best_move == *expected {
            outcome.correct += 1;
            if index == 1 {
                outcome.first_correct = true;
            }
            position = play_uci(position, expected).map_err(|message| {
                StructuredError::new(
                    ErrorKind::IllegalMove,
                    ErrorStage::ApplyExpectedMove,
                    message,
                )
            })?;
            line.push(expected.clone());
            index += 1;
            if index == puzzle.moves.len() {
                outcome.full_solve = true;
                break;
            }
            let reply = puzzle.moves[index].clone();
            position = play_uci(position, &reply).map_err(|message| {
                StructuredError::new(ErrorKind::IllegalMove, ErrorStage::ApplyReply, message)
            })?;
            line.push(reply);
            index += 1;
            continue;
        }

        if let Ok(mate_position) = play_uci(position.clone(), &best_move)
            && mate_position.is_checkmate()
        {
            outcome.correct += 1;
            if index == 1 {
                outcome.first_correct = true;
            }
            outcome.full_solve = true;
        }
        break;
    }

    Ok(outcome)
}

fn field<'a>(record: &'a StringRecord, index: usize, name: &str) -> Result<&'a str, String> {
    record
        .get(index)
        .ok_or_else(|| format!("missing CSV field {name}"))
}

fn parse_field(record: &StringRecord, index: usize, name: &str) -> Result<u32, String> {
    field(record, index, name)?
        .parse()
        .map_err(|error| format!("invalid {name}: {error}"))
}

fn parse_signed_field(record: &StringRecord, index: usize, name: &str) -> Result<i32, String> {
    let value = field(record, index, name)?;
    if value.is_empty() {
        return Ok(0);
    }
    value
        .parse()
        .map_err(|error| format!("invalid {name}: {error}"))
}

fn io_error(message: String) -> Box<dyn Error> {
    Box::new(io::Error::other(message))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bracket_boundaries_are_exact() {
        assert_eq!(bracket_for_rating(999), "sub-1000");
        assert_eq!(bracket_for_rating(1000), "1000-1199");
        assert_eq!(bracket_for_rating(1199), "1000-1199");
        assert_eq!(bracket_for_rating(1200), "1200-1399");
        assert_eq!(bracket_for_rating(2999), "2800-2999");
        assert_eq!(bracket_for_rating(3000), "3000+");
        assert_eq!(bracket_for_rating(4000), "3000+");
    }

    #[test]
    fn parses_real_lichess_column_positions() {
        let record = StringRecord::from(vec![
            "00008",
            "r6k/pp2r2p/4Rp1Q/3p4/8/1N1P2R1/PqP2bPP/7K b - - 0 24",
            "f2g3 e6e7",
            "1866",
            "76",
            "95",
            "10675",
            "crushing hangingPiece",
            "https://lichess.org/game/787zsVup/black#48",
            "",
            "",
        ]);
        let puzzle = Puzzle::from_record(&record).unwrap();
        assert_eq!(puzzle.rating, 1866);
        assert_eq!(puzzle.rating_deviation, 76);
        assert_eq!(puzzle.popularity, 95);
        assert_eq!(puzzle.moves, ["f2g3", "e6e7"]);
        assert_eq!(puzzle.themes, ["crushing", "hangingPiece"]);
    }

    #[test]
    fn signed_and_empty_popularity_are_supported() {
        let negative = StringRecord::from(vec!["", "", "", "", "", "-3"]);
        assert_eq!(parse_signed_field(&negative, 5, "Popularity").unwrap(), -3);
        let empty = StringRecord::from(vec!["", "", "", "", "", ""]);
        assert_eq!(parse_signed_field(&empty, 5, "Popularity").unwrap(), 0);
    }

    #[test]
    fn opponent_move_is_applied_before_hashing() {
        let start =
            parse_position("rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1").unwrap();
        let after = play_uci(start, "e2e4").unwrap();
        assert_eq!(after.turn(), shakmaty::Color::Black);
    }
}

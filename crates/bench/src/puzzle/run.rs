//! Puzzle execution with partial outcomes and structured failures.
//!
//! Semantics preserved from the accepted base: `ucinewgame`/options/
//! `isready` isolation, `position fen ... moves <Moves[0] ...>` with
//! Moves[0] applied first, exact `go nodes N`, expected-move scoring, and
//! alternate-mate credit. Changes required by the lifecycle contract:
//! - an answered turn counts as `tested` BEFORE returned-move validation;
//! - returned moves are validated with shakmaty in the exact current
//!   position before scoring (malformed/illegal/null → structured error);
//! - completed turns and NPS are retained when a later operation fails
//!   (the partial outcome travels with the failure), including the last
//!   NPS parsed inside the failed turn itself (`partial_nps`).

use shakmaty::Position;

use crate::uci::{ErrorKind, ErrorStage, UciEngine};

use super::validate::{ReturnedMoveError, validate_returned};
use super::{Puzzle, PuzzleOutcome, parse_position, play_uci};

/// A puzzle failure with its partial outcome and structured attribution.
pub struct PuzzleFailure {
    pub outcome: PuzzleOutcome,
    pub stage: ErrorStage,
    pub kind: ErrorKind,
    pub message: String,
}

type StepError = (ErrorStage, ErrorKind, String);

pub fn run_puzzle_detailed(
    engine: &mut UciEngine,
    puzzle: &Puzzle,
    nodes: u64,
    hash: u32,
    threads: u32,
) -> Result<PuzzleOutcome, Box<PuzzleFailure>> {
    let mut outcome = PuzzleOutcome::new(puzzle);
    match run_inner(engine, puzzle, nodes, hash, threads, &mut outcome) {
        Ok(()) => Ok(outcome),
        Err((stage, kind, message)) => {
            // The partial outcome carries the stringified error exactly as
            // the accepted base did, so report errors stay populated.
            outcome.error = Some(format!("{stage:?}/{kind:?}: {message}"));
            Err(Box::new(PuzzleFailure {
                outcome,
                stage,
                kind,
                message,
            }))
        }
    }
}

fn protocol(message: impl Into<String>) -> StepError {
    (ErrorStage::Search, ErrorKind::Protocol, message.into())
}

fn run_inner(
    engine: &mut UciEngine,
    puzzle: &Puzzle,
    nodes: u64,
    hash: u32,
    threads: u32,
    outcome: &mut PuzzleOutcome,
) -> Result<(), StepError> {
    engine.new_game(hash, threads).map_err(|error| {
        (
            error.stage,
            error.kind,
            format!("UCI initialization failed: {error}"),
        )
    })?;
    let Some(first_move) = puzzle.moves.first() else {
        return Err(protocol("puzzle has no moves"));
    };
    let mut position = parse_position(&puzzle.fen).map_err(protocol)?;
    // Lichess semantics: the FEN is the position BEFORE the opponent's
    // move; Moves[0] is applied first and the engine solves Moves[1].
    position = play_uci(position, first_move).map_err(protocol)?;
    let mut line = vec![first_move.clone()];
    let mut index = 1_usize;

    while index < puzzle.moves.len() {
        let command = format!("position fen {} moves {}", puzzle.fen, line.join(" "));
        engine
            .command(&command, ErrorStage::Search)
            .map_err(|error| {
                (
                    error.stage,
                    error.kind,
                    format!("failed to send position: {error}"),
                )
            })?;
        let search = engine.go_nodes(nodes).map_err(|error| {
            // Retain the last NPS parsed inside the failed turn (one value
            // per turn, exactly as a completed turn records) before
            // propagating the structured failure.
            if let Some(nps) = error.partial_nps {
                outcome.nps_total = outcome.nps_total.saturating_add(nps);
                outcome.nps_count += 1;
            }
            (error.stage, error.kind, format!("search failed: {error}"))
        })?;
        if let Some(nps) = search.nps {
            outcome.nps_total = outcome.nps_total.saturating_add(nps);
            outcome.nps_count += 1;
        }
        // An answered turn counts as tested BEFORE returned-move validation.
        outcome.tested += 1;
        let Some(best_move) = search.best_move else {
            return Err(protocol("engine returned a null bestmove"));
        };
        // Validate in the exact current position BEFORE scoring.
        if let Err(error) = validate_returned(&best_move, &position) {
            let kind = match error {
                ReturnedMoveError::Malformed(_) => ErrorKind::Protocol,
                ReturnedMoveError::Illegal(_) => ErrorKind::Protocol,
            };
            return Err((ErrorStage::Search, kind, format!("{error}")));
        }
        let expected = &puzzle.moves[index];

        if best_move == *expected {
            outcome.correct += 1;
            if index == 1 {
                outcome.first_correct = true;
            }
            position = play_uci(position, expected).map_err(protocol)?;
            line.push(expected.clone());
            index += 1;
            if index == puzzle.moves.len() {
                outcome.full_solve = true;
                break;
            }
            let reply = puzzle.moves[index].clone();
            position = play_uci(position, &reply).map_err(protocol)?;
            line.push(reply);
            index += 1;
            continue;
        }

        // Legal but unexpected: an alternate mate retains credit,
        // anything else is an ordinary miss.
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

    Ok(())
}

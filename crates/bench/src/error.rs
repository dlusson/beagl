//! Deterministic structured error reporting for puzzle outcomes.
//!
//! Every per-puzzle failure is recorded as a [`StructuredError`] carrying a
//! stable [`ErrorKind`], a stable [`ErrorStage`], the original error text in
//! `message`, and an optional worker index that is purely diagnostic. The
//! kind/stage/message triple is deterministic for a deterministic failure
//! source so that reports can be compared without timing or scheduling noise.

use serde::{Deserialize, Serialize};

/// Broad, deterministic category of a puzzle failure ("what" went wrong).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorKind {
    /// UCI subprocess I/O failure (spawn, write, read, unexpected EOF).
    UciIo,
    /// UCI protocol violation (missing bestmove, malformed handshake).
    UciProtocol,
    /// The puzzle FEN could not be parsed into a legal position.
    InvalidFen,
    /// A UCI move was illegal in the current position.
    IllegalMove,
    /// The puzzle row is malformed (for example, it has no moves).
    InvalidPuzzle,
    /// Failure reconstructed from a legacy string-only report.
    Legacy,
}

/// Deterministic pipeline stage at which a puzzle failure occurred ("where").
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorStage {
    /// `ucinewgame` / option / `isready` handshake before the first move.
    NewGame,
    /// Parsing the puzzle FEN.
    ParseFen,
    /// Applying the opponent's `Moves[0]` before the engine solves.
    ApplyOpponentMove,
    /// Sending the `position` command.
    SendPosition,
    /// The `go nodes` search itself.
    Search,
    /// Reading the engine's `bestmove`.
    ReadBestMove,
    /// Applying an expected (correct) engine move to the position.
    ApplyExpectedMove,
    /// Applying a forced opponent reply to the position.
    ApplyReply,
    /// Error reconstructed from a legacy report (stage not recorded).
    Legacy,
}

/// A deterministic, structured per-puzzle failure.
///
/// `message` preserves the exact original error text so legacy string-only
/// consumers can be served from `message` without loss. `worker` is
/// diagnostic only and never participates in semantic parity checks.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StructuredError {
    pub kind: ErrorKind,
    pub stage: ErrorStage,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker: Option<u32>,
}

impl StructuredError {
    pub fn new(kind: ErrorKind, stage: ErrorStage, message: impl Into<String>) -> Self {
        Self {
            kind,
            stage,
            message: message.into(),
            worker: None,
        }
    }

    /// Attach a diagnostic worker index (does not affect kind/stage/message).
    pub fn with_worker(mut self, worker: u32) -> Self {
        self.worker = Some(worker);
        self
    }

    /// Rebuild a structured error from a legacy string-only message.
    pub fn from_legacy(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Legacy, ErrorStage::Legacy, message)
    }
}

impl std::fmt::Display for StructuredError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "{:?}/{:?}: {}",
            self.kind, self.stage, self.message
        )
    }
}

impl std::error::Error for StructuredError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn structured_error_is_deterministic_for_fixed_input() {
        let first = StructuredError::new(
            ErrorKind::InvalidFen,
            ErrorStage::ParseFen,
            "invalid FEN: x",
        );
        let second = StructuredError::new(
            ErrorKind::InvalidFen,
            ErrorStage::ParseFen,
            "invalid FEN: x",
        );
        assert_eq!(first, second);
        assert_eq!(first.kind, ErrorKind::InvalidFen);
        assert_eq!(first.stage, ErrorStage::ParseFen);
        assert_eq!(first.message, "invalid FEN: x");
        assert_eq!(first.worker, None);
    }

    #[test]
    fn worker_is_diagnostic_and_preserves_message() {
        let base =
            StructuredError::new(ErrorKind::UciIo, ErrorStage::Search, "search failed: boom");
        let tagged = base.clone().with_worker(3);
        assert_eq!(tagged.worker, Some(3));
        assert_eq!(tagged.kind, base.kind);
        assert_eq!(tagged.stage, base.stage);
        assert_eq!(tagged.message, base.message);
    }

    #[test]
    fn legacy_roundtrip_preserves_original_text() {
        let legacy = StructuredError::from_legacy("engine returned no bestmove");
        assert_eq!(legacy.kind, ErrorKind::Legacy);
        assert_eq!(legacy.stage, ErrorStage::Legacy);
        assert_eq!(legacy.message, "engine returned no bestmove");
        let json = serde_json::to_string(&legacy).unwrap();
        let back: StructuredError = serde_json::from_str(&json).unwrap();
        assert_eq!(back, legacy);
    }

    #[test]
    fn serde_uses_stable_snake_case_names() {
        let error = StructuredError::new(ErrorKind::IllegalMove, ErrorStage::ApplyReply, "m");
        let value = serde_json::to_value(&error).unwrap();
        assert_eq!(value["kind"], "illegal_move");
        assert_eq!(value["stage"], "apply_reply");
    }
}

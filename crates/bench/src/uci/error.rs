//! Structured error types for the bounded UCI client.
//!
//! Small enums by design: every failure carries a stage and a kind so the
//! runner can attribute it deterministically (worker, puzzle index, PuzzleId)
//! without parsing strings.

use std::fmt;

/// Lifecycle phase that produced an error.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ErrorStage {
    Suite,
    Spawn,
    Handshake,
    Ready,
    Search,
    Cleanup,
    Worker,
}

/// Classification of a failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ErrorKind {
    Timeout,
    Eof,
    Io,
    Protocol,
    Unsupported,
    /// Cleanup could not be confirmed (unreaped child, held pipe, OS error).
    CleanupIncomplete,
    /// A worker thread panicked (debug unwind evidence only; release
    /// `panic=abort` is NOT containable — see module docs).
    WorkerPanic,
    /// An input puzzle never received an outcome.
    MissingOutcome,
    /// Suite-level validation failure (empty/duplicate PuzzleIds).
    InvalidSuite,
    /// Timeout policy validation failure (zero or absurd budgets).
    InvalidConfig,
}

/// One structured engine error.
#[derive(Clone, Debug)]
pub struct EngineError {
    pub stage: ErrorStage,
    pub kind: ErrorKind,
    pub message: String,
    /// Last NPS parsed inside a search that later failed, so the puzzle
    /// layer can retain already-observed metrics (one value per turn,
    /// exactly as a completed turn would record).
    pub partial_nps: Option<u64>,
    /// Structured secondary failures from the same operation (for
    /// example every cleanup error joined into a constructor failure).
    /// Preserved as their own stage/kind/message entries — never
    /// flattened into this error's `message` text (parent correction 4,
    /// item 4). `Display` shows the primary only; secondaries are
    /// inspected structurally.
    pub secondaries: Vec<EngineError>,
}

impl EngineError {
    pub fn new(stage: ErrorStage, kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            stage,
            kind,
            message: message.into(),
            partial_nps: None,
            secondaries: Vec::new(),
        }
    }

    pub fn unsupported(stage: ErrorStage, message: impl Into<String>) -> Self {
        Self::new(stage, ErrorKind::Unsupported, message)
    }

    /// Attaches the last NPS observed before this error, if any.
    pub fn with_partial_nps(mut self, nps: u64) -> Self {
        self.partial_nps = Some(nps);
        self
    }
}

impl fmt::Display for EngineError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{:?}/{:?}: {}",
            self.stage, self.kind, self.message
        )
    }
}

impl std::error::Error for EngineError {}

/// Deterministic aggregation of every error from one operation. Cleanup
/// never stops at the first failure and never claims unconfirmed success.
#[derive(Clone, Debug, Default)]
pub struct EngineErrors {
    pub errors: Vec<EngineError>,
}

impl EngineErrors {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, error: EngineError) {
        self.errors.push(error);
    }

    pub fn is_empty(&self) -> bool {
        self.errors.is_empty()
    }

    pub fn into_result(self) -> Result<(), EngineErrors> {
        if self.errors.is_empty() {
            Ok(())
        } else {
            Err(self)
        }
    }
}

impl fmt::Display for EngineErrors {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, error) in self.errors.iter().enumerate() {
            if index > 0 {
                write!(formatter, "; ")?;
            }
            write!(formatter, "{error}")?;
        }
        Ok(())
    }
}

impl std::error::Error for EngineErrors {}

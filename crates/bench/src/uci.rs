//! Bounded direct-child UCI client (Linux, poll-based, no pump threads).
//!
//! Fresh minimal implementation per scope clarification 3: absolute
//! deadlines across spawn/handshake/writes/reads/search/cleanup, exact
//! control-line grammar, byte/line caps, an explicit Running/Reaped child
//! state, bounded quit→kill→try_wait cleanup with observed-exit-status
//! proof, post-reap pipe drain with `CleanupIncomplete` on held pipes, and
//! structured errors. No detached spawn threads, no external guardian, no
//! numeric-PID signaling, no pipe-inode attribution.
//!
//! Residuals (documented, not claimed solved): `Command::spawn` is not
//! cancellable (a stuck kernel spawn is only detected after return);
//! release `panic=abort` orphaning is not containable by this design;
//! descendant containment beyond the direct child is explicitly out of
//! scope and surfaces as `CleanupIncomplete`, never silent success.

mod config;
mod deadline;
pub(crate) mod engine;
mod error;
mod pipe;

pub use config::TimeoutConfig;
pub use engine::UciEngine;
pub use error::{EngineError, EngineErrors, ErrorKind, ErrorStage};
pub use pipe::LINE_CAP;

#[derive(Clone, Debug, Default)]
pub struct SearchOutput {
    pub best_move: Option<String>,
    pub nps: Option<u64>,
}

pub(crate) fn parse_nps(line: &str) -> Option<u64> {
    let tokens: Vec<&str> = line.split_whitespace().collect();
    tokens
        .iter()
        .position(|token| *token == "nps")
        .and_then(|index| tokens.get(index + 1))
        .and_then(|value| value.parse().ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_integer_nps() {
        assert_eq!(parse_nps("info depth 4 nps 12345 nodes 99"), Some(12345));
        assert_eq!(parse_nps("info depth 4 nodes 99"), None);
    }

    /// Non-Linux targets must refuse construction with a structured
    /// `Unsupported` error BEFORE spawning anything (correction 4,
    /// item 8c). Compiled out on Linux; executed only when a non-Linux
    /// target is available (recorded as NOT RUN otherwise).
    #[cfg(not(target_os = "linux"))]
    #[test]
    fn non_linux_construction_refuses_with_structured_unsupported() {
        let timeouts = TimeoutConfig::default();
        let error = UciEngine::new(std::path::Path::new("/bin/false"), &timeouts)
            .expect_err("non-Linux must refuse bounded construction");
        assert_eq!(error.stage, ErrorStage::Spawn, "{error}");
        assert_eq!(error.kind, ErrorKind::Unsupported, "{error}");
    }
}

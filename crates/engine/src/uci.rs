use std::io::{self, BufRead, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::board::movegen::{GenMode, legal_moves};
use crate::position::Position;
use crate::search::{SearchInfo, SearchLimit, TranspositionTable, search_with_callback_at};
use crate::types::{Color, MATE_BOUND, MATE_SCORE, Move, Score};

pub fn run_stdio() -> io::Result<()> {
    let stdin = io::stdin();
    let mut state = UciState::default();
    for line in stdin.lock().lines() {
        let line = line?;
        if !state.handle_line(&line) {
            break;
        }
    }
    state.stop_worker();
    Ok(())
}

struct UciState {
    position: Arc<Position>,
    hash: u32,
    threads: u32,
    tt: Option<TranspositionTable>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<TranspositionTable>>,
}

impl Default for UciState {
    fn default() -> Self {
        Self {
            position: Arc::new(Position::startpos()),
            hash: 16,
            threads: 1,
            tt: Some(TranspositionTable::new(16)),
            stop: Arc::new(AtomicBool::new(false)),
            worker: None,
        }
    }
}

impl UciState {
    fn handle_line(&mut self, line: &str) -> bool {
        let Some(command) = line.split_whitespace().next() else {
            return true;
        };
        match command {
            "uci" => {
                self.stop_worker();
                emit("id name Beagl");
                emit("id author dlusson");
                emit("option name Hash type spin default 16 min 1 max 4096");
                emit("option name Threads type spin default 1 min 1 max 128");
                emit("uciok");
            }
            "isready" => {
                if self.worker.is_none() {
                    self.ensure_tt();
                }
                emit("readyok");
            }
            "setoption" => self.set_option(line),
            "ucinewgame" => {
                self.stop_worker();
                self.position = Arc::new(Position::startpos());
                self.ensure_tt();
                if let Some(tt) = self.tt.as_mut() {
                    tt.clear();
                }
            }
            "position" => {
                self.stop_worker();
                self.ensure_tt();
                match Position::from_uci(line) {
                    Ok(position) => self.position = Arc::new(position),
                    Err(error) => emit(&format!("info string error {error}")),
                }
            }
            "go" => self.start_search(line),
            "stop" => self.stop_worker(),
            "quit" => {
                self.stop_worker();
                return false;
            }
            _ => {}
        }
        true
    }

    fn ensure_tt(&mut self) {
        if self.worker.is_none() && self.tt.is_none() {
            self.tt = Some(TranspositionTable::new(self.hash));
        }
    }

    fn set_option(&mut self, line: &str) {
        self.stop_worker();
        let lower = line.to_ascii_lowercase();
        let Some(rest) = lower.strip_prefix("setoption name ") else {
            return;
        };
        let mut parts = rest.splitn(2, " value ");
        let name = parts.next().unwrap_or("").trim();
        let value = parts
            .next()
            .and_then(|values| values.split_whitespace().next())
            .and_then(|value| value.parse::<u32>().ok());
        match (name, value) {
            ("hash", Some(value)) => {
                let value = clamp_hash(value);
                if value != self.hash || self.tt.is_none() {
                    self.hash = value;
                    self.tt = Some(TranspositionTable::new(value));
                }
            }
            ("threads", Some(value)) => self.threads = value.clamp(1, 128),
            _ => {}
        }
    }

    fn start_search(&mut self, line: &str) {
        // Start accounting before joining an old worker, parsing, or setting up
        // the new thread. No TT allocation is permitted anywhere below here.
        let started = Instant::now();
        self.stop_worker();
        let limit = parse_go(line, self.position.board().side_to_move);
        let position = Arc::clone(&self.position);
        let _threads = self.threads;
        let Some(mut tt) = self.tt.take() else {
            // A prior worker panic must never trigger allocation after `go`.
            // Return a legal move immediately; position/isready/ucinewgame can
            // prepare a fresh table before the next search.
            let best_move = first_legal_move(self.position.as_ref());
            emit_best_move(best_move);
            return;
        };
        let stop = Arc::new(AtomicBool::new(false));
        self.stop = Arc::clone(&stop);
        let worker_stop = Arc::clone(&stop);
        self.worker = Some(thread::spawn(move || {
            let result = search_with_callback_at(
                &position,
                limit,
                &worker_stop,
                &mut tt,
                started,
                emit_info,
            );
            emit_best_move(result.best_move);
            tt
        }));
    }

    fn stop_worker(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take() {
            match worker.join() {
                Ok(tt) => self.tt = Some(tt),
                Err(_) => {
                    // Deliberately do not allocate here: this recovery path can
                    // be reached from the beginning of a subsequent `go`.
                    self.tt = None;
                    emit("info string search worker panicked");
                }
            }
        }
    }
}

fn emit_info(info: SearchInfo<'_>) {
    let pv = format_pv(info.pv);
    let mut line = format!(
        "info depth {} seldepth {} score {} nodes {} time {} nps {}",
        info.depth,
        info.seldepth,
        format_score(info.score),
        info.nodes,
        info.time_ms,
        info.nps
    );
    if !pv.is_empty() {
        line.push_str(&format!(" pv {pv}"));
    }
    emit(&line);
}

fn format_score(score: Score) -> String {
    if score.0 >= MATE_BOUND.0 {
        let plies = MATE_SCORE.0 - score.0;
        format!("mate {}", (plies + 1) / 2)
    } else if score.0 <= -MATE_BOUND.0 {
        let plies = score.0 + MATE_SCORE.0;
        let mate = -((plies + 1) / 2);
        format!("mate {mate}")
    } else {
        format!("cp {}", score.0)
    }
}

fn format_pv(pv: &[Move]) -> String {
    let mut text = String::new();
    for mv in pv {
        if !text.is_empty() {
            text.push(' ');
        }
        text.push_str(&mv.to_string());
    }
    text
}

fn clamp_hash(value: u32) -> u32 {
    value.clamp(1, 4096)
}

fn parse_go(line: &str, side_to_move: Color) -> SearchLimit {
    // Parse in place: `go` must not allocate a temporary token vector before
    // the worker starts, especially under very small time controls.
    let mut tokens = line.split_whitespace().skip(1);
    let mut depth = None;
    let mut nodes = None;
    let mut movetime = None;
    let mut wtime: Option<u64> = None;
    let mut btime: Option<u64> = None;
    let mut winc: Option<u64> = None;
    let mut binc: Option<u64> = None;
    let mut infinite = false;

    while let Some(token) = tokens.next() {
        match token {
            "depth" => {
                depth = tokens.next().and_then(|value| value.parse().ok());
            }
            "nodes" => {
                nodes = tokens.next().and_then(|value| value.parse().ok());
            }
            "movetime" => {
                movetime = tokens.next().and_then(|value| value.parse().ok());
            }
            "wtime" => {
                wtime = tokens.next().and_then(|value| value.parse().ok());
            }
            "btime" => {
                btime = tokens.next().and_then(|value| value.parse().ok());
            }
            "winc" => {
                winc = tokens.next().and_then(|value| value.parse().ok());
            }
            "binc" => {
                binc = tokens.next().and_then(|value| value.parse().ok());
            }
            "infinite" => infinite = true,
            _ => {}
        }
    }

    if infinite {
        SearchLimit::Infinite
    } else if let Some(depth) = depth {
        SearchLimit::Depth(depth)
    } else if let Some(nodes) = nodes {
        SearchLimit::Nodes(nodes)
    } else if let Some(movetime) = movetime {
        SearchLimit::MoveTime(Duration::from_millis(movetime))
    } else {
        let (remaining, increment) = match side_to_move {
            Color::White => (wtime, winc),
            Color::Black => (btime, binc),
        };
        if let Some(remaining) = remaining {
            SearchLimit::Clock {
                remaining: Duration::from_millis(remaining),
                increment: Duration::from_millis(increment.unwrap_or(0)),
            }
        } else {
            SearchLimit::MoveTime(Duration::from_millis(10))
        }
    }
}

fn first_legal_move(position: &Position) -> Move {
    let board = position.board();
    legal_moves(&board, GenMode::All)
        .iter()
        .next()
        .copied()
        .unwrap_or(Move::NULL)
}

fn emit_best_move(best_move: Move) {
    if best_move.is_null() {
        emit("bestmove 0000");
    } else {
        emit(&format!("bestmove {best_move}"));
    }
}

fn emit(line: &str) {
    let stdout = io::stdout();
    let mut out = stdout.lock();
    let _ = writeln!(out, "{line}");
    let _ = out.flush();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_explicit_limits() {
        assert_eq!(parse_go("go depth 7", Color::White), SearchLimit::Depth(7));
        assert_eq!(
            parse_go("go nodes 12345", Color::White),
            SearchLimit::Nodes(12345)
        );
        assert_eq!(
            parse_go("go movetime 25", Color::White),
            SearchLimit::MoveTime(Duration::from_millis(25))
        );
        assert_eq!(parse_go("go infinite", Color::White), SearchLimit::Infinite);
    }

    #[test]
    fn parses_side_correct_time_controls_and_ignores_unknown_tokens() {
        let line = "go wtime 1000 winc 100 btime 2000 binc 200";
        assert_eq!(
            parse_go(line, Color::White),
            SearchLimit::Clock {
                remaining: Duration::from_millis(1_000),
                increment: Duration::from_millis(100),
            }
        );
        assert_eq!(
            parse_go(line, Color::Black),
            SearchLimit::Clock {
                remaining: Duration::from_millis(2_000),
                increment: Duration::from_millis(200),
            }
        );
        assert_eq!(
            parse_go("go btime 100", Color::White),
            SearchLimit::MoveTime(Duration::from_millis(10)),
            "the opponent's clock must not be used"
        );
        assert_eq!(
            parse_go("go btime 100", Color::Black),
            SearchLimit::Clock {
                remaining: Duration::from_millis(100),
                increment: Duration::ZERO,
            }
        );
        assert_eq!(
            parse_go("go futureoption value", Color::White),
            SearchLimit::MoveTime(Duration::from_millis(10))
        );
    }

    #[test]
    fn formats_cp_and_mate_scores() {
        assert_eq!(format_score(Score(123)), "cp 123");
        assert_eq!(format_score(Score(MATE_SCORE.0 - 1)), "mate 1");
        assert_eq!(format_score(Score(MATE_SCORE.0 - 3)), "mate 2");
        assert_eq!(format_score(Score(-MATE_SCORE.0 + 2)), "mate -1");
        assert_eq!(format_score(Score::mated_at(0)), "mate 0");
    }

    #[test]
    fn setoption_clamps_values_without_allocating_the_upper_bound() {
        assert_eq!(clamp_hash(8192), 4096);
        assert_eq!(clamp_hash(0), 1);

        let mut state = UciState::default();
        state.set_option("setoption name Hash value 0");
        state.set_option("setoption name Threads value 0");
        assert_eq!(state.hash, 1);
        assert_eq!(state.threads, 1);
        assert_eq!(state.tt.as_ref().unwrap().memory_bytes(), 1024 * 1024);
    }

    #[test]
    fn hash_resize_is_eager_and_newgame_preserves_the_allocation() {
        let mut state = UciState::default();
        state.set_option("setoption name Hash value 1");
        assert_eq!(state.tt.as_ref().unwrap().memory_bytes(), 1024 * 1024);

        state.set_option("setoption name Hash value 2");
        assert_eq!(state.tt.as_ref().unwrap().memory_bytes(), 2 * 1024 * 1024);
        let len = state.tt.as_ref().unwrap().len();
        state.handle_line("ucinewgame");
        assert_eq!(state.tt.as_ref().unwrap().len(), len);
    }

    #[test]
    fn panic_during_go_recovers_without_tt_allocation() {
        // Mirror worker ownership: the table is inside the panicking worker,
        // and start_search itself must perform the join(Err) recovery.
        let mut state = UciState {
            hash: 1,
            tt: None,
            worker: Some(thread::spawn(|| -> TranspositionTable {
                panic!("intentional UCI recovery test panic");
            })),
            ..UciState::default()
        };

        state.start_search("go depth 1");
        assert!(state.tt.is_none());
        assert!(state.worker.is_none());

        state.handle_line("isready");
        assert_eq!(state.tt.as_ref().unwrap().memory_bytes(), 1024 * 1024);
    }

    #[test]
    fn fallback_move_is_legal_or_null_for_terminal_positions() {
        let position = Position::startpos();
        let best_move = first_legal_move(&position);
        assert!(!best_move.is_null());
        assert!(
            legal_moves(&position.board(), GenMode::All)
                .as_slice()
                .contains(&best_move)
        );

        let terminal = Position::from_uci("position fen 7k/6Q1/6K1/8/8/8/8/8 b - - 0 1").unwrap();
        assert!(first_legal_move(&terminal).is_null());
    }

    #[test]
    fn isready_does_not_allocate_while_a_worker_owns_the_tt() {
        let mut state = UciState {
            tt: None,
            worker: Some(thread::spawn(|| TranspositionTable::new(1))),
            ..UciState::default()
        };
        state.handle_line("isready");
        assert!(state.tt.is_none());
        state.stop_worker();
        assert!(state.tt.is_some());
    }
}

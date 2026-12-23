use std::io::{self, BufRead, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::position::Position;
use crate::search::{SearchInfo, SearchLimit, TranspositionTable, search_with_callback};
use crate::types::{MATE_BOUND, MATE_SCORE, Move, Score};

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
    position: Position,
    hash: u32,
    threads: u32,
    tt: Option<TranspositionTable>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<TranspositionTable>>,
}

impl Default for UciState {
    fn default() -> Self {
        Self {
            position: Position::startpos(),
            hash: 16,
            threads: 1,
            tt: None,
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
            "isready" => emit("readyok"),
            "setoption" => self.set_option(line),
            "ucinewgame" => {
                self.stop_worker();
                self.position = Position::startpos();
                if let Some(tt) = self.tt.as_mut() {
                    tt.clear();
                }
            }
            "position" => {
                self.stop_worker();
                match Position::from_uci(line) {
                    Ok(position) => self.position = position,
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
                let value = value.clamp(1, 4096);
                if value != self.hash {
                    self.hash = value;
                    self.tt = None;
                }
            }
            ("threads", Some(value)) => self.threads = value.clamp(1, 128),
            _ => {}
        }
    }

    fn start_search(&mut self, line: &str) {
        self.stop_worker();
        let limit = parse_go(line);
        let position = self.position.clone();
        let _threads = self.threads;
        let mut tt = self
            .tt
            .take()
            .unwrap_or_else(|| TranspositionTable::new(self.hash));
        let stop = Arc::new(AtomicBool::new(false));
        self.stop = Arc::clone(&stop);
        let worker_stop = Arc::clone(&stop);
        self.worker = Some(thread::spawn(move || {
            let result = search_with_callback(&position, limit, &worker_stop, &mut tt, emit_info);
            if result.best_move.is_null() {
                emit("bestmove 0000");
            } else {
                emit(&format!("bestmove {}", result.best_move));
            }
            tt
        }));
    }

    fn stop_worker(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take() {
            match worker.join() {
                Ok(tt) => self.tt = Some(tt),
                Err(_) => {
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

fn parse_go(line: &str) -> SearchLimit {
    let tokens: Vec<&str> = line.split_whitespace().skip(1).collect();
    let mut depth = None;
    let mut nodes = None;
    let mut movetime = None;
    let mut wtime: Option<u64> = None;
    let mut btime: Option<u64> = None;
    let mut infinite = false;
    let mut index = 0;

    while index < tokens.len() {
        match tokens[index] {
            "depth" => {
                depth = tokens.get(index + 1).and_then(|value| value.parse().ok());
                index += 2;
            }
            "nodes" => {
                nodes = tokens.get(index + 1).and_then(|value| value.parse().ok());
                index += 2;
            }
            "movetime" => {
                movetime = tokens.get(index + 1).and_then(|value| value.parse().ok());
                index += 2;
            }
            "wtime" => {
                wtime = tokens.get(index + 1).and_then(|value| value.parse().ok());
                index += 2;
            }
            "btime" => {
                btime = tokens.get(index + 1).and_then(|value| value.parse().ok());
                index += 2;
            }
            "winc" | "binc" => index += 2,
            "infinite" => {
                infinite = true;
                index += 1;
            }
            _ => index += 1,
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
        let remaining_ms = wtime.or(btime).unwrap_or(100);
        let budget_ms = remaining_ms.saturating_div(10).clamp(1, 50);
        SearchLimit::MoveTime(Duration::from_millis(budget_ms))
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
        assert_eq!(parse_go("go depth 7"), SearchLimit::Depth(7));
        assert_eq!(parse_go("go nodes 12345"), SearchLimit::Nodes(12345));
        assert_eq!(
            parse_go("go movetime 25"),
            SearchLimit::MoveTime(Duration::from_millis(25))
        );
        assert_eq!(parse_go("go infinite"), SearchLimit::Infinite);
    }

    #[test]
    fn parses_time_control_and_ignores_unknown_tokens() {
        assert_eq!(
            parse_go("go wtime 100 winc 100 btime 100 binc 100"),
            SearchLimit::MoveTime(Duration::from_millis(10))
        );
        assert_eq!(
            parse_go("go btime 100"),
            SearchLimit::MoveTime(Duration::from_millis(10))
        );
        assert_eq!(
            parse_go("go futureoption value"),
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
    fn setoption_clamps_values() {
        let mut state = UciState::default();
        state.set_option("setoption name Hash value 8192");
        state.set_option("setoption name Threads value 0");
        assert_eq!(state.hash, 4096);
        assert_eq!(state.threads, 1);
        assert!(state.tt.is_none(), "large Hash options must stay lazy");
    }

    #[test]
    fn hash_resize_is_lazy_and_newgame_preserves_the_allocation() {
        let mut state = UciState::default();
        state.set_option("setoption name Hash value 1");
        state.tt = Some(TranspositionTable::new(1));
        state.set_option("setoption name Hash value 2");
        assert!(state.tt.is_none());

        state.tt = Some(TranspositionTable::new(2));
        let len = state.tt.as_ref().unwrap().len();
        state.handle_line("ucinewgame");
        assert_eq!(state.tt.as_ref().unwrap().len(), len);
    }
}

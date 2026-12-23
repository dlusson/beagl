use std::io::{self, BufRead, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::position::Position;
use crate::search::{SearchLimit, search};
use crate::types::MoveList;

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
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl Default for UciState {
    fn default() -> Self {
        Self {
            position: Position::startpos(),
            hash: 16,
            threads: 1,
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
            ("hash", Some(value)) => self.hash = value.clamp(1, 4096),
            ("threads", Some(value)) => self.threads = value.clamp(1, 128),
            _ => {}
        }
    }

    fn start_search(&mut self, line: &str) {
        self.stop_worker();
        let limit = parse_go(line);
        let position = self.position.clone();
        let _hash = self.hash;
        let _threads = self.threads;
        let stop = Arc::new(AtomicBool::new(false));
        self.stop = Arc::clone(&stop);
        let worker_stop = Arc::clone(&stop);
        self.worker = Some(thread::spawn(move || {
            let result = search(&position, limit, &worker_stop);
            let pv = format_pv(&result.pv);
            let mut info = format!(
                "info depth {} score cp {} nodes {} time {} nps {}",
                result.depth, result.score_cp, result.nodes, result.time_ms, result.nps
            );
            if !pv.is_empty() {
                info.push_str(&format!(" pv {pv}"));
            }
            emit(&info);
            if result.best_move.is_null() {
                emit("bestmove 0000");
            } else {
                emit(&format!("bestmove {}", result.best_move));
            }
        }));
    }

    fn stop_worker(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take()
            && worker.join().is_err()
        {
            emit("info string search worker panicked");
        }
    }
}

fn format_pv(pv: &MoveList) -> String {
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
    fn setoption_clamps_values() {
        let mut state = UciState::default();
        state.set_option("setoption name Hash value 8192");
        state.set_option("setoption name Threads value 0");
        assert_eq!(state.hash, 4096);
        assert_eq!(state.threads, 1);
    }
}

use std::io::{self, BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

#[derive(Clone, Debug, Default)]
pub struct SearchOutput {
    pub best_move: Option<String>,
    pub nps: Option<u64>,
}

pub struct UciEngine {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    pub name: String,
}

impl UciEngine {
    pub fn new(path: &Path) -> io::Result<Self> {
        let mut child = Command::new(path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("engine stdin was not piped"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("engine stdout was not piped"))?;
        let mut engine = Self {
            child,
            stdin,
            stdout: BufReader::new(stdout),
            name: "unknown".to_owned(),
        };
        engine.command("uci")?;
        loop {
            let line = engine.read_line()?;
            if let Some(name) = line.strip_prefix("id name ") {
                engine.name = name.to_owned();
            }
            if line == "uciok" {
                break;
            }
        }
        Ok(engine)
    }

    pub fn new_game(&mut self, hash: u32, threads: u32) -> io::Result<()> {
        self.command("ucinewgame")?;
        self.command(&format!("setoption name Hash value {hash}"))?;
        self.command(&format!("setoption name Threads value {threads}"))?;
        self.command("isready")?;
        self.read_until("readyok").map(|_| ())
    }

    pub fn command(&mut self, line: &str) -> io::Result<()> {
        writeln!(self.stdin, "{line}")?;
        self.stdin.flush()
    }

    pub fn go_nodes(&mut self, nodes: u64) -> io::Result<SearchOutput> {
        self.command(&format!("go nodes {nodes}"))?;
        let mut output = SearchOutput::default();
        loop {
            let line = self.read_line()?;
            if line.starts_with("info ") {
                output.nps = parse_nps(&line).or(output.nps);
            }
            if let Some(rest) = line.strip_prefix("bestmove ") {
                output.best_move = rest.split_whitespace().next().map(str::to_owned);
                return Ok(output);
            }
        }
    }

    fn read_until(&mut self, prefix: &str) -> io::Result<String> {
        loop {
            let line = self.read_line()?;
            if line.starts_with(prefix) {
                return Ok(line);
            }
        }
    }

    fn read_line(&mut self) -> io::Result<String> {
        let mut line = String::new();
        let bytes = self.stdout.read_line(&mut line)?;
        if bytes == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "engine closed stdout",
            ));
        }
        while line.ends_with(['\n', '\r']) {
            line.pop();
        }
        Ok(line)
    }
}

impl Drop for UciEngine {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn parse_nps(line: &str) -> Option<u64> {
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
}

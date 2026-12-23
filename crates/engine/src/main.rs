use std::env;
use std::process::ExitCode;
use std::time::Instant;

use engine::bench::run_bench;
use engine::board::Board;
use engine::board::movegen::{GenMode, legal_moves, perft};
use engine::fen::START_FEN;
use engine::uci;

fn main() -> ExitCode {
    let mut args = env::args().skip(1);
    match args.next().as_deref() {
        None => match uci::run_stdio() {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("UCI error: {error}");
                ExitCode::FAILURE
            }
        },
        Some("bench") => {
            let depth = match args.next() {
                Some(value) => match value.parse::<u32>() {
                    Ok(depth) => depth,
                    Err(_) => {
                        eprintln!("bench depth must be an unsigned integer");
                        return ExitCode::from(2);
                    }
                },
                None => 1,
            };
            let report = run_bench(depth);
            println!("{} nodes {} nps", report.nodes, report.nps);
            ExitCode::SUCCESS
        }
        Some("perft") => run_perft(args.collect()),
        Some(command) => {
            eprintln!("unknown command: {command}");
            ExitCode::from(2)
        }
    }
}

fn run_perft(args: Vec<String>) -> ExitCode {
    let divide = args.first().is_some_and(|argument| argument == "divide");
    let depth_index = if divide { 1 } else { 0 };
    let Some(depth_argument) = args.get(depth_index) else {
        eprintln!("usage: engine perft [divide] <depth> [FEN]");
        return ExitCode::from(2);
    };
    let depth = match depth_argument.parse::<u32>() {
        Ok(depth) if !divide || depth > 0 => depth,
        _ => {
            eprintln!("perft depth must be positive when using divide");
            return ExitCode::from(2);
        }
    };
    let fen = if args.len() > depth_index + 1 {
        args[depth_index + 1..].join(" ")
    } else {
        START_FEN.to_owned()
    };
    let board = match Board::from_fen(&fen) {
        Ok(board) => board,
        Err(error) => {
            eprintln!("invalid FEN: {error}");
            return ExitCode::from(2);
        }
    };

    let started = Instant::now();
    let total_nodes = if divide {
        let mut total = 0_u64;
        let moves = legal_moves(&board, GenMode::All);
        for mv in &moves {
            let child = board.make_move(*mv);
            let nodes = perft(&child, depth - 1);
            println!("{mv}: {nodes}");
            total += nodes;
        }
        total
    } else {
        perft(&board, depth)
    };
    let micros = started.elapsed().as_micros().max(1);
    let nps = ((u128::from(total_nodes) * 1_000_000) / micros).min(u128::from(u64::MAX)) as u64;
    println!("{total_nodes} nodes {nps} nps");
    ExitCode::SUCCESS
}

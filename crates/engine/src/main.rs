use std::env;
use std::process::ExitCode;

use engine::bench::run_bench;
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
        Some("perft") => {
            let _placeholder_args: Vec<String> = args.collect();
            eprintln!("perft placeholder: legal move generation arrives in Step 1");
            println!("0 nodes 0 nps");
            ExitCode::SUCCESS
        }
        Some(command) => {
            eprintln!("unknown command: {command}");
            ExitCode::from(2)
        }
    }
}

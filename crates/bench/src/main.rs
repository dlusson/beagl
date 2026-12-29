use std::error::Error;
use std::path::PathBuf;
use std::process::ExitCode;

use bench::diff::{diff_json, diff_markdown};
use bench::report::Report;
use bench::{runner, suites};
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "bench", about = "Beagl Lichess puzzle benchmark")]
struct Cli {
    #[command(subcommand)]
    command: CommandKind,
}

#[derive(Subcommand)]
enum CommandKind {
    BuildSuites {
        #[arg(long)]
        input: PathBuf,
        #[arg(long)]
        out_dir: PathBuf,
        #[arg(long, default_value_t = 42)]
        seed: u64,
    },
    Run {
        #[arg(long)]
        engine: PathBuf,
        #[arg(long)]
        suite: PathBuf,
        #[arg(long, default_value_t = 50_000)]
        nodes: u64,
        #[arg(long, default_value_t = 1)]
        threads: usize,
        #[arg(long, default_value_t = 16)]
        hash: u32,
        #[arg(long)]
        output: PathBuf,
    },
    Diff {
        #[arg(long)]
        base: PathBuf,
        #[arg(long)]
        candidate: PathBuf,
        #[arg(long)]
        markdown: bool,
    },
}

fn main() -> ExitCode {
    match try_main() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("bench error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn try_main() -> Result<(), Box<dyn Error>> {
    match Cli::parse().command {
        CommandKind::BuildSuites {
            input,
            out_dir,
            seed,
        } => suites::build_suites(&input, &out_dir, seed)?,
        CommandKind::Run {
            engine,
            suite,
            nodes,
            threads,
            hash,
            output,
        } => {
            let report = runner::run_benchmark(&engine, &suite, nodes, threads, hash, &output)?;
            print!("{}", report.to_markdown());
        }
        CommandKind::Diff {
            base,
            candidate,
            markdown,
        } => {
            let base = Report::read_json(&base)?;
            let candidate = Report::read_json(&candidate)?;
            // A refused diff (incompatible budget/suite or mismatched PuzzleId
            // sets) is a clean, explicit error exit — never a panic or a
            // silently misleading diff.
            if markdown {
                print!("{}", diff_markdown(&base, &candidate)?);
            } else {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&diff_json(&base, &candidate)?)?
                );
            }
        }
    }
    Ok(())
}

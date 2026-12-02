use anyhow::Result;
use atoms_packager::{pack, stage, unpack, write_atomic};
use clap::{Parser, Subcommand};
use std::{fs, path::PathBuf, process::ExitCode};

#[derive(Parser)]
#[command(about = "Package precompiled Rust Atoms for a Worker")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Validate the descriptor and Wasm, then package them with the listed SQL.
    Pack {
        descriptor: PathBuf,
        wasm: PathBuf,
        output: PathBuf,
    },
    /// Check the format, digest, descriptor and Wasm without staging.
    Validate { artifact: PathBuf },
    /// Stage one or more artifacts in an installed Worker.
    Stage {
        #[arg(required = true, num_args = 1..)]
        artifacts: Vec<PathBuf>,
        #[arg(long)]
        worker: PathBuf,
        /// Include a generated PHP bundle from the same Worker's src directory.
        #[arg(long)]
        php: Option<PathBuf>,
    },
}

fn run(command: Command) -> Result<()> {
    match command {
        Command::Pack {
            descriptor,
            wasm,
            output,
        } => write_atomic(&output, &pack(&descriptor, &wasm)?),
        Command::Validate { artifact } => {
            unpack(&fs::read(artifact)?)?;
            Ok(())
        }
        Command::Stage {
            artifacts,
            worker,
            php,
        } => stage(&worker, &artifacts, php),
    }
}

fn main() -> ExitCode {
    match run(Cli::parse().command) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let reason = format!("{error:#}");
            eprintln!(
                "{}",
                atoms_wire::catalog("ATOMS-E042", &[("reason", &reason)])
            );
            ExitCode::FAILURE
        }
    }
}

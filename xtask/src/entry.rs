//! The program entry point: parse the command line, run the gate, map the
//! outcome to an exit code.

use std::process::ExitCode;

use anyhow::Result;

use crate::cargo::Cargo;
use crate::cargo::CargoError;
use crate::cli;
use crate::cli::Invocation;
use crate::command::Command;
use crate::commands;

/// Runs one gate and returns the process exit code.
///
/// The binary's root module re-exports this as its entry point, so the root
/// stays a pure non-leaf module.
pub fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match cli::parse(&args) {
        Invocation::Usage => {
            cli::print_usage();
            ExitCode::from(cli::USAGE_EXIT)
        }
        Invocation::Run(command) => match execute(command) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("error: {error:#}");
                let code = error
                    .downcast_ref::<CargoError>()
                    .map_or(1, CargoError::exit_code);
                ExitCode::from(code)
            }
        },
    }
}

/// Creates the runner and dispatches to the gate's function.
fn execute(command: Command) -> Result<()> {
    let cargo = Cargo::new(crate::workspace::root()?);
    match command {
        Command::Fmt => commands::fmt(&cargo),
        Command::Style => commands::style(&cargo),
        Command::Clippy => commands::clippy(&cargo),
        Command::Test => commands::test(&cargo),
        Command::Doc => commands::doc(&cargo),
        Command::Headless => commands::headless(&cargo),
        Command::Check => commands::check(&cargo),
    }
}

//! The command line: parsing a subcommand name and printing the usage text.

use crate::command::Command;

/// Exit code for a missing, unknown or malformed command line.
pub const USAGE_EXIT: u8 = 2;

/// What the command line asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Invocation {
    /// Run this gate.
    Run(Command),
    /// Print the usage summary and exit with [`USAGE_EXIT`].
    Usage,
}

/// Parses the arguments after the program name.
///
/// A missing or unknown subcommand, or anything after a known one, is a usage
/// request; an unknown name is reported to standard error first.
pub fn parse(args: &[String]) -> Invocation {
    let Some(name) = args.first() else {
        return Invocation::Usage;
    };
    let Some(command) = Command::from_name(name) else {
        eprintln!("error: unknown subcommand `{name}`");
        return Invocation::Usage;
    };
    if let Some(extra) = args.get(1) {
        eprintln!("error: unexpected argument `{extra}`");
        return Invocation::Usage;
    }
    Invocation::Run(command)
}

/// Prints the usage summary to standard error.
pub fn print_usage() {
    eprintln!("usage: cargo xtask <command>");
    eprintln!();
    eprintln!("commands:");
    for command in Command::ALL {
        eprintln!("  {:<10}{}", command.name(), command.about());
    }
}

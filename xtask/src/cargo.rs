//! A small runner for cargo invocations.
//!
//! Every command the harness runs goes through [`Cargo`], so the command line
//! is printed before it runs and failures come back as one error type that
//! carries the exit status.

use std::env;
use std::error::Error;
use std::ffi::OsString;
use std::fmt;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;
use std::process::ExitStatus;
use std::process::Stdio;

use anyhow::Context;
use anyhow::Result;

/// Runs cargo in the workspace root.
#[derive(Debug)]
pub struct Cargo {
    executable: OsString,
    workspace_root: PathBuf,
}

impl Cargo {
    /// Creates a runner rooted at `workspace_root`.
    ///
    /// The cargo executable comes from the `CARGO` environment variable when
    /// cargo set it, and falls back to `cargo` from `PATH`.
    #[must_use]
    pub fn new(workspace_root: PathBuf) -> Self {
        let executable = env::var_os("CARGO").unwrap_or_else(|| OsString::from("cargo"));
        Self {
            executable,
            workspace_root,
        }
    }

    /// The workspace root every cargo invocation runs in.
    #[must_use]
    pub fn workspace_root(&self) -> &Path {
        &self.workspace_root
    }

    /// Runs cargo with `args` and `env`, inheriting the terminal.
    ///
    /// Returns [`CargoError`] when cargo exits unsuccessfully.
    pub fn run(&self, args: &[&str], env: &[(&str, &str)]) -> Result<()> {
        println!("$ {}", command_line(args, env));
        let status = self
            .command(args, env)
            .status()
            .with_context(|| format!("could not start `cargo {}`", args.join(" ")))?;
        if !status.success() {
            return Err(CargoError::new(args, env, status).into());
        }
        Ok(())
    }

    /// Runs cargo with `args` and `env` and returns its standard output.
    ///
    /// Standard error stays attached to the terminal so cargo's own message
    /// stays visible, and [`CargoError`] reports the exit status on failure.
    pub fn output(&self, args: &[&str], env: &[(&str, &str)]) -> Result<Vec<u8>> {
        println!("$ {}", command_line(args, env));
        let output = self
            .command(args, env)
            .stderr(Stdio::inherit())
            .output()
            .with_context(|| format!("could not start `cargo {}`", args.join(" ")))?;
        if !output.status.success() {
            return Err(CargoError::new(args, env, output.status).into());
        }
        Ok(output.stdout)
    }

    /// Builds the child process, always in the workspace root.
    fn command(&self, args: &[&str], env: &[(&str, &str)]) -> Command {
        let mut command = Command::new(&self.executable);
        command.args(args).current_dir(&self.workspace_root);
        for &(key, value) in env {
            command.env(key, value);
        }
        command
    }
}

/// A cargo invocation that exited unsuccessfully.
#[derive(Debug)]
pub struct CargoError {
    command: String,
    status: ExitStatus,
}

impl CargoError {
    fn new(args: &[&str], env: &[(&str, &str)], status: ExitStatus) -> Self {
        Self {
            command: command_line(args, env),
            status,
        }
    }

    /// The exit code this failure should propagate.
    ///
    /// A process killed by a signal has no code, so it maps to 1.
    #[must_use]
    pub fn exit_code(&self) -> u8 {
        self.status
            .code()
            .and_then(|code| u8::try_from(code).ok())
            .unwrap_or(1)
    }
}

impl fmt::Display for CargoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "`{}` failed with {}", self.command, self.status)
    }
}

impl Error for CargoError {}

/// Renders a command line the way it is printed and reported: environment
/// assignments first, then the cargo invocation.
fn command_line(args: &[&str], env: &[(&str, &str)]) -> String {
    let assignments: String = env
        .iter()
        .map(|(key, value)| format!("{key}={value:?} "))
        .collect();
    format!("{assignments}cargo {}", args.join(" "))
}

//! Developer tasks for the workspace, run as `cargo xtask <command>`.
//!
//! This crate is the harness behind the project's quality gates: [`Cargo`]
//! runs the toolchain, [`commands`] holds one function per gate, and the alias
//! in `.cargo/config.toml` forwards `cargo xtask` here. Adding a subcommand
//! means a variant in [`Command`], a function in [`commands`], and an arm in
//! `entry::execute`.
//!
//! This file is a non-leaf module: it declares its parts and nothing else.
//!
//! [`Cargo`]: crate::cargo::Cargo
//! [`Command`]: crate::command::Command

#![forbid(unsafe_code)]

mod cargo;
mod cli;
mod command;
mod commands;
mod entry;
mod style;
mod workspace;

pub use entry::main;

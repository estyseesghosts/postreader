//! The MBOX desktop reader library.
//!
//! The binary is a thin entry point; the window and its settings live here so
//! their wiring can be exercised from integration tests without a real
//! desktop session.

#![forbid(unsafe_code)]

pub mod app;
pub mod export;
pub mod reader;
pub mod settings;

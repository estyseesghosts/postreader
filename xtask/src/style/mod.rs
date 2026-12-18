//! The style gate: the repository's Rust style rules, checked over the
//! first-party source with `syn`.
//!
//! This module is a non-leaf: it only declares its parts. [`gate`] walks the
//! scan roots, runs every rule and reports; [`finding`] holds the [`Finding`]
//! type; [`context`] tells a rule where it is in the file. Each rule lives in
//! its own leaf file under [`rules`].

pub mod context;
pub mod finding;
pub mod gate;
pub mod rules;

pub use finding::Finding;
pub use gate::check;

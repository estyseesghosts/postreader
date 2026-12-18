//! The individual style rules.
//!
//! This module is a non-leaf: it only declares its parts. Every rule lives in
//! its own leaf file with a stable `ID` and a `check` function: a parsed file
//! plus its [`FileContext`] go in, findings come out. The gate keeps the list
//! of rules, since registering one is the gate's business.
//!
//! [`FileContext`]: crate::style::context::FileContext

pub mod attribute;
pub mod r01;
pub mod r02;
pub mod r03;
pub mod r04;
pub mod r05;
pub mod r06;
pub mod r07;
pub mod r08;
pub mod r09;
pub mod r10;
#[cfg(test)]
pub mod support;

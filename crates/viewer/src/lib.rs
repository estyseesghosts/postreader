//! Presentation state for the MBOX desktop viewer.
//!
//! This crate turns archive DTOs into display values and owns the interaction
//! state machine the GPUI layer drives. It has no GPUI dependency, so its
//! decisions can be tested headlessly.

#![forbid(unsafe_code)]

pub mod format;
pub mod search;
pub mod session;
pub mod state;

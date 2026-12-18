//! The finding type every rule reports.

use std::path::PathBuf;

/// One style violation: where it is and which rule it breaks.
///
/// Findings sort by path, then line, then column, then rule id, so the report
/// is the same on every run.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Finding {
    /// The file the finding is in, relative to the workspace root.
    pub path: PathBuf,
    /// One-based line of the finding.
    pub line: usize,
    /// One-based column of the finding.
    pub column: usize,
    /// The rule id, such as `R01`.
    pub rule: &'static str,
    /// What is wrong and how to fix it.
    pub message: String,
}

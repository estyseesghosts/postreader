//! Helpers shared by the rule tests.

use std::path::Path;

use anyhow::Result;

use crate::style::context::FileContext;
use crate::style::Finding;

/// Runs `rule` over `source`, as if it were the file at `path`.
pub fn run(
    rule: fn(&syn::File, &FileContext) -> Vec<Finding>,
    path: &str,
    source: &str,
) -> Result<Vec<Finding>> {
    let file = syn::parse_file(source)?;
    let context = FileContext::new(Path::new(path), &file);
    Ok(rule(&file, &context))
}

/// The rule ids of `findings`, in order.
pub fn ids(findings: &[Finding]) -> Vec<&'static str> {
    findings.iter().map(|finding| finding.rule).collect()
}

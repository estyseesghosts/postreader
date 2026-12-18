//! R08: no unstable features.
//!
//! `#![feature(...)]` only compiles on nightly and opts the crate into an
//! unstable language surface. The workspace pins a stable toolchain, so any
//! feature attribute is a finding, tests included.

use syn::visit::Visit;
use syn::Attribute;
use syn::File;

use crate::style::context::FileContext;
use crate::style::Finding;

/// The rule id.
pub const ID: &str = "R08";

/// Checks `file` for `#![feature(...)]`.
pub fn check(file: &File, context: &FileContext) -> Vec<Finding> {
    let mut visitor = FeatureVisitor {
        context,
        findings: Vec::new(),
    };
    visitor.visit_file(file);
    visitor.findings
}

/// Visits every attribute and reports `feature`.
struct FeatureVisitor<'a> {
    context: &'a FileContext,
    findings: Vec<Finding>,
}

impl<'ast> Visit<'ast> for FeatureVisitor<'_> {
    fn visit_attribute(&mut self, node: &'ast Attribute) {
        if node.path().is_ident("feature") {
            let finding = self.context.finding(
                ID,
                path_span(node),
                "unstable feature; the workspace builds on stable Rust",
            );
            self.findings.push(finding);
        }
    }
}

/// The span of an attribute's path.
fn path_span(attribute: &Attribute) -> proc_macro2::Span {
    attribute.path().segments.first().map_or_else(
        || attribute.bracket_token.span.open(),
        |segment| segment.ident.span(),
    )
}

#[cfg(test)]
mod tests {
    use crate::style::rules::support::ids;
    use crate::style::rules::support::run;

    use super::ID;

    /// Runs R08 and returns the rule ids of its findings.
    fn check(source: &str) -> Vec<&'static str> {
        let findings =
            run(super::check, "crates/archive/src/lib.rs", source).expect("the snippet parses");
        assert!(findings.iter().all(|finding| finding.rule == ID));
        ids(&findings)
    }

    #[test]
    fn a_feature_attribute_is_reported() {
        assert_eq!(check("#![feature(let_chains)]\nfn f() {}\n"), [ID]);
    }

    #[test]
    fn several_features_in_one_attribute_are_one_finding() {
        assert_eq!(
            check("#![feature(let_chains, box_patterns)]\nfn f() {}\n"),
            [ID]
        );
    }

    #[test]
    fn a_feature_attribute_in_a_test_module_is_still_reported() {
        assert_eq!(
            check("#[cfg(test)]\nmod tests {\n    #![feature(let_chains)]\n}\n"),
            [ID]
        );
    }

    #[test]
    fn other_inner_attributes_are_allowed() {
        assert!(check("#![forbid(unsafe_code)]\n#![deny(missing_docs)]\n").is_empty());
    }
}

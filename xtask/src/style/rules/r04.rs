//! R04: every `#[allow(...)]` carries a reason.
//!
//! Suppressing a lint is a deliberate exception, so the attribute must say why:
//! `#[allow(clippy::too_many_arguments, reason = "...")]`. Inner attributes
//! (`#![allow(...)]`) count too; `syn`'s visitor reaches both styles.

use proc_macro2::Span;
use syn::visit::Visit;
use syn::Attribute;
use syn::File;

use crate::style::context::FileContext;
use crate::style::rules::attribute;
use crate::style::Finding;

/// The rule id.
pub const ID: &str = "R04";

/// Checks `file` for allows without a reason.
pub fn check(file: &File, context: &FileContext) -> Vec<Finding> {
    let mut visitor = AllowVisitor {
        context,
        findings: Vec::new(),
    };
    visitor.visit_file(file);
    visitor.findings
}

/// Visits every attribute in the file and reports unreasoned allows.
struct AllowVisitor<'a> {
    context: &'a FileContext,
    findings: Vec<Finding>,
}

impl<'ast> Visit<'ast> for AllowVisitor<'_> {
    fn visit_attribute(&mut self, node: &'ast Attribute) {
        if node.path().is_ident("allow") && !attribute::has_name_value(node, "reason") {
            let finding = self.context.finding(
                ID,
                attribute_span(node),
                "`allow` without a reason; add `reason = \"...\"` explaining the exception",
            );
            self.findings.push(finding);
        }
    }
}

/// The span of an attribute's path.
fn attribute_span(attribute: &Attribute) -> Span {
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

    /// Runs R04 and returns the rule ids of its findings.
    fn check(source: &str) -> Vec<&'static str> {
        let findings =
            run(super::check, "crates/archive/src/lib.rs", source).expect("the snippet parses");
        assert!(findings.iter().all(|finding| finding.rule == ID));
        ids(&findings)
    }

    #[test]
    fn an_allow_without_a_reason_is_reported() {
        assert_eq!(
            check("#[allow(clippy::too_many_arguments)]\nfn f() {}\n"),
            [ID]
        );
    }

    #[test]
    fn an_inner_allow_without_a_reason_is_reported() {
        assert_eq!(check("#![allow(dead_code)]\nfn f() {}\n"), [ID]);
    }

    #[test]
    fn an_allow_with_a_reason_is_allowed() {
        assert!(check(
            "#[allow(clippy::too_many_arguments, reason = \"kept for the public constructor\")]\nfn f() {}\n"
        )
        .is_empty());
    }

    #[test]
    fn an_allow_without_arguments_is_reported() {
        assert_eq!(check("#[allow]\nfn f() {}\n"), [ID]);
    }

    #[test]
    fn other_attributes_are_ignored() {
        assert!(check("#[inline]\n#[deprecated = \"use g\"]\nfn f() {}\n").is_empty());
    }

    #[test]
    fn a_reason_outside_an_allow_does_not_count() {
        assert_eq!(
            check("#[allow(dead_code)]\n#[doc = \"reason = none\"]\nfn f() {}\n"),
            [ID]
        );
    }
}

//! R07: `#[rustfmt::skip]` is flagged for review.
//!
//! The guide permits skipping the formatter for manual alignment and generated
//! code, and nothing else. A machine cannot tell those apart, so every skip is
//! a finding for a human to justify or remove.

use syn::visit::Visit;
use syn::Attribute;
use syn::File;

use crate::style::context::FileContext;
use crate::style::Finding;

/// The rule id.
pub const ID: &str = "R07";

/// Checks `file` for `#[rustfmt::skip]`.
pub fn check(file: &File, context: &FileContext) -> Vec<Finding> {
    let mut visitor = SkipVisitor {
        context,
        findings: Vec::new(),
    };
    visitor.visit_file(file);
    visitor.findings
}

/// Visits every attribute and reports `rustfmt::skip`.
struct SkipVisitor<'a> {
    context: &'a FileContext,
    findings: Vec<Finding>,
}

impl<'ast> Visit<'ast> for SkipVisitor<'_> {
    fn visit_attribute(&mut self, node: &'ast Attribute) {
        if is_rustfmt_skip(node) {
            let finding = self.context.finding(
                ID,
                path_span(node),
                "`#[rustfmt::skip]`; keep it only for manual alignment or generated code",
            );
            self.findings.push(finding);
        }
    }
}

/// Whether the attribute is a `rustfmt::skip`.
fn is_rustfmt_skip(attribute: &Attribute) -> bool {
    let path = attribute.path();
    path.segments.len() == 2
        && path.segments[0].ident == "rustfmt"
        && path.segments[1].ident == "skip"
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

    /// Runs R07 and returns the rule ids of its findings.
    fn check(source: &str) -> Vec<&'static str> {
        let findings =
            run(super::check, "crates/archive/src/lib.rs", source).expect("the snippet parses");
        assert!(findings.iter().all(|finding| finding.rule == ID));
        ids(&findings)
    }

    #[test]
    fn a_rustfmt_skip_on_an_item_is_reported() {
        assert_eq!(check("#[rustfmt::skip]\nfn matrix() {}\n"), [ID]);
    }

    #[test]
    fn a_rustfmt_skip_on_a_statement_is_reported() {
        assert_eq!(
            check("fn f() {\n    #[rustfmt::skip]\n    let table = [1, 2];\n}\n"),
            [ID]
        );
    }

    #[test]
    fn an_inner_rustfmt_skip_is_reported() {
        assert_eq!(check("#![rustfmt::skip]\nfn f() {}\n"), [ID]);
    }

    #[test]
    fn other_rustfmt_attributes_are_allowed() {
        assert!(check("#[rustfmt::cfg(\"foo\")]\nfn f() {}\n").is_empty());
    }

    #[test]
    fn a_skip_from_another_namespace_is_allowed() {
        assert!(check("#[serde::skip]\nfn f() {}\n").is_empty());
    }
}

//! R05: public enums are `#[non_exhaustive]`.
//!
//! An enum in the public API can grow variants, and `#[non_exhaustive]`
//! keeps that from breaking downstream matches. Private enums stay free to
//! change inside the crate.

use syn::visit::Visit;
use syn::Attribute;
use syn::File;
use syn::ItemEnum;
use syn::Visibility;

use crate::style::context::FileContext;
use crate::style::Finding;

/// The rule id.
pub const ID: &str = "R05";

/// Checks `file` for public enums without `#[non_exhaustive]`.
pub fn check(file: &File, context: &FileContext) -> Vec<Finding> {
    let mut visitor = EnumVisitor {
        context,
        findings: Vec::new(),
    };
    visitor.visit_file(file);
    visitor.findings
}

/// Visits every enum and reports public ones that are exhaustive.
struct EnumVisitor<'a> {
    context: &'a FileContext,
    findings: Vec<Finding>,
}

impl<'ast> Visit<'ast> for EnumVisitor<'_> {
    fn visit_item_enum(&mut self, node: &'ast ItemEnum) {
        let public = matches!(node.vis, Visibility::Public(_));
        if public && !has_attribute(&node.attrs, "non_exhaustive") {
            let finding = self.context.finding(
                ID,
                node.ident.span(),
                format!("public enum `{}` is not `#[non_exhaustive]`", node.ident),
            );
            self.findings.push(finding);
        }
        syn::visit::visit_item_enum(self, node);
    }
}

/// Whether any attribute has the given path.
fn has_attribute(attrs: &[Attribute], name: &str) -> bool {
    attrs
        .iter()
        .any(|attribute| attribute.path().is_ident(name))
}

#[cfg(test)]
mod tests {
    use crate::style::rules::support::ids;
    use crate::style::rules::support::run;

    use super::ID;

    /// Runs R05 and returns the rule ids of its findings.
    fn check(source: &str) -> Vec<&'static str> {
        let findings =
            run(super::check, "crates/archive/src/lib.rs", source).expect("the snippet parses");
        assert!(findings.iter().all(|finding| finding.rule == ID));
        ids(&findings)
    }

    #[test]
    fn a_public_enum_without_non_exhaustive_is_reported() {
        assert_eq!(check("pub enum Shape { Circle, Square }\n"), [ID]);
    }

    #[test]
    fn a_public_enum_with_non_exhaustive_is_allowed() {
        assert!(check("#[non_exhaustive]\npub enum Shape { Circle, Square }\n").is_empty());
    }

    #[test]
    fn a_private_enum_is_allowed() {
        assert!(check("enum Shape { Circle, Square }\n").is_empty());
    }

    #[test]
    fn a_crate_visible_enum_is_allowed() {
        assert!(check("pub(crate) enum Shape { Circle, Square }\n").is_empty());
    }

    #[test]
    fn a_public_enum_with_other_attributes_is_still_reported() {
        assert_eq!(
            check("#[derive(Clone, Copy)]\npub enum Shape { Circle, Square }\n"),
            [ID]
        );
    }
}

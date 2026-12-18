//! R10: non-leaf modules hold only structure.
//!
//! A file that declares an external module (`mod x;`) is a non-leaf module:
//! it routes, it does not implement. Its items must be `mod` declarations,
//! `use` items and attributes; a fn, struct, enum, impl, const, trait, static,
//! type or macro definition belongs in a leaf file.

use syn::visit::Visit;
use syn::File;
use syn::Item;

use crate::style::context::FileContext;
use crate::style::Finding;

/// The rule id.
pub const ID: &str = "R10";

/// Checks `file` for implementation items in a non-leaf module.
pub fn check(file: &File, context: &FileContext) -> Vec<Finding> {
    if !context.declares_external_module() {
        return Vec::new();
    }
    let mut visitor = PurityVisitor {
        context,
        findings: Vec::new(),
    };
    visitor.visit_file(file);
    visitor.findings
}

/// Visits every item and reports implementations in a non-leaf module.
struct PurityVisitor<'a> {
    context: &'a FileContext,
    findings: Vec<Finding>,
}

impl<'ast> Visit<'ast> for PurityVisitor<'_> {
    fn visit_item(&mut self, node: &'ast Item) {
        let (kind, span) = match node {
            Item::Fn(item) => ("function", Some(item.sig.ident.span())),
            Item::Struct(item) => ("struct", Some(item.ident.span())),
            Item::Enum(item) => ("enum", Some(item.ident.span())),
            Item::Impl(item) => ("impl block", Some(item.impl_token.span)),
            Item::Const(item) => ("constant", Some(item.ident.span())),
            Item::Trait(item) => ("trait", Some(item.ident.span())),
            Item::Static(item) => ("static", Some(item.ident.span())),
            Item::Type(item) => ("type alias", Some(item.ident.span())),
            Item::Macro(item) => ("macro", item.ident.as_ref().map(|ident| ident.span())),
            _ => ("", None),
        };
        if let Some(span) = span {
            let finding = self.context.finding(
                ID,
                span,
                format!("`{kind}` in a non-leaf module; move implementations to a leaf file"),
            );
            self.findings.push(finding);
        }
        syn::visit::visit_item(self, node);
    }
}

#[cfg(test)]
mod tests {
    use crate::style::rules::support::ids;
    use crate::style::rules::support::run;

    use super::ID;

    /// Runs R10 and returns the rule ids of its findings.
    fn check(source: &str) -> Vec<&'static str> {
        let findings =
            run(super::check, "crates/archive/src/lib.rs", source).expect("the snippet parses");
        assert!(findings.iter().all(|finding| finding.rule == ID));
        ids(&findings)
    }

    #[test]
    fn a_function_in_a_non_leaf_module_is_reported() {
        assert_eq!(check("mod row;\nfn helper() {}\n"), [ID]);
    }

    #[test]
    fn every_kind_of_implementation_is_reported() {
        assert_eq!(
            check(
                "mod row;\nstruct S;\nenum E { A }\nimpl S {}\nconst C: u8 = 0;\ntrait T {}\nstatic X: u8 = 0;\ntype Y = u8;\nmacro_rules! m { () => {} }\n"
            ),
            [ID, ID, ID, ID, ID, ID, ID, ID]
        );
    }

    #[test]
    fn a_leaf_file_may_hold_anything() {
        assert!(check("fn helper() {}\nstruct S;\nimpl S {}\n").is_empty());
    }

    #[test]
    fn a_non_leaf_module_of_declarations_and_uses_is_allowed() {
        assert!(check(
            "mod row;\npub mod access;\nuse crate::row::Row;\npub use access::ArchiveReader;\n"
        )
        .is_empty());
    }

    #[test]
    fn an_inline_module_counts_as_a_declaration() {
        assert!(check("mod helpers {\n    pub fn f() {}\n}\n").is_empty());
    }

    #[test]
    fn a_macro_invocation_at_module_level_is_not_a_definition() {
        assert!(check("mod row;\nrow::define!();\n").is_empty());
    }
}

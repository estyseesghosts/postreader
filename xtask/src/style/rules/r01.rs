//! R01: no glob imports.
//!
//! The guide allows a few globs by discretion: `use super::*` in inline
//! modules, and `pub use submodule::*` from a non-leaf module. Here the first
//! is allowed only inside test context, and the second only in a file that
//! declares an external module. Every other glob is reported.

use syn::visit::Visit;
use syn::File;
use syn::ItemUse;
use syn::UseGlob;
use syn::UseTree;
use syn::Visibility;

use crate::style::context::FileContext;
use crate::style::Finding;

/// The rule id.
pub const ID: &str = "R01";

/// Checks `file` for glob imports.
pub fn check(file: &File, context: &FileContext) -> Vec<Finding> {
    let mut visitor = GlobVisitor {
        context,
        findings: Vec::new(),
    };
    visitor.visit_file(file);
    visitor.findings
}

/// Visits every `use` item and reports disallowed globs.
struct GlobVisitor<'a> {
    context: &'a FileContext,
    findings: Vec<Finding>,
}

impl<'ast> Visit<'ast> for GlobVisitor<'_> {
    fn visit_item_use(&mut self, node: &'ast ItemUse) {
        if let Some(glob) = find_glob(&node.tree) {
            if !self.allowed(node, glob) {
                let finding = self.context.finding(
                    ID,
                    glob.star_token.span,
                    "glob import; import the names you use explicitly",
                );
                self.findings.push(finding);
            }
        }
        syn::visit::visit_item_use(self, node);
    }
}

impl GlobVisitor<'_> {
    /// Whether `glob` in `item` is one of the permitted globs.
    ///
    /// Test context may glob freely, as `use super::*` in an inline test
    /// module. Outside tests, only a public re-export from a non-leaf module
    /// is allowed, which is how a module exposes its leaf files.
    fn allowed(&self, item: &ItemUse, glob: &UseGlob) -> bool {
        if self.context.is_test(glob.star_token.span) {
            return true;
        }
        let public = matches!(item.vis, Visibility::Public(_));
        public && self.context.declares_external_module()
    }
}

/// Returns the first glob in a use tree.
fn find_glob(tree: &UseTree) -> Option<&UseGlob> {
    match tree {
        UseTree::Path(path) => find_glob(&path.tree),
        UseTree::Name(_) | UseTree::Rename(_) => None,
        UseTree::Glob(glob) => Some(glob),
        UseTree::Group(group) => group.items.iter().find_map(find_glob),
    }
}

#[cfg(test)]
mod tests {
    use crate::style::rules::support::ids;
    use crate::style::rules::support::run;

    use super::ID;

    /// Runs R01 and returns the rule ids of its findings.
    fn check(path: &str, source: &str) -> Vec<&'static str> {
        let findings = run(super::check, path, source).expect("the snippet parses");
        assert!(findings.iter().all(|finding| finding.rule == ID));
        ids(&findings)
    }

    #[test]
    fn a_plain_glob_is_reported() {
        assert_eq!(
            check("crates/desktop/src/app.rs", "use gpui::prelude::*;\n"),
            [ID]
        );
    }

    #[test]
    fn a_glob_inside_a_use_group_is_reported() {
        assert_eq!(
            check("crates/archive/src/lib.rs", "use crate::row::{Row, *};\n"),
            [ID]
        );
    }

    #[test]
    fn explicit_imports_are_allowed() {
        assert!(check(
            "crates/archive/src/lib.rs",
            "use crate::row::Row;\nuse std::path::Path;\n"
        )
        .is_empty());
    }

    #[test]
    fn super_glob_is_allowed_inside_a_test_module() {
        assert!(check(
            "crates/archive/src/body.rs",
            "#[cfg(test)]\nmod tests {\n    use super::*;\n}\n"
        )
        .is_empty());
    }

    #[test]
    fn super_glob_is_allowed_in_a_named_tests_module() {
        assert!(check(
            "crates/viewer/src/format.rs",
            "mod tests {\n    use super::*;\n}\n"
        )
        .is_empty());
    }

    #[test]
    fn super_glob_outside_tests_is_reported() {
        assert_eq!(check("crates/archive/src/body.rs", "use super::*;\n"), [ID]);
    }

    #[test]
    fn a_glob_in_an_inline_non_test_module_is_reported() {
        assert_eq!(
            check(
                "crates/archive/src/body.rs",
                "mod helpers {\n    use super::*;\n}\n"
            ),
            [ID]
        );
    }

    #[test]
    fn a_glob_in_an_integration_test_file_is_allowed() {
        assert!(check("crates/archive/tests/export.rs", "use mbox_archive::*;\n").is_empty());
    }

    #[test]
    fn a_pub_glob_in_a_non_leaf_file_is_allowed() {
        assert!(check("crates/archive/src/lib.rs", "mod row;\npub use row::*;\n").is_empty());
    }

    #[test]
    fn a_pub_glob_without_external_modules_is_reported() {
        assert_eq!(
            check("crates/archive/src/lib.rs", "pub use row::*;\n"),
            [ID]
        );
    }
}

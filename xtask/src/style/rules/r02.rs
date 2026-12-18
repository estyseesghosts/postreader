//! R02: a `use` statement imports items from one module.
//!
//! `use foo::{Bar, baz::Baz};` mixes two modules in one statement. Split it
//! into one statement per module. Globs are R01's business, so a `{...}` that
//! only contains names, renames and globs passes.

use syn::visit::Visit;
use syn::File;
use syn::UseTree;

use crate::style::context::FileContext;
use crate::style::Finding;

/// The rule id.
pub const ID: &str = "R02";

/// Checks `file` for nested paths inside use groups.
pub fn check(file: &File, context: &FileContext) -> Vec<Finding> {
    let mut visitor = GroupVisitor {
        context,
        findings: Vec::new(),
    };
    visitor.visit_file(file);
    visitor.findings
}

/// Visits every `use` item and reports paths nested in a group.
struct GroupVisitor<'a> {
    context: &'a FileContext,
    findings: Vec<Finding>,
}

impl<'ast> Visit<'ast> for GroupVisitor<'_> {
    fn visit_item_use(&mut self, node: &'ast syn::ItemUse) {
        collect(&node.tree, self.context, &mut self.findings);
        syn::visit::visit_item_use(self, node);
    }
}

/// Reports every `UseTree::Path` directly inside a group in `tree`.
fn collect(tree: &UseTree, context: &FileContext, findings: &mut Vec<Finding>) {
    match tree {
        UseTree::Path(path) => collect(&path.tree, context, findings),
        UseTree::Group(group) => {
            for item in &group.items {
                if let UseTree::Path(nested) = item {
                    let finding = context.finding(
                        ID,
                        nested.ident.span(),
                        format!(
                            "`{}` is nested inside a use group; import it from its own module",
                            quote_path(nested)
                        ),
                    );
                    findings.push(finding);
                }
                collect(item, context, findings);
            }
        }
        UseTree::Name(_) | UseTree::Rename(_) | UseTree::Glob(_) => {}
    }
}

/// Renders a nested path for the message, as in `baz::Baz`.
fn quote_path(path: &syn::UsePath) -> String {
    let tail = match &*path.tree {
        UseTree::Path(inner) => quote_path(inner),
        UseTree::Name(name) => name.ident.to_string(),
        UseTree::Rename(rename) => rename.ident.to_string(),
        UseTree::Glob(_) => "*".to_owned(),
        UseTree::Group(_) => "{...}".to_owned(),
    };
    format!("{}::{tail}", path.ident)
}

#[cfg(test)]
mod tests {
    use crate::style::rules::support::ids;
    use crate::style::rules::support::run;

    use super::ID;

    /// Runs R02 and returns the rule ids of its findings.
    fn check(source: &str) -> Vec<&'static str> {
        let findings =
            run(super::check, "crates/archive/src/lib.rs", source).expect("the snippet parses");
        assert!(findings.iter().all(|finding| finding.rule == ID));
        ids(&findings)
    }

    #[test]
    fn a_path_inside_a_group_is_reported() {
        assert_eq!(check("use foo::{Bar, baz::Baz};\n"), [ID]);
    }

    #[test]
    fn a_path_nested_deeper_is_reported() {
        assert_eq!(check("use foo::{bar::{Baz, Qux}};\n"), [ID]);
    }

    #[test]
    fn one_module_per_statement_is_allowed() {
        assert!(check("use foo::Bar;\nuse foo::baz::Baz;\n").is_empty());
    }

    #[test]
    fn a_group_of_names_from_one_module_is_allowed() {
        assert!(check("use foo::bar::{Baz, Qux};\n").is_empty());
    }

    #[test]
    fn a_glob_inside_a_group_is_left_to_r01() {
        assert!(check("use foo::{Bar, *};\n").is_empty());
    }

    #[test]
    fn a_rename_inside_a_group_is_allowed() {
        assert!(check("use foo::{Bar, Baz as Qux};\n").is_empty());
    }
}

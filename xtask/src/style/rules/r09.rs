//! R09: no `panic::catch_unwind`.
//!
//! Catching a panic hides a broken invariant behind control flow. Let the
//! process fail loudly, or model the failure as a `Result` in the first place.

use syn::visit::Visit;
use syn::Expr;
use syn::ExprCall;
use syn::File;
use syn::Path;

use crate::style::context::FileContext;
use crate::style::Finding;

/// The rule id.
pub const ID: &str = "R09";

/// Checks `file` for calls to `catch_unwind`.
pub fn check(file: &File, context: &FileContext) -> Vec<Finding> {
    let mut visitor = CatchVisitor {
        context,
        findings: Vec::new(),
    };
    visitor.visit_file(file);
    visitor.findings
}

/// Visits every call and reports those whose path ends in `catch_unwind`.
struct CatchVisitor<'a> {
    context: &'a FileContext,
    findings: Vec<Finding>,
}

impl<'ast> Visit<'ast> for CatchVisitor<'_> {
    fn visit_expr_call(&mut self, node: &'ast ExprCall) {
        if let Expr::Path(function) = &*node.func {
            if ends_with_catch_unwind(&function.path) {
                let span = function.path.segments.last().map_or_else(
                    || node.paren_token.span.open(),
                    |segment| segment.ident.span(),
                );
                let finding = self.context.finding(
                    ID,
                    span,
                    "`catch_unwind`; handle the failure instead of catching the panic",
                );
                self.findings.push(finding);
            }
        }
        syn::visit::visit_expr_call(self, node);
    }
}

/// Whether the path's last segment is `catch_unwind`.
fn ends_with_catch_unwind(path: &Path) -> bool {
    path.segments
        .last()
        .is_some_and(|segment| segment.ident == "catch_unwind")
}

#[cfg(test)]
mod tests {
    use crate::style::rules::support::ids;
    use crate::style::rules::support::run;

    use super::ID;

    /// Runs R09 and returns the rule ids of its findings.
    fn check(source: &str) -> Vec<&'static str> {
        let findings =
            run(super::check, "crates/archive/src/lib.rs", source).expect("the snippet parses");
        assert!(findings.iter().all(|finding| finding.rule == ID));
        ids(&findings)
    }

    #[test]
    fn a_qualified_catch_unwind_is_reported() {
        assert_eq!(
            check("fn f() { let result = std::panic::catch_unwind(|| 1); }\n"),
            [ID]
        );
    }

    #[test]
    fn an_imported_catch_unwind_is_reported() {
        assert_eq!(
            check("use std::panic::catch_unwind;\nfn f() { catch_unwind(|| 1); }\n"),
            [ID]
        );
    }

    #[test]
    fn a_catch_unwind_in_a_test_module_is_still_reported() {
        assert_eq!(
            check("#[cfg(test)]\nmod tests {\n    fn f() { std::panic::catch_unwind(|| 1); }\n}\n"),
            [ID]
        );
    }

    #[test]
    fn a_mention_without_a_call_is_allowed() {
        assert!(check("fn f() -> fn(_) -> _ { std::panic::catch_unwind }\n").is_empty());
    }

    #[test]
    fn a_call_to_another_panic_helper_is_allowed() {
        assert!(check("fn f() { std::panic::set_hook(Box::new(|_| {})); }\n").is_empty());
    }
}

//! R03: no panic paths outside tests.
//!
//! A bare `unwrap()` or `expect(...)` panics, and the workspace forbids panic
//! paths in production code. Test code may use both for assertions and
//! fixtures, so this rule skips anything in test context.

use syn::visit::Visit;
use syn::Expr;
use syn::ExprCall;
use syn::ExprMethodCall;
use syn::File;

use crate::style::context::FileContext;
use crate::style::Finding;

/// The rule id.
pub const ID: &str = "R03";

/// Checks `file` for `unwrap` and `expect` calls outside tests.
pub fn check(file: &File, context: &FileContext) -> Vec<Finding> {
    let mut visitor = PanicVisitor {
        context,
        findings: Vec::new(),
    };
    visitor.visit_file(file);
    visitor.findings
}

/// Visits every call and reports `unwrap` and `expect`.
struct PanicVisitor<'a> {
    context: &'a FileContext,
    findings: Vec<Finding>,
}

impl PanicVisitor<'_> {
    /// Records a finding for `span` unless it is test code.
    fn report(&mut self, name: &str, span: proc_macro2::Span) {
        if self.context.is_test(span) {
            return;
        }
        let message = format!("`{name}` panics; propagate the error or match on the value instead");
        let finding = self.context.finding(ID, span, message);
        self.findings.push(finding);
    }
}

impl<'ast> Visit<'ast> for PanicVisitor<'_> {
    fn visit_expr_method_call(&mut self, node: &'ast ExprMethodCall) {
        let name = node.method.to_string();
        if name == "unwrap" || name == "expect" {
            self.report(&name, node.method.span());
        }
        syn::visit::visit_expr_method_call(self, node);
    }

    fn visit_expr_call(&mut self, node: &'ast ExprCall) {
        if let Expr::Path(function) = &*node.func {
            if let Some(segment) = function.path.segments.last() {
                let name = segment.ident.to_string();
                if name == "unwrap" || name == "expect" {
                    self.report(&name, segment.ident.span());
                }
            }
        }
        syn::visit::visit_expr_call(self, node);
    }
}

#[cfg(test)]
mod tests {
    use crate::style::rules::support::ids;
    use crate::style::rules::support::run;

    use super::ID;

    /// Runs R03 and returns the rule ids of its findings.
    fn check(path: &str, source: &str) -> Vec<&'static str> {
        let findings = run(super::check, path, source).expect("the snippet parses");
        assert!(findings.iter().all(|finding| finding.rule == ID));
        ids(&findings)
    }

    #[test]
    fn unwrap_is_reported() {
        assert_eq!(
            check(
                "crates/archive/src/source.rs",
                "fn f() { let x = g().unwrap(); }\n"
            ),
            [ID]
        );
    }

    #[test]
    fn expect_is_reported() {
        assert_eq!(
            check(
                "crates/archive/src/source.rs",
                "fn f() { let x = g().expect(\"proven\"); }\n"
            ),
            [ID]
        );
    }

    #[test]
    fn an_associated_function_call_is_reported() {
        assert_eq!(
            check(
                "crates/archive/src/source.rs",
                "fn f() { let x = Option::unwrap(y); }\n"
            ),
            [ID]
        );
    }

    #[test]
    fn both_calls_in_one_expression_are_reported() {
        assert_eq!(
            check(
                "crates/archive/src/source.rs",
                "fn f() { let x = g().unwrap().expect(\"proven\"); }\n"
            ),
            [ID, ID]
        );
    }

    #[test]
    fn a_call_inside_a_cfg_test_module_is_allowed() {
        assert!(check(
            "crates/archive/src/source.rs",
            "#[cfg(test)]\nmod tests {\n    fn fixture() { let x = g().unwrap(); }\n}\n"
        )
        .is_empty());
    }

    #[test]
    fn a_call_in_an_integration_test_file_is_allowed() {
        assert!(check(
            "crates/archive/tests/source.rs",
            "fn f() { g().unwrap(); }\n"
        )
        .is_empty());
    }

    #[test]
    fn error_propagation_is_allowed() {
        assert!(check(
            "crates/archive/src/source.rs",
            "fn f() -> Result<()> { let x = g()?; Ok(()) }\n"
        )
        .is_empty());
    }

    #[test]
    fn a_method_merely_named_like_one_is_not_reported() {
        assert!(check(
            "crates/archive/src/source.rs",
            "fn f() { let x = g().unwrap_or(0); let y = g().expect_err(\"e\"); }\n"
        )
        .is_empty());
    }
}

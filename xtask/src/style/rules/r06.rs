//! R06: no tuple structs with more than one field.
//!
//! `struct Foo(A, B);` reads as `.0` and `.1` at every use site. A newtype
//! (`struct Foo(A);`) is fine; two or more unnamed fields should have names.

use syn::visit::Visit;
use syn::Fields;
use syn::File;
use syn::ItemStruct;

use crate::style::context::FileContext;
use crate::style::Finding;

/// The rule id.
pub const ID: &str = "R06";

/// Checks `file` for multi-field tuple structs.
pub fn check(file: &File, context: &FileContext) -> Vec<Finding> {
    let mut visitor = TupleVisitor {
        context,
        findings: Vec::new(),
    };
    visitor.visit_file(file);
    visitor.findings
}

/// Visits every struct and reports tuple structs with several fields.
struct TupleVisitor<'a> {
    context: &'a FileContext,
    findings: Vec<Finding>,
}

impl<'ast> Visit<'ast> for TupleVisitor<'_> {
    fn visit_item_struct(&mut self, node: &'ast ItemStruct) {
        if let Fields::Unnamed(fields) = &node.fields {
            if fields.unnamed.len() > 1 {
                let finding = self.context.finding(
                    ID,
                    node.ident.span(),
                    format!(
                        "tuple struct `{}` has {} unnamed fields; name them",
                        node.ident,
                        fields.unnamed.len()
                    ),
                );
                self.findings.push(finding);
            }
        }
        syn::visit::visit_item_struct(self, node);
    }
}

#[cfg(test)]
mod tests {
    use crate::style::rules::support::ids;
    use crate::style::rules::support::run;

    use super::ID;

    /// Runs R06 and returns the rule ids of its findings.
    fn check(source: &str) -> Vec<&'static str> {
        let findings =
            run(super::check, "crates/archive/src/lib.rs", source).expect("the snippet parses");
        assert!(findings.iter().all(|finding| finding.rule == ID));
        ids(&findings)
    }

    #[test]
    fn a_two_field_tuple_struct_is_reported() {
        assert_eq!(check("struct Point(f64, f64);\n"), [ID]);
    }

    #[test]
    fn a_generic_tuple_struct_with_several_fields_is_reported() {
        assert_eq!(check("pub struct Pair<A, B>(A, B, u8);\n"), [ID]);
    }

    #[test]
    fn a_newtype_is_allowed() {
        assert!(check("pub struct UserId(u64);\n").is_empty());
    }

    #[test]
    fn a_named_field_struct_is_allowed() {
        assert!(check("struct Point { x: f64, y: f64 }\n").is_empty());
    }

    #[test]
    fn a_unit_struct_is_allowed() {
        assert!(check("struct Marker;\n").is_empty());
    }
}

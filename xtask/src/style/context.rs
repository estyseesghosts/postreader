//! Per-file context shared by the style rules.
//!
//! A rule sees one parsed file plus a [`FileContext`]: the file's display
//! path, whether it is test code, and whether it is a non-leaf module. Test
//! context is positional: the context records the byte range of every inline
//! module marked `#[cfg(test)]` or named `tests`, so a rule can ask whether a
//! span sits inside one.

use std::ops::Range;
use std::path::Path;
use std::path::PathBuf;

use proc_macro2::Span;
use syn::File;
use syn::Item;
use syn::ItemMod;

use crate::style::rules::attribute;
use crate::style::Finding;

/// Everything a rule needs to know about the file it is checking.
#[derive(Debug)]
pub struct FileContext {
    /// The path findings are reported against, relative to the workspace root.
    path: PathBuf,
    /// Whether the whole file is test code, as in `tests/` or `examples/`.
    test_file: bool,
    /// Byte ranges covered by inline test modules.
    test_ranges: Vec<Range<usize>>,
    /// Whether the file's root module declares an external module.
    declares_external_module: bool,
}

impl FileContext {
    /// Builds the context for `file`, which was read from `path`.
    pub fn new(path: &Path, file: &File) -> Self {
        let mut stack = ModuleStack::default();
        let mut test_ranges = Vec::new();
        collect_test_ranges(&file.items, &mut stack, &mut test_ranges);
        let declares_external_module = file
            .items
            .iter()
            .any(|item| matches!(item, Item::Mod(module) if module.content.is_none()));
        Self {
            path: path.to_path_buf(),
            test_file: is_test_file(path),
            test_ranges,
            declares_external_module,
        }
    }

    /// Whether `span` is test code.
    ///
    /// Test code is a file under `tests/` or `examples/`, or anything inside an
    /// inline module marked `#[cfg(test)]` or named `tests`.
    pub fn is_test(&self, span: Span) -> bool {
        if self.test_file {
            return true;
        }
        let range = span.byte_range();
        self.test_ranges
            .iter()
            .any(|test| test.start <= range.start && range.start < test.end)
    }

    /// Whether the file's root module declares at least one external module.
    pub fn declares_external_module(&self) -> bool {
        self.declares_external_module
    }

    /// Builds a finding at `span` for `rule`.
    pub fn finding(&self, rule: &'static str, span: Span, message: impl Into<String>) -> Finding {
        let start = span.start();
        Finding {
            path: self.path.clone(),
            line: start.line,
            column: start.column + 1,
            rule,
            message: message.into(),
        }
    }
}

/// The inline modules enclosing the item being visited.
#[derive(Debug, Default)]
pub struct ModuleStack {
    /// One flag per enclosing inline module: whether it is test code.
    frames: Vec<bool>,
}

impl ModuleStack {
    /// Enters `module`.
    pub fn push(&mut self, module: &ItemMod) {
        self.frames.push(is_test_module(module));
    }

    /// Leaves the innermost module.
    pub fn pop(&mut self) {
        self.frames.pop();
    }

    /// Whether the innermost module or one of its ancestors is test code.
    pub fn in_test(&self) -> bool {
        self.frames.iter().any(|frame| *frame)
    }
}

/// Whether `path` lies under a `tests` or `examples` directory.
fn is_test_file(path: &Path) -> bool {
    path.components()
        .any(|component| component.as_os_str() == "tests" || component.as_os_str() == "examples")
}

/// Whether `module` is an inline module that holds test code.
fn is_test_module(module: &ItemMod) -> bool {
    module.ident == "tests"
        || module.attrs.iter().any(|attribute| {
            attribute.path().is_ident("cfg") && attribute::mentions_ident(attribute, "test")
        })
}

/// Records the byte range of every inline test module in `items`.
fn collect_test_ranges(items: &[Item], stack: &mut ModuleStack, ranges: &mut Vec<Range<usize>>) {
    for item in items {
        let Item::Mod(module) = item else {
            continue;
        };
        stack.push(module);
        if let Some((brace, inner)) = &module.content {
            if stack.in_test() {
                let span = brace.span;
                ranges.push(span.open().byte_range().start..span.close().byte_range().end);
            }
            collect_test_ranges(inner, stack, ranges);
        }
        stack.pop();
    }
}

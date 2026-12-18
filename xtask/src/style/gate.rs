//! Walking the first-party source, running every rule and reporting.

use std::fs;
use std::path::Path;
use std::path::PathBuf;

use anyhow::Context;
use anyhow::Result;
use walkdir::WalkDir;

use crate::style::context::FileContext;
use crate::style::rules;
use crate::style::Finding;

/// Directories the scan never enters, wherever they appear.
const SKIPPED_DIRECTORIES: [&str; 5] = ["vendor", "target", ".git", ".jj", "dist"];

/// The first-party trees the style gate checks.
const SCAN_ROOTS: [&str; 8] = [
    "crates/archive/src",
    "crates/archive/tests",
    "crates/archive/examples",
    "crates/viewer/src",
    "crates/viewer/tests",
    "crates/desktop/src",
    "crates/desktop/tests",
    "xtask/src",
];

/// One rule: its id and its checker.
struct Rule {
    /// The stable id, such as `R01`.
    id: &'static str,
    /// The checker: a parsed file and its context go in, findings come out.
    check: fn(&syn::File, &FileContext) -> Vec<Finding>,
}

/// Every rule, in id order.
const RULES: [Rule; 10] = [
    Rule {
        id: rules::r01::ID,
        check: rules::r01::check,
    },
    Rule {
        id: rules::r02::ID,
        check: rules::r02::check,
    },
    Rule {
        id: rules::r03::ID,
        check: rules::r03::check,
    },
    Rule {
        id: rules::r04::ID,
        check: rules::r04::check,
    },
    Rule {
        id: rules::r05::ID,
        check: rules::r05::check,
    },
    Rule {
        id: rules::r06::ID,
        check: rules::r06::check,
    },
    Rule {
        id: rules::r07::ID,
        check: rules::r07::check,
    },
    Rule {
        id: rules::r08::ID,
        check: rules::r08::check,
    },
    Rule {
        id: rules::r09::ID,
        check: rules::r09::check,
    },
    Rule {
        id: rules::r10::ID,
        check: rules::r10::check,
    },
];

/// Checks every first-party source file under `root` and prints the report.
///
/// Returns the number of findings; the caller decides the exit code.
pub fn check(root: &Path) -> Result<usize> {
    let mut findings = Vec::new();
    let mut files = 0;
    for path in source_files(root)? {
        let display = display_path(root, &path)?;
        let source = fs::read_to_string(&path)
            .with_context(|| format!("could not read {}", display.display()))?;
        findings.extend(check_source(&display, &source)?);
        files += 1;
    }
    findings.sort();
    report(&findings, files);
    Ok(findings.len())
}

/// Runs every rule over `source`, as if it were the file at `path`.
pub fn check_source(path: &Path, source: &str) -> Result<Vec<Finding>> {
    let file = syn::parse_file(source)
        .with_context(|| format!("could not parse {} as Rust", path.display()))?;
    let context = FileContext::new(path, &file);
    let mut findings = Vec::new();
    for rule in RULES {
        findings.extend((rule.check)(&file, &context));
    }
    findings.sort();
    Ok(findings)
}

/// Prints the findings, then the summary line with a count per rule.
fn report(findings: &[Finding], files: usize) {
    for finding in findings {
        println!(
            "{}:{}:{}: [{}] {}",
            finding.path.display(),
            finding.line,
            finding.column,
            finding.rule,
            finding.message
        );
    }
    if findings.is_empty() {
        println!("style check passed");
        return;
    }
    let counts: Vec<String> = RULES
        .iter()
        .filter_map(|rule| {
            let count = findings
                .iter()
                .filter(|finding| finding.rule == rule.id)
                .count();
            (count > 0).then(|| format!("{} {count}", rule.id))
        })
        .collect();
    println!(
        "{} findings in {files} files ({})",
        findings.len(),
        counts.join(", ")
    );
}

/// Every `.rs` file under the scan roots that exist, sorted.
fn source_files(root: &Path) -> Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    for scan_root in SCAN_ROOTS {
        let directory = root.join(scan_root);
        if !directory.is_dir() {
            continue;
        }
        for entry in WalkDir::new(&directory)
            .sort_by_file_name()
            .into_iter()
            .filter_entry(|entry| !is_skipped(entry.file_name().to_str()))
        {
            let entry = entry.with_context(|| format!("could not walk {}", directory.display()))?;
            if entry.file_type().is_file()
                && entry.path().extension().is_some_and(|ext| ext == "rs")
            {
                paths.push(entry.into_path());
            }
        }
    }
    paths.sort();
    Ok(paths)
}

/// Whether a directory name is on the skip list.
fn is_skipped(name: Option<&str>) -> bool {
    name.is_some_and(|name| SKIPPED_DIRECTORIES.contains(&name))
}

/// The path as it is printed: relative to the root, with `/` separators.
fn display_path(root: &Path, path: &Path) -> Result<PathBuf> {
    let relative = path
        .strip_prefix(root)
        .with_context(|| format!("{} is not below {}", path.display(), root.display()))?;
    let text: Vec<String> = relative
        .components()
        .map(|component| component.as_os_str().to_string_lossy().into_owned())
        .collect();
    Ok(PathBuf::from(text.join("/")))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::check_source;

    /// Runs the whole gate over `source`, as the file at `path`.
    fn check(path: &str, source: &str) -> Vec<(&'static str, usize, usize)> {
        let findings = check_source(Path::new(path), source).expect("the snippet parses");
        findings
            .into_iter()
            .map(|finding| (finding.rule, finding.line, finding.column))
            .collect()
    }

    #[test]
    fn a_clean_file_passes() {
        assert!(check(
            "crates/archive/src/clean.rs",
            "//! A clean module.\n\nuse std::path::Path;\n\n/// Returns the path.\npub fn path() -> &'static Path {\n    Path::new(\".\")\n}\n"
        )
        .is_empty());
    }

    #[test]
    fn findings_come_back_sorted_by_position() {
        let found = check(
            "crates/archive/src/mixed.rs",
            "pub enum E { A }\nuse foo::*;\nfn f() { g().unwrap(); }\n",
        );
        assert_eq!(found, [("R05", 1, 10), ("R01", 2, 10), ("R03", 3, 14)]);
    }

    #[test]
    fn one_use_can_break_two_rules() {
        let found = check("crates/archive/src/mixed.rs", "use foo::{Bar, baz::*};\n");
        // Both land in the same statement; the nested path comes first.
        assert_eq!(found, [("R02", 1, 16), ("R01", 1, 21)]);
    }

    #[test]
    fn columns_are_one_based() {
        let found = check("crates/archive/src/mixed.rs", "  use foo::*;\n");
        assert_eq!(found, [("R01", 1, 12)]);
    }
}

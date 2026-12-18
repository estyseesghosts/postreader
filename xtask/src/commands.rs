//! One function per xtask subcommand.
//!
//! Every gate runs through [`Cargo`], so each function only carries its
//! argument list and the parsing that belongs to it. [`check`] composes the
//! others in gate order.

use anyhow::Context;
use anyhow::Result;

use crate::cargo::Cargo;
use crate::style;

/// Crates that must never appear in the desktop release graph.
///
/// The desktop binary ships as a GUI, so it must not link a terminal UI or
/// CLI-only crates.
const FORBIDDEN_CRATES: [&str; 8] = [
    "ratatui",
    "crossterm",
    "clap",
    "indicatif",
    "clap_complete",
    "clap_mangen",
    "tracing-appender",
    "signal-hook",
];

/// Checks formatting of every workspace member without rewriting anything.
///
/// The package list comes from `cargo metadata`, not from a hard-coded list,
/// and never from `--all`: `cargo fmt --all` follows local path dependencies,
/// which would check formatting in the vendored third-party trees too.
pub fn fmt(cargo: &Cargo) -> Result<()> {
    let stdout = cargo.output(
        &["metadata", "--no-deps", "--format-version", "1", "--quiet"],
        &[],
    )?;
    let metadata =
        String::from_utf8(stdout).context("cargo metadata printed output that is not UTF-8")?;
    let names = workspace_package_names(&metadata)?;
    if names.is_empty() {
        anyhow::bail!("cargo metadata named no workspace members");
    }
    let mut args = vec!["fmt".to_owned()];
    for name in &names {
        args.push("-p".to_owned());
        args.push(name.clone());
    }
    args.push("--".to_owned());
    args.push("--check".to_owned());
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    cargo.run(&args, &[])
}

/// Checks the first-party Rust against the repository's style rules.
///
/// The findings are printed as `path:line:col: [Rnn] message`; any finding
/// fails the gate.
pub fn style(cargo: &Cargo) -> Result<()> {
    let findings = style::check(cargo.workspace_root())?;
    if findings > 0 {
        anyhow::bail!("style check failed with {findings} findings");
    }
    Ok(())
}

/// Lints every target in the workspace and turns warnings into errors.
pub fn clippy(cargo: &Cargo) -> Result<()> {
    cargo.run(
        &[
            "clippy",
            "--workspace",
            "--all-targets",
            "--locked",
            "--",
            "-D",
            "warnings",
        ],
        &[],
    )
}

/// Runs the workspace test suite.
pub fn test(cargo: &Cargo) -> Result<()> {
    cargo.run(&["test", "--workspace", "--locked"], &[])
}

/// Builds the workspace documentation with private items and denied warnings.
pub fn doc(cargo: &Cargo) -> Result<()> {
    cargo.run(
        &[
            "doc",
            "--workspace",
            "--no-deps",
            "--locked",
            "--document-private-items",
        ],
        &[("RUSTDOCFLAGS", "-D warnings")],
    )
}

/// Checks that the desktop release graph has no terminal UI or CLI crates.
///
/// The graph is `cargo tree`'s normal dependency edges for `mbox-desktop`;
/// dev-dependencies and build scripts do not reach the shipped binary.
pub fn headless(cargo: &Cargo) -> Result<()> {
    let stdout = cargo.output(
        &[
            "tree",
            "-p",
            "mbox-desktop",
            "--edges",
            "normal",
            "--prefix",
            "none",
            "--quiet",
        ],
        &[],
    )?;
    let graph = String::from_utf8(stdout).context("cargo tree printed output that is not UTF-8")?;
    let found = forbidden_crates(&graph);
    if !found.is_empty() {
        anyhow::bail!(
            "headless check failed: the desktop graph contains terminal/CLI crates: {}",
            found.join(", ")
        );
    }
    println!("headless check passed");
    Ok(())
}

/// Runs every gate in order, stopping at the first failure.
pub fn check(cargo: &Cargo) -> Result<()> {
    fmt(cargo)?;
    clippy(cargo)?;
    style(cargo)?;
    doc(cargo)?;
    test(cargo)?;
    headless(cargo)
}

/// The subset of `cargo metadata` output the formatting gate needs.
#[derive(Debug, serde::Deserialize)]
struct Metadata {
    packages: Vec<MetadataPackage>,
    workspace_members: Vec<String>,
}

/// One entry in [`Metadata::packages`].
#[derive(Debug, serde::Deserialize)]
struct MetadataPackage {
    id: String,
    name: String,
}

/// Returns the package names of every workspace member, sorted.
///
/// `cargo metadata` lists packages for the whole graph, path dependencies
/// included; `workspace_members` holds the ids of the ones actually in the
/// workspace. Returns an error when the output is not the expected JSON or
/// a listed member has no matching package.
fn workspace_package_names(metadata_json: &str) -> Result<Vec<String>> {
    let metadata: Metadata =
        serde_json::from_str(metadata_json).context("cargo metadata printed unexpected JSON")?;
    let mut names = Vec::new();
    for package in &metadata.packages {
        if metadata.workspace_members.contains(&package.id) {
            names.push(package.name.clone());
        }
    }
    if names.len() != metadata.workspace_members.len() {
        anyhow::bail!(
            "cargo metadata listed {} workspace members but {} were found among its packages",
            metadata.workspace_members.len(),
            names.len()
        );
    }
    names.sort();
    Ok(names)
}

/// Returns the forbidden crates named in a `cargo tree` listing, once each.
fn forbidden_crates(graph: &str) -> Vec<&'static str> {
    let mut found = Vec::new();
    for line in graph.lines() {
        let Some(name) = line.split_whitespace().next() else {
            continue;
        };
        for forbidden in FORBIDDEN_CRATES {
            if forbidden == name && !found.contains(&forbidden) {
                found.push(forbidden);
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::forbidden_crates;
    use super::workspace_package_names;

    #[test]
    fn workspace_package_names_reads_only_workspace_members() -> anyhow::Result<()> {
        let metadata = r#"{
            "packages": [
                {"id": "path+file:///workspace/xtask#xtask@0.0.1", "name": "xtask"},
                {"id": "path+file:///workspace/crates/viewer#mbox-viewer@0.0.1", "name": "mbox-viewer"},
                {"id": "path+file:///workspace/vendor/mboxshell#mboxshell@0.1.0", "name": "mboxshell"},
                {"id": "path+file:///workspace/crates/archive#mbox-archive@0.0.1", "name": "mbox-archive"}
            ],
            "workspace_members": [
                "path+file:///workspace/xtask#xtask@0.0.1",
                "path+file:///workspace/crates/viewer#mbox-viewer@0.0.1",
                "path+file:///workspace/crates/archive#mbox-archive@0.0.1"
            ]
        }"#;
        assert_eq!(
            workspace_package_names(metadata)?,
            ["mbox-archive", "mbox-viewer", "xtask"]
        );
        Ok(())
    }

    #[test]
    fn workspace_package_names_rejects_a_member_without_a_package() {
        let metadata = r#"{
            "packages": [
                {"id": "path+file:///workspace/xtask#xtask@0.0.1", "name": "xtask"}
            ],
            "workspace_members": [
                "path+file:///workspace/xtask#xtask@0.0.1",
                "path+file:///workspace/gone#gone@0.0.1"
            ]
        }"#;
        assert!(workspace_package_names(metadata).is_err());
    }

    #[test]
    fn workspace_package_names_rejects_invalid_json() {
        assert!(workspace_package_names("not json").is_err());
    }

    #[test]
    fn a_clean_graph_names_nothing() {
        let graph = "mbox-desktop v0.0.1 (/workspace)\nanyhow v1.0.105\nserde v1.0.229\n";
        assert!(forbidden_crates(graph).is_empty());
    }

    #[test]
    fn each_forbidden_crate_is_named_once() {
        let graph = "\
clap v4.5.0
clap_complete v4.5.0
ratatui v0.29.0 (*)
signal-hook-registry v1.4.0
clap v3.2.0
";
        assert_eq!(
            forbidden_crates(graph),
            ["clap", "clap_complete", "ratatui"]
        );
    }

    #[test]
    fn blank_lines_are_ignored() {
        assert!(forbidden_crates("\n\n").is_empty());
    }
}

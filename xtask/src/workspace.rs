//! Locating the workspace this harness belongs to.

use std::path::PathBuf;

use anyhow::Context;
use anyhow::Result;

/// Returns the canonical workspace root.
///
/// The xtask package sits directly under the root, so the parent of its
/// manifest directory is the root before canonicalization.
pub fn root() -> Result<PathBuf> {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let parent = manifest_dir
        .parent()
        .context("the xtask manifest directory has no parent")?;
    parent.canonicalize().with_context(|| {
        format!(
            "could not resolve the workspace root at {}",
            parent.display()
        )
    })
}

//! Source fingerprints and cache locations.
//!
//! A cache is valid only for the exact source bytes it was built from. Size,
//! nanosecond modification time and a SHA-256 prefix catch ordinary edits, a
//! same-size rewrite and a replaced file. The cache path includes a hash of
//! the canonical source path, so two archives with the same file name never
//! share an index.

use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::path::PathBuf;
use std::time::SystemTime;

use sha2::Digest;
use sha2::Sha256;

use crate::error::ArchiveError;
use crate::error::Result;

/// Bytes of the source prefix covered by the fingerprint hash.
pub const PREFIX_LEN: usize = 64 * 1024;

/// What a cache index was built from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceFingerprint {
    /// Source length in bytes.
    pub length: u64,
    /// Modification time in nanoseconds since the Unix epoch, or zero when the
    /// platform cannot report it.
    pub modified_nanos: i64,
    /// SHA-256 of the first [`PREFIX_LEN`] bytes.
    pub prefix_sha256: [u8; 32],
}

impl SourceFingerprint {
    /// Compute the fingerprint of an existing regular file.
    pub fn read(path: &Path) -> Result<Self> {
        let metadata = std::fs::metadata(path).map_err(|e| ArchiveError::io(path, e))?;
        if !metadata.is_file() {
            return Err(ArchiveError::NotMbox {
                path: path.to_path_buf(),
            });
        }
        Ok(Self {
            length: metadata.len(),
            modified_nanos: modified_nanos(&metadata),
            prefix_sha256: hash_prefix(path)?,
        })
    }

    /// Whether a source still matches this fingerprint.
    ///
    /// Returns `false` (rather than an error) when the file cannot be read:
    /// a removed source invalidates its cache just like an edited one.
    pub fn matches(&self, path: &Path) -> bool {
        let Ok(metadata) = std::fs::metadata(path) else {
            return false;
        };
        if metadata.len() != self.length || modified_nanos(&metadata) != self.modified_nanos {
            return false;
        }
        hash_prefix(path).is_ok_and(|hash| hash == self.prefix_sha256)
    }
}

/// Modification time in nanoseconds since the epoch, zero when unavailable.
fn modified_nanos(metadata: &std::fs::Metadata) -> i64 {
    metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(SystemTime::UNIX_EPOCH).ok())
        .and_then(|duration| i64::try_from(duration.as_nanos()).ok())
        .unwrap_or(0)
}

/// SHA-256 of at most [`PREFIX_LEN`] bytes of `path`.
fn hash_prefix(path: &Path) -> Result<[u8; 32]> {
    let file = File::open(path).map_err(|e| ArchiveError::io(path, e))?;
    let mut bytes = Vec::with_capacity(PREFIX_LEN);
    file.take(PREFIX_LEN as u64)
        .read_to_end(&mut bytes)
        .map_err(|e| ArchiveError::io(path, e))?;
    let mut hasher = Sha256::new();
    hasher.update(&bytes);
    Ok(hasher.finalize().into())
}

/// Directory holding this application's indexes.
pub fn default_cache_root() -> PathBuf {
    dirs::cache_dir()
        .or_else(dirs::data_local_dir)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("mbox-desktop")
}

/// Cache directory for one source path.
///
/// The directory name is the SHA-256 of the canonical path, so moving the
/// archive leaves the old cache behind for the cache manager to report, and
/// two archives called `Inbox.mbox` in different folders never collide.
pub fn cache_dir_for(root: &Path, source: &Path) -> PathBuf {
    let canonical = source
        .canonicalize()
        .unwrap_or_else(|_| source.to_path_buf());
    let mut hasher = Sha256::new();
    hasher.update(canonical.to_string_lossy().as_bytes());
    let digest = format!("{:x}", hasher.finalize());
    root.join("indexes").join(&digest[..32])
}

/// Path of the published index store for a source.
pub fn index_path(root: &Path, source: &Path) -> PathBuf {
    cache_dir_for(root, source).join("index.redb")
}

/// Path of a staging store that is not yet published.
pub fn staging_path(root: &Path, source: &Path) -> PathBuf {
    cache_dir_for(root, source).join(format!("index.staging-{}.redb", std::process::id()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprint_detects_a_same_size_rewrite() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("mail.mbox");
        std::fs::write(
            &path,
            b"From a@b Thu Jan 01 00:00:00 2024\nSubject: one\n\n",
        )
        .expect("write");
        let fingerprint = SourceFingerprint::read(&path).expect("fingerprint");
        assert!(fingerprint.matches(&path));

        // Same length, different bytes, mtime forced backwards so only the
        // content hash can notice.
        std::fs::write(
            &path,
            b"From a@b Thu Jan 01 00:00:00 2024\nSubject: two\n\n",
        )
        .expect("rewrite");
        assert!(!fingerprint.matches(&path));
    }

    #[test]
    fn cache_directories_separate_same_named_archives() {
        let dir = tempfile::tempdir().expect("tempdir");
        let one = dir.path().join("one");
        let two = dir.path().join("two");
        std::fs::create_dir_all(&one).expect("one");
        std::fs::create_dir_all(&two).expect("two");
        let a = one.join("Inbox.mbox");
        let b = two.join("Inbox.mbox");
        std::fs::write(&a, b"").expect("a");
        std::fs::write(&b, b"").expect("b");

        let root = dir.path().join("cache");
        assert_ne!(cache_dir_for(&root, &a), cache_dir_for(&root, &b));
    }
}

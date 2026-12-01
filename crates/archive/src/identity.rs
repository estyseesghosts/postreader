//! Stable identities for archives and messages.
//!
//! A message identity is the open archive instance plus its sequence in that
//! MBOX. `Message-ID` is supplied by senders, is frequently absent and is
//! sometimes repeated, so it is metadata, not a key.

use serde::Deserialize;
use serde::Serialize;

/// Identifies one open archive instance.
///
/// A new value is issued every time an archive is opened, so a delayed
/// callback from a previous open can be recognised and dropped even when the
/// same file is opened again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ArchiveId(u64);

impl ArchiveId {
    /// Issue an identity derived from a monotonically increasing counter.
    pub fn new(raw: u64) -> Self {
        Self(raw)
    }

    /// The raw counter value, for diagnostics.
    pub fn get(self) -> u64 {
        self.0
    }
}

/// A message's identity inside one open archive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct MessageId {
    /// Archive instance that contains the message.
    pub archive: ArchiveId,
    /// Zero-based position in the source MBOX.
    pub sequence: u64,
}

impl MessageId {
    /// Build an identity from an archive and a sequence.
    pub fn new(archive: ArchiveId, sequence: u64) -> Self {
        Self { archive, sequence }
    }
}

/// A revision for requests and results.
///
/// Every state change that can invalidate work increments it. A result is
/// applied only when its tags still match the current revision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Revision(u64);

impl Revision {
    /// The revision before any request was issued.
    pub const INITIAL: Self = Self(0);

    /// The next revision.
    pub fn next(self) -> Self {
        Self(self.0.saturating_add(1))
    }

    /// Raw value, for diagnostics.
    pub fn get(self) -> u64 {
        self.0
    }
}

impl Default for Revision {
    fn default() -> Self {
        Self::INITIAL
    }
}

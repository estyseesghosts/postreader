//! Errors raised by archive operations.
//!
//! Every variant carries enough context for the UI to tell the user what
//! failed and what can still be done. A malformed cache is never fatal: it is
//! reported as a rebuild, not as an unreadable mailbox.

use std::path::PathBuf;

use mboxshell::error::MboxError;
use thiserror::Error;

/// Result alias for archive operations.
pub type Result<T> = std::result::Result<T, ArchiveError>;

/// A failed archive operation.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum ArchiveError {
    /// The source or a cache file could not be read or written.
    #[error("{}: {source}", path.display())]
    Io {
        /// File involved.
        path: PathBuf,
        /// Underlying system error.
        source: std::io::Error,
    },

    /// The file exists but holds no recognisable mailbox.
    #[error("not an MBOX archive: {}", path.display())]
    NotMbox {
        /// File that was rejected.
        path: PathBuf,
    },

    /// A cache index is unusable and must be rebuilt.
    #[error("cache index {} is unusable: {reason}", path.display())]
    Cache {
        /// Cache file involved.
        path: PathBuf,
        /// Why it cannot be used.
        reason: String,
    },

    /// The embedded index store reported an error.
    #[error("index store error: {0}")]
    Store(redb::Error),

    /// The mboxShell backend failed after the operation had started.
    #[error("mailbox backend: {0}")]
    Backend(MboxError),

    /// The query parser rejected filter syntax. The strings are the exact
    /// tokens the user typed, so the field can point at them.
    #[error("query has filters that cannot be read: {}", .0.join(", "))]
    Query(Vec<String>),

    /// The operation was cancelled by the user or by a newer request.
    #[error("operation cancelled")]
    Cancelled,

    /// The request exceeds a documented bound, such as the threading budget.
    /// The message is user-facing and explains the fallback.
    #[error("{0}")]
    Limit(String),

    /// The archive holds something this path cannot represent, such as a
    /// mailbox size whose offsets do not fit the platform.
    #[error("{0}")]
    Unsupported(String),

    /// The source changed after the index was built, so its offsets can no
    /// longer be trusted.
    #[error("the archive changed on disk; reopen it first: {}", path.display())]
    SourceChanged {
        /// Source file involved.
        path: PathBuf,
    },

    /// The chosen destination is the archive being read.
    #[error("this is the archive being read, not an output: {}", path.display())]
    DestinationIsSource {
        /// Path the caller asked to write.
        path: PathBuf,
    },
}

impl ArchiveError {
    /// Wrap a system error with the path it happened on.
    pub fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }

    /// Whether the failure is a cancellation.
    pub fn is_cancelled(&self) -> bool {
        matches!(self, Self::Cancelled)
    }
}

impl From<MboxError> for ArchiveError {
    fn from(error: MboxError) -> Self {
        match error {
            MboxError::Cancelled => Self::Cancelled,
            other => Self::Backend(other),
        }
    }
}

macro_rules! from_store_error {
    ($($error:ty),+ $(,)?) => {
        $(
            impl From<$error> for ArchiveError {
                fn from(error: $error) -> Self {
                    Self::Store(redb::Error::from(error))
                }
            }
        )+
    };
}

from_store_error!(
    redb::DatabaseError,
    redb::TransactionError,
    redb::TableError,
    redb::StorageError,
    redb::CommitError,
    redb::SetDurabilityError,
);

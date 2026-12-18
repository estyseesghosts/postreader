//! Projected message rows and view specifications.
//!
//! A row is what the table needs to draw one line. It deliberately does not
//! carry the full entry: that stays in the index blob until the reader asks
//! for every header.

use chrono::DateTime;
use chrono::Utc;
use serde::Deserialize;
use serde::Serialize;

use crate::identity::MessageId;

/// Which typed column a view is ordered by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum SortKey {
    /// Message date.
    Date,
    /// Sender display name, falling back to the address.
    From,
    /// Subject, case-folded.
    Subject,
    /// Message size in bytes.
    Size,
}

impl SortKey {
    /// Stable identifier used in the database and in persisted preferences.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Date => "date",
            Self::From => "from",
            Self::Subject => "subject",
            Self::Size => "size",
        }
    }

    /// Parse the identifier, returning `None` for an unknown value.
    pub fn from_identifier(value: &str) -> Option<Self> {
        match value {
            "date" => Some(Self::Date),
            "from" => Some(Self::From),
            "subject" => Some(Self::Subject),
            "size" => Some(Self::Size),
            _ => None,
        }
    }
}

/// Sort direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum Direction {
    /// Smallest or oldest first.
    Ascending,
    /// Largest or newest first.
    Descending,
}

impl Direction {
    /// Stable identifier used in the database.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ascending => "asc",
            Self::Descending => "desc",
        }
    }

    /// Parse the identifier.
    pub fn from_identifier(value: &str) -> Option<Self> {
        match value {
            "asc" => Some(Self::Ascending),
            "desc" => Some(Self::Descending),
            _ => None,
        }
    }

    /// SQL keyword for this direction.
    pub fn sql(self) -> &'static str {
        match self {
            Self::Ascending => "ASC",
            Self::Descending => "DESC",
        }
    }
}

/// How a view result was produced.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum ViewKind {
    /// Every message in the archive.
    All,
    /// Messages matching a query and/or a label.
    Search,
    /// A threaded projection of a search or of the whole archive.
    Threads,
}

impl ViewKind {
    /// Stable identifier used in the database.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Search => "search",
            Self::Threads => "threads",
        }
    }
}

/// Everything that defines one ordered result set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewSpec {
    /// Upstream query string, empty for the whole archive.
    pub query: String,
    /// Optional label scope. It is applied in addition to the query.
    pub label: Option<String>,
    /// Primary sort column.
    pub sort: SortKey,
    /// Primary sort direction.
    pub direction: Direction,
    /// Whether rows are grouped into conversation threads.
    pub threaded: bool,
    /// When set, only messages present in this parent view are considered.
    /// This is the frozen "search within results" scope.
    pub within: Option<u64>,
    /// When set, exactly these messages, in any order the sort chooses.
    ///
    /// This is how a marks or bookmarks view is built: the window holds the
    /// small identity set, and the archive orders and pages it like any other
    /// result. A query and a label are ignored when this is set.
    pub only: Option<Vec<u64>>,
}

impl Default for ViewSpec {
    fn default() -> Self {
        Self {
            query: String::new(),
            label: None,
            sort: SortKey::Date,
            direction: Direction::Descending,
            threaded: false,
            within: None,
            only: None,
        }
    }
}

impl ViewSpec {
    /// The kind this specification produces.
    pub fn kind(&self) -> ViewKind {
        if self.threaded {
            ViewKind::Threads
        } else if self.query.trim().is_empty()
            && self.label.is_none()
            && self.within.is_none()
            && self.only.is_none()
        {
            ViewKind::All
        } else {
            ViewKind::Search
        }
    }
}

/// A published view and its completion state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewInfo {
    /// Store identity of the view.
    pub id: u64,
    /// The specification it was built from.
    pub spec: ViewSpec,
    /// Number of rows published so far.
    pub total: u64,
    /// Whether the scan finished.
    pub complete: bool,
    /// Whether any message could not be read completely, so a negative result
    /// may not be the whole answer.
    pub truncated: bool,
}

/// Thread decoration for one row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadRow {
    /// Ordinal of the thread in the view.
    pub ordinal: u32,
    /// Nesting depth of the message within its thread.
    pub depth: u16,
    /// Number of messages in the thread.
    pub count: u32,
}

/// One line of the message table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// Stable identity of the message.
    pub id: MessageId,
    /// Zero-based position in the source MBOX.
    pub sequence: u64,
    /// Whether the message has attachments, as the index recorded it.
    pub has_attachments: bool,
    /// Sender display name, possibly empty.
    pub from_name: String,
    /// Sender address.
    pub from_address: String,
    /// Decoded subject.
    pub subject: String,
    /// Parsed date.
    pub date: DateTime<Utc>,
    /// Message length in bytes.
    pub size: u64,
    /// Recipient display strings, for the optional To column.
    pub to: Vec<String>,
    /// Labels, for the optional label column and the reader.
    pub labels: Vec<String>,
    /// Thread information when the view is threaded.
    pub thread: Option<ThreadRow>,
}

impl Row {
    /// Sender for display: the name when there is one, else the address.
    pub fn from_display(&self) -> String {
        if self.from_name.trim().is_empty() {
            self.from_address.clone()
        } else {
            self.from_name.clone()
        }
    }
}

//! Archive lifecycle state, shared by the window and the headless tests.

use mbox_archive::ArchiveId;
use mbox_archive::MessageId;
use mbox_archive::Revision;
use mbox_archive::ViewInfo;
use mbox_archive::ViewSpec;

/// What the window is showing.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum ArchiveState {
    /// Nothing is open.
    #[default]
    Empty,
    /// An archive is being opened or indexed.
    Opening {
        /// Path being opened.
        path: String,
        /// Bytes completed, when known.
        completed: u64,
        /// Total bytes, when known.
        total: Option<u64>,
    },
    /// An archive is open.
    Ready(OpenArchive),
    /// The last open failed.
    Failed {
        /// Path that failed.
        path: String,
        /// User-facing failure text.
        message: String,
    },
    /// An open archive is being closed or replaced.
    Closing {
        /// Path being released.
        path: String,
    },
}

/// The parts of an open archive the presentation layer needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenArchive {
    /// Instance identity.
    pub id: ArchiveId,
    /// Source path.
    pub path: String,
    /// Display title, normally the archive's visible name.
    pub title: String,
    /// Message count from the index.
    pub message_count: u64,
    /// Current result view.
    pub view: Option<ViewInfo>,
    /// Current query text, including a label scope if one is active.
    pub query: String,
    /// Current label scope.
    pub label: Option<String>,
    /// Sort key and direction of the current view.
    pub sort: mbox_archive::SortKey,
    /// Sort direction.
    pub direction: mbox_archive::Direction,
    /// Whether the current view is threaded.
    pub threaded: bool,
}

impl ArchiveState {
    /// The open archive, when there is one.
    pub fn open(&self) -> Option<&OpenArchive> {
        match self {
            Self::Ready(archive) => Some(archive),
            _ => None,
        }
    }

    /// Whether work is currently pending.
    pub fn is_busy(&self) -> bool {
        matches!(self, Self::Opening { .. } | Self::Closing { .. })
    }

    /// The identity of the open archive.
    pub fn archive_id(&self) -> Option<ArchiveId> {
        self.open().map(|archive| archive.id)
    }
}

/// A request tag, so a late result can be recognised and dropped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tag {
    /// Archive instance that produced the result.
    pub archive: ArchiveId,
    /// View or preview revision it belongs to.
    pub revision: Revision,
}

/// A selection held as an anchor plus ranges, not as one string per row.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Selection {
    /// The focused message, which keyboard movement extends from.
    pub lead: Option<MessageId>,
    /// Explicitly selected messages.
    pub selected: Vec<MessageId>,
}

impl Selection {
    /// Replace the selection with one message.
    pub fn select_one(&mut self, id: MessageId) {
        self.lead = Some(id);
        self.selected.clear();
        self.selected.push(id);
    }

    /// Clear the selection.
    pub fn clear(&mut self) {
        self.lead = None;
        self.selected.clear();
    }

    /// Whether one message is selected.
    pub fn contains(&self, id: MessageId) -> bool {
        self.selected.contains(&id)
    }

    /// Number of selected messages.
    pub fn len(&self) -> usize {
        self.selected.len()
    }

    /// Whether nothing is selected.
    pub fn is_empty(&self) -> bool {
        self.selected.is_empty()
    }
}

/// Build a view specification from the window's current controls.
pub fn view_spec(archive: &OpenArchive) -> ViewSpec {
    ViewSpec {
        query: archive.query.clone(),
        label: archive.label.clone(),
        sort: archive.sort,
        direction: archive.direction,
        threaded: archive.threaded,
        within: None,
        only: None,
    }
}

//! Bounded worker service for archive jobs.
//!
//! The GPUI thread never touches an archive handle. It submits small commands
//! to three lanes and drains owned events:
//!
//! - the index lane owns the one writing handle: open, rebuild and view
//!   building (search, sorting, threading);
//! - the reader lane holds a read-only handle and answers pages, previews and
//!   raw pages, so a long search never delays the message the user selected;
//! - the background lane holds another read-only handle for export and
//!   statistics, with room for one running job and one waiting.
//!
//! Every lane opens its own handle on its own thread; no open file handle is
//! sent between threads. Each open is a [`Generation`], and every result
//! carries a [`RequestTag`] so a delayed answer from an archive that is no
//! longer current can be dropped without inspecting it.

use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::sync::mpsc::sync_channel;
use std::sync::mpsc::Receiver;
use std::sync::mpsc::SyncSender;
use std::sync::mpsc::TrySendError;
use std::sync::Arc;
use std::sync::Mutex;
use std::thread::JoinHandle;
use std::time::Duration;
use std::time::Instant;

use crate::access::ArchiveReader;
use crate::builder::IndexOptions;
use crate::error::ArchiveError;
use crate::error::Result;
use crate::export::export;
use crate::export::export_attachments;
use crate::export::extract_attachment_to;
use crate::export::save_full_body;
use crate::export::AttachmentReport;
use crate::export::ExportNaming;
use crate::export::ExportOptions;
use crate::export::ExportReport;
use crate::export::ExportScope;
use crate::fingerprint::SourceFingerprint;
use crate::identity::ArchiveId;
use crate::index::ArchiveIndex;
use crate::merge;
use crate::merge::MergeOptions;
use crate::merge::MergeReport;
use crate::preview::read_preview;
use crate::preview::read_raw_page;
use crate::preview::Preview;
use crate::preview::RawPage;
use crate::preview::ReadOptions;
use crate::progress::CancelToken;
use crate::progress::JobKind;
use crate::progress::Progress;
use crate::progress::ProgressSink;
use crate::row::Row;
use crate::row::ViewInfo;
use crate::row::ViewSpec;
use crate::stats::ArchiveStats;

/// Commands one lane may have waiting.
const LANE_CAPACITY: usize = 32;

/// Export and statistics wait only this long: one running, one queued.
const BACKGROUND_CAPACITY: usize = 2;

/// Events waiting for the UI. Large enough that progress never blocks a job.
const EVENT_CAPACITY: usize = 512;

/// Minimum time between two progress events.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(120);

/// Identity of one open of one archive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Generation(u64);

impl Generation {
    /// A generation with this number, for tests and persisted tags.
    pub fn new(value: u64) -> Self {
        Self(value)
    }

    /// The number itself.
    pub fn value(self) -> u64 {
        self.0
    }
}

/// Which open and which request a result belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RequestTag {
    /// Archive generation.
    pub generation: Generation,
    /// Monotonically increasing request revision.
    pub revision: u64,
}

/// The archive a lane may use once an open succeeds.
#[derive(Debug, Clone, PartialEq)]
pub struct OpenedArchive {
    /// Generation issued for this open.
    pub generation: Generation,
    /// Identity handed to rows and previews.
    pub archive: ArchiveId,
    /// Source path.
    pub source: PathBuf,
    /// Cache file the lanes open read-only.
    pub cache_path: PathBuf,
    /// Fingerprint the cache was built from.
    pub fingerprint: SourceFingerprint,
    /// Number of messages.
    pub message_count: u64,
}

/// A result or state change from a worker lane.
#[derive(Debug)]
#[non_exhaustive]
pub enum ServiceEvent {
    /// The archive opened and its index is ready.
    Opened(OpenedArchive),
    /// The open failed; the previous generation is gone.
    OpenFailed {
        /// Generation that failed.
        generation: Generation,
        /// Why.
        error: ArchiveError,
    },
    /// The archive handle was disposed.
    Closed {
        /// Generation that closed.
        generation: Generation,
    },
    /// A view was built.
    ViewBuilt {
        /// Request that produced it.
        tag: RequestTag,
        /// The published view.
        view: ViewInfo,
    },
    /// A view request failed. Distinct from other jobs so a preview or export
    /// failure cannot end a search.
    ViewFailed {
        /// Request that failed.
        tag: RequestTag,
        /// Why.
        error: ArchiveError,
    },
    /// The labels recorded in the archive and how many messages carry each.
    Labels {
        /// Request that produced it.
        tag: RequestTag,
        /// Label names with counts, in the index's order.
        labels: Vec<(String, u64)>,
    },
    /// One page of a view.
    Page {
        /// Request that produced it.
        tag: RequestTag,
        /// View the page belongs to.
        view: u64,
        /// Ordinal of the first row.
        offset: u64,
        /// Rows in the whole view.
        total: u64,
        /// The rows.
        rows: Vec<Row>,
    },
    /// A decoded message preview.
    Preview {
        /// Request that produced it.
        tag: RequestTag,
        /// Message sequence.
        sequence: u64,
        /// Decoded preview.
        preview: Box<Preview>,
    },
    /// One raw source page.
    RawPage {
        /// Request that produced it.
        tag: RequestTag,
        /// Message sequence.
        sequence: u64,
        /// The page.
        page: RawPage,
    },
    /// Progress from a long job.
    Progress {
        /// Request the job belongs to.
        tag: RequestTag,
        /// The report.
        progress: Progress,
    },
    /// An export finished, possibly cancelled.
    Exported {
        /// Request that produced it.
        tag: RequestTag,
        /// What was written.
        report: ExportReport,
    },
    /// Archive statistics.
    Statistics {
        /// Request that produced it.
        tag: RequestTag,
        /// The aggregates.
        stats: Box<ArchiveStats>,
    },
    /// One attachment was written.
    AttachmentSaved {
        /// Request that produced it.
        tag: RequestTag,
        /// Message the part belongs to.
        sequence: u64,
        /// MIME part identity within the message.
        part_index: usize,
        /// Where the file was written.
        path: PathBuf,
    },
    /// A bulk attachment export finished.
    AttachmentsExported {
        /// Request that produced it.
        tag: RequestTag,
        /// What was written.
        report: AttachmentReport,
    },
    /// A full message body was written.
    BodySaved {
        /// Request that produced it.
        tag: RequestTag,
        /// Message the body belongs to.
        sequence: u64,
        /// Where the file was written.
        path: PathBuf,
    },
    /// A merge finished, possibly cancelled.
    Merged {
        /// What was written.
        report: MergeReport,
    },
    /// Progress of a merge. A merge is independent of the open archive.
    MergeProgress {
        /// Work done so far.
        progress: Progress,
    },
    /// A merge failed before it committed an output.
    MergeFailed {
        /// Why.
        error: ArchiveError,
    },
    /// A request failed. The tag says which.
    RequestFailed {
        /// Request that failed.
        tag: RequestTag,
        /// Why.
        error: ArchiveError,
    },
}

impl ServiceEvent {
    /// The generation this event belongs to.
    pub fn generation(&self) -> Option<Generation> {
        match self {
            Self::Opened(info) => Some(info.generation),
            Self::OpenFailed { generation, .. } | Self::Closed { generation } => Some(*generation),
            Self::ViewBuilt { tag, .. }
            | Self::ViewFailed { tag, .. }
            | Self::Labels { tag, .. }
            | Self::Page { tag, .. }
            | Self::Preview { tag, .. }
            | Self::RawPage { tag, .. }
            | Self::Progress { tag, .. }
            | Self::Exported { tag, .. }
            | Self::AttachmentSaved { tag, .. }
            | Self::AttachmentsExported { tag, .. }
            | Self::BodySaved { tag, .. }
            | Self::Statistics { tag, .. }
            | Self::RequestFailed { tag, .. } => Some(tag.generation),
            Self::Merged { .. } | Self::MergeProgress { .. } | Self::MergeFailed { .. } => None,
        }
    }
}

/// Monotonically increasing revisions for latest-wins requests.
#[derive(Debug, Default)]
pub struct LatestWins {
    next: AtomicU64,
    preview: AtomicU64,
    view: AtomicU64,
}

impl LatestWins {
    /// A fresh counter pair.
    pub fn new() -> Self {
        Self::default()
    }

    /// Allocate a revision.
    pub fn next_revision(&self) -> u64 {
        self.next.fetch_add(1, Ordering::Relaxed).saturating_add(1)
    }

    /// Start a preview request and make it the newest.
    pub fn request_preview(&self) -> u64 {
        let revision = self.next_revision();
        self.preview.store(revision, Ordering::Relaxed);
        revision
    }

    /// Start a view request and make it the newest.
    pub fn request_view(&self) -> u64 {
        let revision = self.next_revision();
        self.view.store(revision, Ordering::Relaxed);
        revision
    }

    /// Whether no newer preview has been requested.
    pub fn is_latest_preview(&self, revision: u64) -> bool {
        self.preview.load(Ordering::Relaxed) == revision
    }

    /// Whether no newer view has been requested.
    pub fn is_latest_view(&self, revision: u64) -> bool {
        self.view.load(Ordering::Relaxed) == revision
    }
}

/// The explicit application lifecycle.
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub enum Lifecycle {
    /// No archive is open.
    #[default]
    Empty,
    /// A cache is being opened or rebuilt.
    Opening {
        /// Generation being opened.
        generation: Generation,
    },
    /// An archive is open.
    Ready(OpenedArchive),
    /// The last open failed.
    Failed {
        /// Generation that failed.
        generation: Generation,
        /// User-facing reason.
        error: String,
    },
    /// The archive is being disposed.
    Closing {
        /// Generation being closed.
        generation: Generation,
    },
}

/// The headless half of the archive window state.
///
/// It does not own the archive; it decides which generation is current and
/// whether an event may be applied, so the window never displays content from
/// an archive the user already replaced.
#[derive(Debug, Default)]
pub struct SessionState {
    next_generation: u64,
    lifecycle: Lifecycle,
    view: Option<u64>,
    view_request: Option<RequestTag>,
    selection: Option<u64>,
}

impl SessionState {
    /// An empty session.
    pub fn new() -> Self {
        Self::default()
    }

    /// The current lifecycle.
    pub fn lifecycle(&self) -> &Lifecycle {
        &self.lifecycle
    }

    /// Whether an archive is open and ready.
    pub fn is_ready(&self) -> bool {
        matches!(self.lifecycle, Lifecycle::Ready(_))
    }

    /// The open archive, when ready.
    pub fn archive(&self) -> Option<&OpenedArchive> {
        match self.lifecycle {
            Lifecycle::Ready(ref info) => Some(info),
            _ => None,
        }
    }

    /// The current generation, whichever state it is in.
    pub fn generation(&self) -> Option<Generation> {
        match self.lifecycle {
            Lifecycle::Empty => None,
            Lifecycle::Opening { generation }
            | Lifecycle::Failed { generation, .. }
            | Lifecycle::Closing { generation } => Some(generation),
            Lifecycle::Ready(ref info) => Some(info.generation),
        }
    }

    /// The view currently shown.
    pub fn view(&self) -> Option<u64> {
        self.view
    }

    /// The newest view request that was accepted by the worker.
    pub fn view_request(&self) -> Option<RequestTag> {
        self.view_request
    }

    /// Record the accepted view request; older completions are stale.
    pub fn begin_view(&mut self, tag: RequestTag) {
        self.view_request = Some(tag);
    }

    /// Whether `tag` is the newest accepted view request.
    pub fn is_current_view_request(&self, tag: RequestTag) -> bool {
        self.view_request == Some(tag)
    }

    /// The message currently selected.
    pub fn selection(&self) -> Option<u64> {
        self.selection
    }

    /// Record the view the window is showing.
    pub fn set_view(&mut self, view: Option<u64>) {
        self.view = view;
    }

    /// Record the message the reader is showing.
    pub fn set_selection(&mut self, sequence: Option<u64>) {
        self.selection = sequence;
    }

    /// Start a new open, cancelling whatever generation was current.
    pub fn begin_open(&mut self) -> Generation {
        self.next_generation = self.next_generation.saturating_add(1);
        let generation = Generation(self.next_generation);
        self.lifecycle = Lifecycle::Opening { generation };
        self.view = None;
        self.view_request = None;
        self.selection = None;
        generation
    }

    /// Start closing the current generation.
    pub fn begin_close(&mut self) -> Option<Generation> {
        let generation = self.generation()?;
        self.lifecycle = Lifecycle::Closing { generation };
        self.view = None;
        self.view_request = None;
        self.selection = None;
        Some(generation)
    }

    /// Apply a lifecycle event, returning whether it changed the state.
    ///
    /// Result events do not transition the lifecycle; use [`accepts`] to find
    /// out whether they belong to the current generation.
    ///
    /// [`accepts`]: Self::accepts
    pub fn apply(&mut self, event: &ServiceEvent) -> bool {
        match event {
            ServiceEvent::Opened(info) => {
                if matches!(
                    self.lifecycle,
                    Lifecycle::Opening { generation } if generation == info.generation
                ) {
                    self.lifecycle = Lifecycle::Ready(info.clone());
                    true
                } else {
                    false
                }
            }
            ServiceEvent::OpenFailed { generation, error } => {
                if matches!(
                    self.lifecycle,
                    Lifecycle::Opening { generation: current } if current == *generation
                ) {
                    self.lifecycle = Lifecycle::Failed {
                        generation: *generation,
                        error: error.to_string(),
                    };
                    true
                } else {
                    false
                }
            }
            ServiceEvent::Closed { generation } => {
                if matches!(
                    self.lifecycle,
                    Lifecycle::Closing { generation: current } if current == *generation
                ) {
                    self.lifecycle = Lifecycle::Empty;
                    true
                } else {
                    false
                }
            }
            _ => self.accepts(event),
        }
    }

    /// Whether a result belongs to the current archive, view and selection.
    pub fn accepts(&self, event: &ServiceEvent) -> bool {
        match event {
            ServiceEvent::Opened(_)
            | ServiceEvent::OpenFailed { .. }
            | ServiceEvent::Closed { .. } => false,
            ServiceEvent::Page { tag, view, .. } => {
                self.accepts_tag(*tag) && self.view == Some(*view)
            }
            ServiceEvent::Preview { tag, sequence, .. }
            | ServiceEvent::RawPage { tag, sequence, .. } => {
                self.accepts_tag(*tag) && self.selection == Some(*sequence)
            }
            ServiceEvent::Progress { tag, .. } => self.generation() == Some(tag.generation),
            ServiceEvent::ViewBuilt { tag, .. } | ServiceEvent::ViewFailed { tag, .. } => {
                self.accepts_tag(*tag) && self.is_current_view_request(*tag)
            }
            ServiceEvent::Labels { tag, .. }
            | ServiceEvent::Exported { tag, .. }
            | ServiceEvent::AttachmentSaved { tag, .. }
            | ServiceEvent::AttachmentsExported { tag, .. }
            | ServiceEvent::BodySaved { tag, .. }
            | ServiceEvent::Statistics { tag, .. }
            | ServiceEvent::RequestFailed { tag, .. } => self.accepts_tag(*tag),
            ServiceEvent::Merged { .. }
            | ServiceEvent::MergeProgress { .. }
            | ServiceEvent::MergeFailed { .. } => true,
        }
    }

    fn accepts_tag(&self, tag: RequestTag) -> bool {
        self.is_ready() && self.generation() == Some(tag.generation)
    }
}

/// Whether a command was accepted by a lane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Submit {
    /// Queued for the lane.
    Accepted,
    /// The lane's bounded queue is full; try again after draining events.
    Busy,
    /// The worker is gone.
    Closed,
    /// The command belongs to an archive that is no longer current.
    Stale,
}

/// The UI's sending half of the service.
pub struct ServiceHandle {
    index: SyncSender<Command>,
    reader: SyncSender<Command>,
    background: SyncSender<Command>,
    index_control: Arc<JobControl>,
    reader_control: Arc<JobControl>,
    background_control: Arc<JobControl>,
    next_revision: AtomicU64,
    latest_view: Arc<AtomicU64>,
}

impl ServiceHandle {
    /// Allocate a request tag for `generation`.
    pub fn tag(&self, generation: Generation) -> RequestTag {
        RequestTag {
            generation,
            revision: self
                .next_revision
                .fetch_add(1, Ordering::Relaxed)
                .saturating_add(1),
        }
    }

    /// Open or rebuild an archive. Any previous generation is cancelled.
    pub fn open(
        &self,
        generation: Generation,
        source: &Path,
        cache_root: &Path,
        options: IndexOptions,
    ) -> Submit {
        self.cancel_running();
        self.submit(
            &self.index,
            Command::Open {
                generation,
                source: source.to_path_buf(),
                cache_root: cache_root.to_path_buf(),
                options,
            },
        )
    }

    /// Dispose of a generation.
    pub fn close(&self, generation: Generation) -> Submit {
        self.cancel_running();
        self.submit(&self.index, Command::Close { generation })
    }

    /// Build a view (search, sort or thread projection).
    pub fn build_view(&self, tag: RequestTag, spec: ViewSpec) -> Submit {
        let submit = self.submit(&self.index, Command::BuildView { tag, spec });
        if submit == Submit::Accepted {
            // Only an accepted request supersedes the previous one. The lane
            // compares revisions with `<` rather than `==`: it may dequeue this
            // command before this store runs, and an equality check would then
            // silently drop the newest request.
            self.latest_view.store(tag.revision, Ordering::Relaxed);
            self.index_control.cancel_view_before(tag.revision);
        }
        submit
    }

    /// List the archive's labels and their counts.
    pub fn labels(&self, tag: RequestTag) -> Submit {
        self.submit(&self.reader, Command::Labels { tag })
    }

    /// Ask for one page of a view.
    pub fn page(&self, tag: RequestTag, view: u64, offset: u64, limit: u32) -> Submit {
        self.submit(
            &self.reader,
            Command::Page {
                tag,
                view,
                offset,
                limit,
            },
        )
    }

    /// Ask for a decoded preview.
    pub fn preview(&self, tag: RequestTag, sequence: u64, options: ReadOptions) -> Submit {
        self.submit(
            &self.reader,
            Command::Preview {
                tag,
                sequence,
                options,
            },
        )
    }

    /// Ask for one raw source page.
    pub fn raw_page(&self, tag: RequestTag, sequence: u64, offset: u64, limit: u32) -> Submit {
        self.submit(
            &self.reader,
            Command::RawPage {
                tag,
                sequence,
                offset,
                limit,
            },
        )
    }

    /// Run an export.
    pub fn export(
        &self,
        tag: RequestTag,
        scope: ExportScope,
        options: ExportOptions,
        destination: PathBuf,
    ) -> Submit {
        self.submit(
            &self.background,
            Command::Export {
                tag,
                scope: Box::new(scope),
                options: Box::new(options),
                destination,
            },
        )
    }

    /// Compute archive statistics.
    pub fn statistics(&self, tag: RequestTag) -> Submit {
        self.submit(&self.background, Command::Statistics { tag })
    }

    /// Write one attachment of one message to `destination`.
    pub fn extract_attachment(
        &self,
        tag: RequestTag,
        sequence: u64,
        part_index: usize,
        destination: PathBuf,
    ) -> Submit {
        self.submit(
            &self.background,
            Command::ExtractAttachment {
                tag,
                sequence,
                part_index,
                destination,
            },
        )
    }

    /// Write every attachment in `scope` under `destination`.
    pub fn export_attachments(
        &self,
        tag: RequestTag,
        scope: ExportScope,
        naming: ExportNaming,
        destination: PathBuf,
    ) -> Submit {
        self.submit(
            &self.background,
            Command::ExportAttachments {
                tag,
                scope: Box::new(scope),
                naming,
                destination,
            },
        )
    }

    /// Write the full body of one message to `destination`.
    pub fn save_full_body(&self, tag: RequestTag, sequence: u64, destination: PathBuf) -> Submit {
        self.submit(
            &self.background,
            Command::SaveFullBody {
                tag,
                sequence,
                destination,
            },
        )
    }

    /// Merge mailboxes into one. This does not need an open archive.
    pub fn merge(
        &self,
        inputs: Vec<PathBuf>,
        output: PathBuf,
        cache_root: &Path,
        options: MergeOptions,
    ) -> Submit {
        self.submit(
            &self.background,
            Command::Merge {
                inputs,
                output,
                cache_root: cache_root.to_path_buf(),
                options,
            },
        )
    }

    /// Cancel every running job without waiting for a queue.
    pub fn cancel_all(&self) {
        self.index_control.cancel();
        self.reader_control.cancel();
        self.background_control.cancel();
    }

    /// Cancel a running job, but not the job about to replace it.
    fn cancel_running(&self) {
        self.index_control.cancel_current();
        self.reader_control.cancel_current();
        self.background_control.cancel_current();
    }

    fn submit(&self, lane: &SyncSender<Command>, command: Command) -> Submit {
        match lane.try_send(command) {
            Ok(()) => Submit::Accepted,
            Err(TrySendError::Full(_)) => Submit::Busy,
            Err(TrySendError::Disconnected(_)) => Submit::Closed,
        }
    }
}

/// The workers and the event stream they feed.
pub struct ArchiveService {
    handle: ServiceHandle,
    events: Receiver<ServiceEvent>,
    threads: Vec<JoinHandle<()>>,
}

impl ArchiveService {
    /// Start the three lanes.
    pub fn start() -> Result<Self> {
        let (event_sender, event_receiver) = sync_channel(EVENT_CAPACITY);
        let (index_sender, index_receiver) = sync_channel(LANE_CAPACITY);
        let (reader_sender, reader_receiver) = sync_channel(LANE_CAPACITY);
        let (background_sender, background_receiver) = sync_channel(BACKGROUND_CAPACITY);
        let index_control = Arc::new(JobControl::default());
        let reader_control = Arc::new(JobControl::default());
        let background_control = Arc::new(JobControl::default());
        let latest_view = Arc::new(AtomicU64::new(0));

        let mut threads = Vec::with_capacity(3);
        let index_events = event_sender.clone();
        let index_reader = reader_sender.clone();
        let index_background = background_sender.clone();
        let index_cancel = Arc::clone(&index_control);
        let index_views = Arc::clone(&latest_view);
        threads.push(spawn("mbox-index", move || {
            index_lane(
                index_receiver,
                index_events,
                index_reader,
                index_background,
                index_cancel,
                index_views,
            )
        })?);
        let reader_events = event_sender.clone();
        let reader_cancel = Arc::clone(&reader_control);
        threads.push(spawn("mbox-reader", move || {
            reader_lane(reader_receiver, reader_events, reader_cancel)
        })?);
        let background_cancel = Arc::clone(&background_control);
        threads.push(spawn("mbox-jobs", move || {
            background_lane(background_receiver, event_sender, background_cancel)
        })?);

        Ok(Self {
            handle: ServiceHandle {
                index: index_sender,
                reader: reader_sender,
                background: background_sender,
                index_control,
                reader_control,
                background_control,
                next_revision: AtomicU64::new(0),
                latest_view,
            },
            events: event_receiver,
            threads,
        })
    }

    /// The sending half.
    pub fn handle(&self) -> &ServiceHandle {
        &self.handle
    }

    /// Take the next event without blocking.
    pub fn try_recv(&self) -> Option<ServiceEvent> {
        self.events.try_recv().ok()
    }

    /// Wait up to `timeout` for the next event.
    pub fn recv_timeout(&self, timeout: Duration) -> Option<ServiceEvent> {
        self.events.recv_timeout(timeout).ok()
    }

    /// Cancel every job, stop the lanes and wait for them to finish.
    ///
    /// This is the exit path, not a UI action: dropping the command senders
    /// ends each lane's loop, and dropping the event receiver unblocks any
    /// lane waiting to deliver a final event.
    pub fn shutdown(self) {
        self.handle.cancel_all();
        let Self {
            handle,
            events,
            threads,
        } = self;
        drop(handle);
        drop(events);
        for thread in threads {
            let _ = thread.join();
        }
    }
}

/// A per-lane cancellation slot.
///
/// A cancel that arrives before a job begins must survive until that job
/// begins, and a cancel that arrives during a job must reach the token the job
/// is holding.
#[derive(Debug, Default)]
struct JobControl {
    state: Mutex<JobState>,
}

#[derive(Debug, Default)]
struct JobState {
    cancelled: bool,
    token: Option<CancelToken>,
    kind: Option<JobKind>,
    revision: u64,
}

impl JobControl {
    fn begin(&self, kind: JobKind, revision: u64) -> CancelToken {
        let Ok(mut state) = self.state.lock() else {
            // A poisoned slot means some other job panicked; cancelling is the
            // only safe interpretation.
            let token = CancelToken::new();
            token.cancel();
            return token;
        };
        let token = CancelToken::new();
        if state.cancelled {
            token.cancel();
        }
        state.cancelled = false;
        state.kind = Some(kind);
        state.revision = revision;
        state.token = Some(token.clone());
        token
    }

    fn cancel(&self) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        state.cancelled = true;
        if let Some(token) = &state.token {
            token.cancel();
        }
    }

    /// Cancel the job holding this slot, if any.
    fn cancel_current(&self) {
        let Ok(state) = self.state.lock() else {
            return;
        };
        if let Some(token) = &state.token {
            token.cancel();
        }
    }

    /// Cancel a running view older than `revision`, leaving an open, rebuild
    /// or export job alone.
    fn cancel_view_before(&self, revision: u64) {
        let Ok(state) = self.state.lock() else {
            return;
        };
        if matches!(
            state.kind,
            Some(JobKind::Searching) | Some(JobKind::Threading)
        ) && state.revision < revision
        {
            if let Some(token) = &state.token {
                token.cancel();
            }
        }
    }
}

/// Commands lanes exchange. The UI only sends through [`ServiceHandle`].
enum Command {
    Open {
        generation: Generation,
        source: PathBuf,
        cache_root: PathBuf,
        options: IndexOptions,
    },
    Close {
        generation: Generation,
    },
    Attach(Box<OpenedArchive>),
    Detach {
        generation: Generation,
    },
    BuildView {
        tag: RequestTag,
        spec: ViewSpec,
    },
    Labels {
        tag: RequestTag,
    },
    Page {
        tag: RequestTag,
        view: u64,
        offset: u64,
        limit: u32,
    },
    Preview {
        tag: RequestTag,
        sequence: u64,
        options: ReadOptions,
    },
    RawPage {
        tag: RequestTag,
        sequence: u64,
        offset: u64,
        limit: u32,
    },
    Export {
        tag: RequestTag,
        scope: Box<ExportScope>,
        options: Box<ExportOptions>,
        destination: PathBuf,
    },
    Statistics {
        tag: RequestTag,
    },
    ExtractAttachment {
        tag: RequestTag,
        sequence: u64,
        part_index: usize,
        destination: PathBuf,
    },
    ExportAttachments {
        tag: RequestTag,
        scope: Box<ExportScope>,
        naming: ExportNaming,
        destination: PathBuf,
    },
    SaveFullBody {
        tag: RequestTag,
        sequence: u64,
        destination: PathBuf,
    },
    Merge {
        inputs: Vec<PathBuf>,
        output: PathBuf,
        cache_root: PathBuf,
        options: MergeOptions,
    },
}

fn spawn(name: &str, body: impl FnOnce() + Send + 'static) -> Result<JoinHandle<()>> {
    std::thread::Builder::new()
        .name(name.to_string())
        .spawn(body)
        .map_err(|error| {
            ArchiveError::Unsupported(format!("cannot start the {name} worker: {error}"))
        })
}

fn index_lane(
    receiver: Receiver<Command>,
    events: SyncSender<ServiceEvent>,
    reader: SyncSender<Command>,
    background: SyncSender<Command>,
    control: Arc<JobControl>,
    latest_view: Arc<AtomicU64>,
) {
    let mut open: Option<(Generation, ArchiveIndex)> = None;
    for command in receiver {
        match command {
            Command::Open {
                generation,
                source,
                cache_root,
                options,
            } => {
                if let Some((old_generation, _)) = open.take() {
                    let _ = reader.send(Command::Detach {
                        generation: old_generation,
                    });
                    let _ = background.send(Command::Detach {
                        generation: old_generation,
                    });
                }
                let token = control.begin(JobKind::Indexing, 0);
                let mut progress = EventProgress::new(
                    events.clone(),
                    RequestTag {
                        generation,
                        revision: 0,
                    },
                );
                let result = ArchiveIndex::open(
                    &source,
                    &cache_root,
                    ArchiveId::new(generation.value()),
                    options,
                    &mut progress,
                    &token,
                );
                match result {
                    Ok(index) => {
                        let info = OpenedArchive {
                            generation,
                            archive: index.archive_id(),
                            source: index.source().to_path_buf(),
                            cache_path: index.cache_path().to_path_buf(),
                            fingerprint: index.fingerprint().clone(),
                            message_count: index.message_count(),
                        };
                        let attach = Command::Attach(Box::new(info.clone()));
                        let _ = reader.send(attach);
                        let _ = background.send(Command::Attach(Box::new(info.clone())));
                        open = Some((generation, index));
                        if events.send(ServiceEvent::Opened(info)).is_err() {
                            return;
                        }
                    }
                    Err(error) => {
                        if events
                            .send(ServiceEvent::OpenFailed { generation, error })
                            .is_err()
                        {
                            return;
                        }
                    }
                }
            }
            Command::Close { generation } => {
                if open
                    .as_ref()
                    .is_some_and(|(current, _)| *current == generation)
                {
                    open = None;
                    let _ = reader.send(Command::Detach { generation });
                    let _ = background.send(Command::Detach { generation });
                }
                if events.send(ServiceEvent::Closed { generation }).is_err() {
                    return;
                }
            }
            Command::BuildView { tag, spec } => {
                if tag.revision < latest_view.load(Ordering::Relaxed) {
                    // A newer accepted request already superseded this one.
                    // A request equal to (or newer than) the recorded revision
                    // still runs: the UI may not have stored this tag yet.
                    continue;
                }
                let Some((generation, index)) = open.as_ref() else {
                    if events
                        .send(ServiceEvent::ViewFailed {
                            tag,
                            error: not_open(),
                        })
                        .is_err()
                    {
                        return;
                    }
                    continue;
                };
                if *generation != tag.generation {
                    continue;
                }
                let token = control.begin(JobKind::Searching, tag.revision);
                let mut progress = EventProgress::new(events.clone(), tag);
                let result = index.build_view(&spec, &mut progress, &token);
                let event = match result {
                    Ok(view) => ServiceEvent::ViewBuilt { tag, view },
                    Err(error) => ServiceEvent::ViewFailed { tag, error },
                };
                if events.send(event).is_err() {
                    return;
                }
            }
            // Attach, Detach and read work belong to the other lanes.
            _ => {}
        }
    }
}

fn reader_lane(
    receiver: Receiver<Command>,
    events: SyncSender<ServiceEvent>,
    _control: Arc<JobControl>,
) {
    let mut open: Option<(Generation, ArchiveReader)> = None;
    let mut unavailable: Option<String> = None;
    let mut pending: std::collections::VecDeque<Command> = std::collections::VecDeque::new();

    loop {
        let command = match pending.pop_front() {
            Some(command) => command,
            None => match receiver.recv() {
                Ok(command) => command,
                Err(_) => return,
            },
        };
        match command {
            Command::Attach(info) => {
                match ArchiveReader::open(&info.cache_path, &info.source, info.archive) {
                    Ok(reader) => {
                        open = Some((info.generation, reader));
                        unavailable = None;
                    }
                    Err(error) => {
                        open = None;
                        unavailable = Some(error.to_string());
                    }
                }
            }
            Command::Detach { generation } => {
                if open
                    .as_ref()
                    .is_some_and(|(current, _)| *current == generation)
                {
                    open = None;
                }
            }
            Command::Labels { tag } => {
                let Some(reader) = reader_for(&open, tag, &events, &unavailable) else {
                    continue;
                };
                let event = match reader.label_counts() {
                    Ok(labels) => ServiceEvent::Labels { tag, labels },
                    Err(error) => ServiceEvent::RequestFailed { tag, error },
                };
                if events.send(event).is_err() {
                    return;
                }
            }
            Command::Page {
                tag,
                view,
                offset,
                limit,
            } => {
                let Some(reader) = reader_for(&open, tag, &events, &unavailable) else {
                    continue;
                };
                let result = reader.rows(view, offset, limit);
                let event = match result {
                    Ok(rows) => {
                        let total = reader
                            .view(view)
                            .ok()
                            .flatten()
                            .map_or(rows.len() as u64, |info| info.total);
                        ServiceEvent::Page {
                            tag,
                            view,
                            offset,
                            total,
                            rows,
                        }
                    }
                    Err(error) => ServiceEvent::RequestFailed { tag, error },
                };
                if events.send(event).is_err() {
                    return;
                }
            }
            Command::Preview {
                tag,
                sequence,
                options,
            } => {
                // Latest wins: run only the newest preview already waiting,
                // and skip this one if a newer arrived while it decoded.
                let (mut newest_tag, mut newest_sequence, mut newest_options) =
                    (tag, sequence, options);
                while let Ok(next) = receiver.try_recv() {
                    match next {
                        Command::Preview {
                            tag,
                            sequence,
                            options,
                        } => {
                            newest_tag = tag;
                            newest_sequence = sequence;
                            newest_options = options;
                        }
                        other => pending.push_back(other),
                    }
                }
                let Some(reader) = reader_for(&open, newest_tag, &events, &unavailable) else {
                    continue;
                };
                let result = read_preview(reader, newest_sequence, newest_options);
                let mut superseded = false;
                while let Ok(next) = receiver.try_recv() {
                    match next {
                        Command::Preview {
                            tag,
                            sequence,
                            options,
                        } => {
                            pending.push_front(Command::Preview {
                                tag,
                                sequence,
                                options,
                            });
                            superseded = true;
                            break;
                        }
                        other => pending.push_back(other),
                    }
                }
                if superseded {
                    continue;
                }
                let event = match result {
                    Ok(preview) => ServiceEvent::Preview {
                        tag: newest_tag,
                        sequence: newest_sequence,
                        preview: Box::new(preview),
                    },
                    Err(error) => ServiceEvent::RequestFailed {
                        tag: newest_tag,
                        error,
                    },
                };
                if events.send(event).is_err() {
                    return;
                }
            }
            Command::RawPage {
                tag,
                sequence,
                offset,
                limit,
            } => {
                let Some(reader) = reader_for(&open, tag, &events, &unavailable) else {
                    continue;
                };
                let event = match read_raw_page(reader, sequence, offset, limit) {
                    Ok(page) => ServiceEvent::RawPage {
                        tag,
                        sequence,
                        page,
                    },
                    Err(error) => ServiceEvent::RequestFailed { tag, error },
                };
                if events.send(event).is_err() {
                    return;
                }
            }
            _ => {}
        }
    }
}

fn background_lane(
    receiver: Receiver<Command>,
    events: SyncSender<ServiceEvent>,
    control: Arc<JobControl>,
) {
    let mut open: Option<(Generation, ArchiveReader)> = None;
    let mut unavailable: Option<String> = None;

    for command in receiver {
        match command {
            Command::Attach(info) => {
                match ArchiveReader::open(&info.cache_path, &info.source, info.archive) {
                    Ok(reader) => {
                        open = Some((info.generation, reader));
                        unavailable = None;
                    }
                    Err(error) => {
                        open = None;
                        unavailable = Some(error.to_string());
                    }
                }
            }
            Command::Detach { generation } => {
                if open
                    .as_ref()
                    .is_some_and(|(current, _)| *current == generation)
                {
                    open = None;
                }
            }
            Command::Export {
                tag,
                scope,
                options,
                destination,
            } => {
                let Some(reader) = reader_for(&open, tag, &events, &unavailable) else {
                    continue;
                };
                let token = control.begin(JobKind::Exporting, 0);
                let mut progress = EventProgress::new(events.clone(), tag);
                let event = match export(
                    reader,
                    &scope,
                    &options,
                    &destination,
                    &mut progress,
                    &token,
                ) {
                    Ok(report) => ServiceEvent::Exported { tag, report },
                    Err(error) => ServiceEvent::RequestFailed { tag, error },
                };
                if events.send(event).is_err() {
                    return;
                }
            }
            Command::Statistics { tag } => {
                let Some(reader) = reader_for(&open, tag, &events, &unavailable) else {
                    continue;
                };
                let event = match ArchiveStats::compute(reader) {
                    Ok(stats) => ServiceEvent::Statistics {
                        tag,
                        stats: Box::new(stats),
                    },
                    Err(error) => ServiceEvent::RequestFailed { tag, error },
                };
                if events.send(event).is_err() {
                    return;
                }
            }
            Command::ExtractAttachment {
                tag,
                sequence,
                part_index,
                destination,
            } => {
                let Some(reader) = reader_for(&open, tag, &events, &unavailable) else {
                    continue;
                };
                let event = match extract_attachment_to(reader, sequence, part_index, &destination)
                {
                    Ok(path) => ServiceEvent::AttachmentSaved {
                        tag,
                        sequence,
                        part_index,
                        path,
                    },
                    Err(error) => ServiceEvent::RequestFailed { tag, error },
                };
                if events.send(event).is_err() {
                    return;
                }
            }
            Command::ExportAttachments {
                tag,
                scope,
                naming,
                destination,
            } => {
                let Some(reader) = reader_for(&open, tag, &events, &unavailable) else {
                    continue;
                };
                let token = control.begin(JobKind::Exporting, 0);
                let mut progress = EventProgress::new(events.clone(), tag);
                let event = match export_attachments(
                    reader,
                    &scope,
                    naming,
                    &destination,
                    &mut progress,
                    &token,
                ) {
                    Ok(report) => ServiceEvent::AttachmentsExported { tag, report },
                    Err(error) => ServiceEvent::RequestFailed { tag, error },
                };
                if events.send(event).is_err() {
                    return;
                }
            }
            Command::SaveFullBody {
                tag,
                sequence,
                destination,
            } => {
                let Some(reader) = reader_for(&open, tag, &events, &unavailable) else {
                    continue;
                };
                let event = match save_full_body(reader, sequence, &destination) {
                    Ok(path) => ServiceEvent::BodySaved {
                        tag,
                        sequence,
                        path,
                    },
                    Err(error) => ServiceEvent::RequestFailed { tag, error },
                };
                if events.send(event).is_err() {
                    return;
                }
            }
            Command::Merge {
                inputs,
                output,
                cache_root,
                options,
            } => {
                let token = control.begin(JobKind::Merging, 0);
                let mut progress = MergeProgressSink {
                    events: events.clone(),
                };
                let event = match merge::merge(
                    &inputs,
                    &output,
                    &cache_root,
                    &options,
                    &mut progress,
                    &token,
                ) {
                    Ok(report) => ServiceEvent::Merged { report },
                    Err(error) => ServiceEvent::MergeFailed { error },
                };
                if events.send(event).is_err() {
                    return;
                }
            }
            _ => {}
        }
    }
}

/// Progress from a merge, which has no archive generation of its own.
struct MergeProgressSink {
    events: SyncSender<ServiceEvent>,
}

impl ProgressSink for MergeProgressSink {
    fn report(&mut self, progress: Progress) {
        let _ = self
            .events
            .try_send(ServiceEvent::MergeProgress { progress });
    }
}

/// The lane's attached reader, or a suitable refusal for a request that does
/// not belong to it.
fn reader_for<'lane>(
    open: &'lane Option<(Generation, ArchiveReader)>,
    tag: RequestTag,
    events: &SyncSender<ServiceEvent>,
    unavailable: &Option<String>,
) -> Option<&'lane ArchiveReader> {
    match open {
        Some((generation, reader)) if *generation == tag.generation => Some(reader),
        // Belongs to an archive that was replaced; the UI has already stopped
        // waiting for it.
        Some(_) => None,
        _ => {
            let reason = unavailable
                .clone()
                .unwrap_or_else(|| "this archive is not open".to_string());
            let _ = events.send(ServiceEvent::RequestFailed {
                tag,
                error: ArchiveError::Unsupported(reason),
            });
            None
        }
    }
}

fn not_open() -> ArchiveError {
    ArchiveError::Unsupported("this archive is not open".to_string())
}

/// Forwards job progress as events, at most every [`PROGRESS_INTERVAL`].
struct EventProgress {
    events: SyncSender<ServiceEvent>,
    tag: RequestTag,
    last: Instant,
}

impl EventProgress {
    fn new(events: SyncSender<ServiceEvent>, tag: RequestTag) -> Self {
        Self {
            events,
            tag,
            last: Instant::now() - PROGRESS_INTERVAL,
        }
    }
}

impl ProgressSink for EventProgress {
    fn report(&mut self, progress: Progress) {
        if self.last.elapsed() < PROGRESS_INTERVAL {
            return;
        }
        self.last = Instant::now();
        let _ = self.events.try_send(ServiceEvent::Progress {
            tag: self.tag,
            progress,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opened(generation: Generation, source: &str) -> OpenedArchive {
        OpenedArchive {
            generation,
            archive: ArchiveId::new(generation.value()),
            source: PathBuf::from(source),
            cache_path: PathBuf::from("cache.redb"),
            fingerprint: SourceFingerprint {
                length: 0,
                modified_nanos: 0,
                prefix_sha256: [0; 32],
            },
            message_count: 3,
        }
    }

    #[test]
    fn opening_moves_through_explicit_states_and_close_returns_to_empty() {
        let mut state = SessionState::new();
        assert_eq!(*state.lifecycle(), Lifecycle::Empty);

        let generation = state.begin_open();
        assert!(matches!(
            state.lifecycle(),
            Lifecycle::Opening { generation: current } if *current == generation
        ));
        assert!(!state.is_ready());

        assert!(state.apply(&ServiceEvent::Opened(opened(generation, "a.mbox"))));
        assert!(state.is_ready());
        assert_eq!(
            state.archive().map(|info| info.source.as_path()),
            Some(Path::new("a.mbox"))
        );

        let closing = state.begin_close();
        assert_eq!(closing, Some(generation));
        assert!(matches!(state.lifecycle(), Lifecycle::Closing { .. }));
        assert!(state.apply(&ServiceEvent::Closed { generation }));
        assert_eq!(*state.lifecycle(), Lifecycle::Empty);
    }

    #[test]
    fn a_failed_open_is_visible_and_a_new_open_starts_clean() {
        let mut state = SessionState::new();
        let generation = state.begin_open();
        assert!(state.apply(&ServiceEvent::OpenFailed {
            generation,
            error: ArchiveError::NotMbox {
                path: PathBuf::from("notes.txt"),
            },
        }));
        assert!(matches!(state.lifecycle(), Lifecycle::Failed { .. }));
        assert!(!state.is_ready());

        let next = state.begin_open();
        assert!(next > generation);
        assert!(state.apply(&ServiceEvent::Opened(opened(next, "b.mbox"))));
        assert!(state.is_ready());
    }

    #[test]
    fn rapidly_switching_a_b_a_never_shows_the_old_archive() {
        let mut state = SessionState::new();
        let a1 = state.begin_open();
        assert!(state.apply(&ServiceEvent::Opened(opened(a1, "a.mbox"))));
        state.set_view(Some(7));
        assert!(state.accepts(&ServiceEvent::Page {
            tag: RequestTag {
                generation: a1,
                revision: 1
            },
            view: 7,
            offset: 0,
            total: 1,
            rows: Vec::new(),
        }));

        let b = state.begin_open();
        // A delayed result from A must not be applied while B opens.
        assert!(!state.accepts(&ServiceEvent::Page {
            tag: RequestTag {
                generation: a1,
                revision: 2
            },
            view: 7,
            offset: 0,
            total: 1,
            rows: Vec::new(),
        }));
        assert!(!state.apply(&ServiceEvent::Opened(opened(a1, "a.mbox"))));
        assert!(matches!(state.lifecycle(), Lifecycle::Opening { .. }));

        let a2 = state.begin_open();
        assert!(a2 > b);
        assert!(!state.apply(&ServiceEvent::Opened(opened(b, "b.mbox"))));
        assert!(state.apply(&ServiceEvent::Opened(opened(a2, "a.mbox"))));
        assert!(state.is_ready());
        assert_eq!(
            state.archive().map(|info| info.generation),
            Some(a2),
            "the second open of A is the current archive"
        );
    }

    #[test]
    fn results_for_another_view_or_message_are_not_accepted() {
        let mut state = SessionState::new();
        let generation = state.begin_open();
        assert!(state.apply(&ServiceEvent::Opened(opened(generation, "a.mbox"))));
        state.set_view(Some(4));
        state.set_selection(Some(9));
        let tag = RequestTag {
            generation,
            revision: 3,
        };
        assert!(state.accepts(&ServiceEvent::Page {
            tag,
            view: 4,
            offset: 0,
            total: 1,
            rows: Vec::new(),
        }));
        assert!(!state.accepts(&ServiceEvent::Page {
            tag,
            view: 5,
            offset: 0,
            total: 1,
            rows: Vec::new(),
        }));
        assert!(!state.accepts(&ServiceEvent::RawPage {
            tag,
            sequence: 8,
            page: RawPage {
                offset: 0,
                bytes: Vec::new(),
                complete: true,
            },
        }));
    }

    #[test]
    fn latest_wins_keeps_only_the_newest_request_kind() {
        let wins = LatestWins::new();
        let first = wins.request_preview();
        let second = wins.request_preview();
        assert!(!wins.is_latest_preview(first));
        assert!(wins.is_latest_preview(second));

        let view = wins.request_view();
        assert!(wins.is_latest_view(view));
        assert!(
            wins.is_latest_preview(second),
            "a view request does not supersede a preview"
        );
        assert!(wins.next_revision() > view);
    }

    #[test]
    fn only_the_newest_accepted_view_request_is_applied() {
        let mut state = SessionState::new();
        let generation = state.begin_open();
        assert!(state.apply(&ServiceEvent::Opened(opened(generation, "a.mbox"))));
        let first = RequestTag {
            generation,
            revision: 1,
        };
        let second = RequestTag {
            generation,
            revision: 2,
        };
        state.begin_view(first);
        state.begin_view(second);
        let view = ViewInfo {
            id: 9,
            spec: ViewSpec::default(),
            total: 2,
            complete: true,
            truncated: false,
        };
        assert!(!state.accepts(&ServiceEvent::ViewBuilt {
            tag: first,
            view: view.clone(),
        }));
        assert!(!state.accepts(&ServiceEvent::ViewFailed {
            tag: first,
            error: ArchiveError::Cancelled,
        }));
        assert!(state.accepts(&ServiceEvent::ViewBuilt {
            tag: second,
            view: view.clone(),
        }));
        state.set_view(Some(view.id));
        assert!(state.accepts(&ServiceEvent::ViewFailed {
            tag: second,
            error: ArchiveError::Cancelled,
        }));
    }

    #[test]
    fn a_new_open_clears_the_pending_view_request() {
        let mut state = SessionState::new();
        let first = state.begin_open();
        assert!(state.apply(&ServiceEvent::Opened(opened(first, "a.mbox"))));
        let tag = RequestTag {
            generation: first,
            revision: 3,
        };
        state.begin_view(tag);
        let second = state.begin_open();
        assert!(!state.accepts(&ServiceEvent::ViewBuilt {
            tag,
            view: ViewInfo {
                id: 1,
                spec: ViewSpec::default(),
                total: 0,
                complete: true,
                truncated: false,
            },
        }));
        assert_eq!(state.generation(), Some(second));
    }

    #[test]
    fn cancelling_an_old_view_leaves_a_newer_one_and_indexing_alone() {
        let control = JobControl::default();
        let older = control.begin(JobKind::Searching, 1);
        control.cancel_view_before(2);
        assert!(older.is_cancelled());

        let newer = control.begin(JobKind::Searching, 3);
        control.cancel_view_before(2);
        assert!(!newer.is_cancelled());

        let indexing = control.begin(JobKind::Indexing, 0);
        control.cancel_view_before(4);
        assert!(!indexing.is_cancelled());
    }

    #[test]
    fn a_cancel_before_a_job_begins_is_not_lost() {
        let control = JobControl::default();
        control.cancel();
        let token = control.begin(JobKind::Searching, 1);
        assert!(token.is_cancelled());
        // The flag is consumed once.
        let next = control.begin(JobKind::Searching, 2);
        assert!(!next.is_cancelled());
    }
}

//! The window's archive session: worker ownership, lifecycle and paged reads.
//!
//! The GPUI window must never touch a database or a mailbox. [`ArchiveSession`]
//! owns the three worker lanes, decides which generation is current through
//! [`SessionState`], and turns worker events into owned updates the window can
//! apply. It has no GPUI dependency, so opening, reopening, view building and
//! paging are all testable headlessly.

use std::path::Path;
use std::path::PathBuf;

use mbox_archive::preview::Preview;
use mbox_archive::preview::RawPage;
use mbox_archive::preview::ReadOptions;
use mbox_archive::ArchiveService;
use mbox_archive::ArchiveStats;
use mbox_archive::Direction;
use mbox_archive::ExportNaming;
use mbox_archive::ExportOptions;
use mbox_archive::ExportReport;
use mbox_archive::ExportScope;
use mbox_archive::Generation;
use mbox_archive::IndexOptions;
use mbox_archive::Lifecycle;
use mbox_archive::MergeOptions;
use mbox_archive::MergeReport;
use mbox_archive::OpenedArchive;
use mbox_archive::Progress;
use mbox_archive::Row;
use mbox_archive::ServiceEvent;
use mbox_archive::SessionState;
use mbox_archive::SortKey;
use mbox_archive::Submit;
use mbox_archive::ViewInfo;
use mbox_archive::ViewSpec;

/// Rows a first page asks for. The table's own paged source asks for what it
/// is missing later; this primes the viewport so the first paint has content.
pub const FIRST_PAGE: u32 = 200;

/// How many worker events one pump applies. A long index run produces progress
/// and pages quickly; the window drains them in bounded slices so a frame stays
/// responsive.
pub const PUMP_EVENTS: usize = 64;

/// A session command that could not be started.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SessionError {
    /// The worker lanes could not be spawned.
    #[error("the archive workers could not start: {0}")]
    Start(String),
    /// A command needs an open archive.
    #[error("no archive is open")]
    NoArchive,
    /// A page request needs a built view.
    #[error("no view is ready")]
    NoView,
    /// The lane queue is full; retry after the next pump.
    #[error("the archive worker is busy; try again")]
    Busy,
    /// The worker threads have stopped.
    #[error("the archive worker has stopped")]
    Closed,
}

/// One worker event the window may apply.
#[derive(Debug)]
#[non_exhaustive]
pub enum SessionUpdate {
    /// The archive opened and its index is ready.
    Opened(OpenedArchive),
    /// An open failed; the generation is no longer current.
    OpenFailed(String),
    /// The archive was released.
    Closed,
    /// A view was built.
    ViewBuilt(ViewInfo),
    /// The current search or sort failed; the previous view stays.
    ViewFailed(String),
    /// The archive's labels and their counts.
    Labels(Vec<(String, u64)>),
    /// A page of the current view.
    Page {
        /// Store identity of the view.
        view: u64,
        /// Ordinal of the first row.
        offset: u64,
        /// Rows in the view when the page was read.
        total: u64,
        /// The rows.
        rows: Vec<Row>,
    },
    /// A decoded message.
    Preview {
        /// Message sequence.
        sequence: u64,
        /// The decoded preview.
        preview: Box<Preview>,
    },
    /// A raw source page.
    RawPage {
        /// Message sequence.
        sequence: u64,
        /// The page.
        page: RawPage,
    },
    /// Progress from a long job.
    Progress(Progress),
    /// A request failed.
    Failed(String),
    /// An export finished.
    Exported(ExportReport),
    /// Statistics were computed.
    Statistics(Box<ArchiveStats>),
    /// One attachment was written.
    AttachmentSaved {
        /// Message the part belongs to.
        sequence: u64,
        /// MIME part identity.
        part_index: usize,
        /// Where the file went.
        path: PathBuf,
    },
    /// A bulk attachment export finished.
    AttachmentsExported(mbox_archive::AttachmentReport),
    /// A full message body was written.
    BodySaved {
        /// Message the body belongs to.
        sequence: u64,
        /// Where the file went.
        path: PathBuf,
    },
    /// A merge finished, possibly cancelled.
    Merged(MergeReport),
    /// Progress from a merge.
    MergeProgress(Progress),
    /// A merge failed.
    MergeFailed(String),
}

impl SessionUpdate {
    /// The event as user-facing text, for the status line and alerts.
    #[must_use]
    pub fn describe(&self) -> String {
        match self {
            Self::Opened(info) => format!("{} messages", info.message_count),
            Self::OpenFailed(message) => format!("The archive could not be opened: {message}"),
            Self::Closed => "Archive closed".into(),
            Self::ViewBuilt(view) => format!("{} messages", view.total),
            Self::ViewFailed(message) => format!("The search failed: {message}"),
            Self::Labels(labels) => format!("{} labels", labels.len()),
            Self::Page { total, .. } => format!("{total} messages"),
            Self::Preview { .. } => "Message ready".into(),
            Self::RawPage { .. } => "Source ready".into(),
            Self::Progress(progress) => progress_line(progress),
            Self::Failed(message) => message.clone(),
            Self::Exported(report) => format!("Exported to {}", report.destination.display()),
            Self::AttachmentSaved { path, .. } => {
                format!("Saved attachment to {}", path.display())
            }
            Self::AttachmentsExported(report) => format!(
                "Saved {} attachment files to {}",
                report.written,
                report.destination.display()
            ),
            Self::BodySaved { path, .. } => format!("Saved the full body to {}", path.display()),
            Self::Statistics(stats) => stats
                .summary_lines()
                .first()
                .cloned()
                .unwrap_or_else(|| "Statistics ready".into()),
            Self::Merged(report) => report.summary(),
            Self::MergeProgress(progress) => progress_line(progress),
            Self::MergeFailed(message) => message.clone(),
        }
    }
}

/// A one-line progress description: the job and its fraction when known.
fn progress_line(progress: &Progress) -> String {
    let job = match progress.kind {
        mbox_archive::JobKind::Indexing => "Indexing",
        mbox_archive::JobKind::Searching => "Searching",
        mbox_archive::JobKind::Threading => "Threading",
        mbox_archive::JobKind::Exporting => "Exporting",
        mbox_archive::JobKind::Merging => "Merging",
        mbox_archive::JobKind::Statistics => "Statistics",
        // A future job kind still has a truthful generic label.
        _ => "Working",
    };
    match progress.total {
        Some(total) if total > 0 => {
            let percent = progress.completed.saturating_mul(100) / total;
            format!("{job}: {percent}%")
        }
        _ => format!("{job}: {} done", progress.completed),
    }
}

/// The worker service, the current generation and the current view.
pub struct ArchiveSession {
    service: ArchiveService,
    state: SessionState,
    cache_root: PathBuf,
    view: Option<ViewInfo>,
    progress: Option<Progress>,
    preview_options: ReadOptions,
}

impl ArchiveSession {
    /// Start the worker lanes. `cache_root` is the application's own cache
    /// directory; nothing is ever written next to a source archive.
    pub fn start(cache_root: PathBuf) -> Result<Self, SessionError> {
        let service =
            ArchiveService::start().map_err(|error| SessionError::Start(error.to_string()))?;
        Ok(Self {
            service,
            state: SessionState::new(),
            cache_root,
            view: None,
            progress: None,
            preview_options: ReadOptions::default(),
        })
    }

    /// The lifecycle the window is in.
    #[must_use]
    pub fn lifecycle(&self) -> &Lifecycle {
        self.state.lifecycle()
    }

    /// Whether an archive is open and readable.
    #[must_use]
    pub fn is_ready(&self) -> bool {
        self.state.is_ready()
    }

    /// The open archive, when ready.
    #[must_use]
    pub fn archive(&self) -> Option<&OpenedArchive> {
        self.state.archive()
    }

    /// The current generation, in any lifecycle state.
    #[must_use]
    pub fn generation(&self) -> Option<Generation> {
        self.state.generation()
    }

    /// The current view, once one is published.
    #[must_use]
    pub fn view(&self) -> Option<&ViewInfo> {
        self.view.as_ref()
    }

    /// The message the reader is showing, as the session records it.
    #[must_use]
    pub fn selection(&self) -> Option<u64> {
        self.state.selection()
    }

    /// The last progress report, if a job is running.
    #[must_use]
    pub fn progress(&self) -> Option<&Progress> {
        self.progress.as_ref()
    }

    /// The failure text when the last open failed.
    #[must_use]
    pub fn failure(&self) -> Option<&str> {
        match self.state.lifecycle() {
            Lifecycle::Failed { error, .. } => Some(error.as_str()),
            _ => None,
        }
    }

    /// Open `source`, cancelling the previous generation's work.
    pub fn open(&mut self, source: &Path) -> Result<Generation, SessionError> {
        self.open_with(source, IndexOptions::default())
    }

    /// Rebuild the cache for the open archive, ignoring a still-valid index.
    pub fn rebuild(&mut self) -> Result<Generation, SessionError> {
        let source = self
            .archive()
            .map(|archive| archive.source.clone())
            .ok_or(SessionError::NoArchive)?;
        self.open_with(
            &source,
            IndexOptions {
                force_rebuild: true,
            },
        )
    }

    /// The application cache directory this session builds indexes under.
    #[must_use]
    pub fn cache_root(&self) -> &Path {
        &self.cache_root
    }

    /// Compute archive statistics on the background lane.
    pub fn request_statistics(&mut self) -> Result<(), SessionError> {
        let generation = self.generation().ok_or(SessionError::NoArchive)?;
        let tag = self.service.handle().tag(generation);
        Self::accepted(self.service.handle().statistics(tag))
    }

    /// Merge mailboxes into one on the background lane. This needs no open
    /// archive: merging is a tool, not a projection of the current result.
    pub fn merge(
        &self,
        inputs: Vec<PathBuf>,
        output: PathBuf,
        options: MergeOptions,
    ) -> Result<(), SessionError> {
        Self::accepted(
            self.service
                .handle()
                .merge(inputs, output, &self.cache_root, options),
        )
    }

    fn open_with(
        &mut self,
        source: &Path,
        options: IndexOptions,
    ) -> Result<Generation, SessionError> {
        let generation = self.state.begin_open();
        self.view = None;
        self.progress = None;
        let submit = self
            .service
            .handle()
            .open(generation, source, &self.cache_root, options);
        Self::accepted(submit).map(|()| generation)
    }

    /// Release the current archive. A new open may follow immediately.
    pub fn close(&mut self) -> Result<(), SessionError> {
        let Some(generation) = self.state.begin_close() else {
            return Ok(());
        };
        self.view = None;
        self.progress = None;
        Self::accepted(self.service.handle().close(generation))
    }

    /// Build the default view: every message, newest first.
    pub fn request_default_view(&mut self) -> Result<(), SessionError> {
        self.request_view(ViewSpec {
            query: String::new(),
            label: None,
            sort: SortKey::Date,
            direction: Direction::Descending,
            threaded: false,
            within: None,
            only: None,
        })
    }

    /// Build `spec`, replacing the current result set.
    pub fn request_view(&mut self, spec: ViewSpec) -> Result<(), SessionError> {
        let generation = self.generation().ok_or(SessionError::NoArchive)?;
        let tag = self.service.handle().tag(generation);
        Self::accepted(self.service.handle().build_view(tag, spec))?;
        self.state.begin_view(tag);
        Ok(())
    }

    /// Ask for the archive's labels and their counts.
    pub fn request_labels(&mut self) -> Result<(), SessionError> {
        let generation = self.generation().ok_or(SessionError::NoArchive)?;
        let tag = self.service.handle().tag(generation);
        Self::accepted(self.service.handle().labels(tag))
    }

    /// Ask for one page of the current view.
    pub fn request_page(&mut self, offset: u64, limit: u32) -> Result<(), SessionError> {
        let Some(view) = self.state.view() else {
            return Err(SessionError::NoView);
        };
        let generation = self.generation().ok_or(SessionError::NoArchive)?;
        let tag = self.service.handle().tag(generation);
        Self::accepted(
            self.service
                .handle()
                .page(tag, view, offset, limit.min(256)),
        )
    }

    /// Record which message the reader is showing, so its preview is accepted.
    pub fn select(&mut self, sequence: Option<u64>) {
        self.state.set_selection(sequence);
    }

    /// Ask for the decoded message at `sequence`.
    pub fn request_preview(&mut self, sequence: u64) -> Result<(), SessionError> {
        let generation = self.generation().ok_or(SessionError::NoArchive)?;
        let tag = self.service.handle().tag(generation);
        Self::accepted(
            self.service
                .handle()
                .preview(tag, sequence, self.preview_options),
        )
    }

    /// Change the preview budgets. The next selection uses the new bounds.
    pub fn set_preview_options(&mut self, options: ReadOptions) {
        self.preview_options = options;
    }

    /// Ask for one page of a message's raw source.
    pub fn request_raw_page(
        &mut self,
        sequence: u64,
        offset: u64,
        limit: u32,
    ) -> Result<(), SessionError> {
        let generation = self.generation().ok_or(SessionError::NoArchive)?;
        let tag = self.service.handle().tag(generation);
        Self::accepted(self.service.handle().raw_page(tag, sequence, offset, limit))
    }

    /// Write one attachment of one message to `destination`.
    pub fn extract_attachment(
        &mut self,
        sequence: u64,
        part_index: usize,
        destination: PathBuf,
    ) -> Result<(), SessionError> {
        let generation = self.generation().ok_or(SessionError::NoArchive)?;
        let tag = self.service.handle().tag(generation);
        Self::accepted(self.service.handle().extract_attachment(
            tag,
            sequence,
            part_index,
            destination,
        ))
    }

    /// Write every attachment in `scope` under `destination`.
    pub fn export_attachments(
        &mut self,
        scope: ExportScope,
        naming: ExportNaming,
        destination: PathBuf,
    ) -> Result<(), SessionError> {
        let generation = self.generation().ok_or(SessionError::NoArchive)?;
        let tag = self.service.handle().tag(generation);
        Self::accepted(
            self.service
                .handle()
                .export_attachments(tag, scope, naming, destination),
        )
    }

    /// Run a bounded export of `scope` in `options`.
    pub fn export(
        &mut self,
        scope: ExportScope,
        options: ExportOptions,
        destination: PathBuf,
    ) -> Result<(), SessionError> {
        let generation = self.generation().ok_or(SessionError::NoArchive)?;
        let tag = self.service.handle().tag(generation);
        Self::accepted(
            self.service
                .handle()
                .export(tag, scope, options, destination),
        )
    }

    /// Write the full body of `sequence` to `destination`.
    pub fn save_full_body(
        &mut self,
        sequence: u64,
        destination: PathBuf,
    ) -> Result<(), SessionError> {
        let generation = self.generation().ok_or(SessionError::NoArchive)?;
        let tag = self.service.handle().tag(generation);
        Self::accepted(
            self.service
                .handle()
                .save_full_body(tag, sequence, destination),
        )
    }

    /// Drain up to `max` worker events and translate the ones that belong to
    /// the current generation, view and selection.
    pub fn pump(&mut self, max: usize) -> Vec<SessionUpdate> {
        let mut updates = Vec::new();
        for _ in 0..max {
            let Some(event) = self.service.try_recv() else {
                break;
            };
            self.state.apply(&event);
            let accepted = self.state.accepts(&event);
            match event {
                ServiceEvent::Opened(info) => updates.push(SessionUpdate::Opened(info)),
                ServiceEvent::OpenFailed { error, .. } => {
                    self.progress = None;
                    updates.push(SessionUpdate::OpenFailed(error.to_string()));
                }
                ServiceEvent::Closed { .. } => updates.push(SessionUpdate::Closed),
                ServiceEvent::ViewBuilt { view, .. } if accepted => {
                    self.state.set_view(Some(view.id));
                    self.progress = None;
                    self.view = Some(view.clone());
                    updates.push(SessionUpdate::ViewBuilt(view));
                }
                ServiceEvent::ViewFailed { error, .. } if accepted => {
                    self.progress = None;
                    updates.push(SessionUpdate::ViewFailed(error.to_string()));
                }
                ServiceEvent::Labels { labels, .. } if accepted => {
                    updates.push(SessionUpdate::Labels(labels));
                }
                ServiceEvent::Page {
                    view,
                    offset,
                    total,
                    rows,
                    ..
                } if accepted => {
                    updates.push(SessionUpdate::Page {
                        view,
                        offset,
                        total,
                        rows,
                    });
                }
                ServiceEvent::Preview {
                    sequence, preview, ..
                } if accepted => updates.push(SessionUpdate::Preview { sequence, preview }),
                ServiceEvent::RawPage { sequence, page, .. } if accepted => {
                    updates.push(SessionUpdate::RawPage { sequence, page });
                }
                ServiceEvent::Progress { progress, .. } if accepted => {
                    self.progress = Some(progress);
                    updates.push(SessionUpdate::Progress(progress));
                }
                ServiceEvent::Exported { report, .. } if accepted => {
                    updates.push(SessionUpdate::Exported(report));
                }
                ServiceEvent::Statistics { stats, .. } if accepted => {
                    updates.push(SessionUpdate::Statistics(stats));
                }
                ServiceEvent::AttachmentSaved {
                    sequence,
                    part_index,
                    path,
                    ..
                } if accepted => updates.push(SessionUpdate::AttachmentSaved {
                    sequence,
                    part_index,
                    path,
                }),
                ServiceEvent::AttachmentsExported { report, .. } if accepted => {
                    updates.push(SessionUpdate::AttachmentsExported(report));
                }
                ServiceEvent::BodySaved { sequence, path, .. } if accepted => {
                    updates.push(SessionUpdate::BodySaved { sequence, path })
                }
                ServiceEvent::RequestFailed { error, .. } if accepted => {
                    updates.push(SessionUpdate::Failed(error.to_string()));
                }
                ServiceEvent::Merged { report } => {
                    updates.push(SessionUpdate::Merged(report));
                }
                ServiceEvent::MergeProgress { progress } => {
                    updates.push(SessionUpdate::MergeProgress(progress));
                }
                ServiceEvent::MergeFailed { error } => {
                    updates.push(SessionUpdate::MergeFailed(error.to_string()));
                }
                _ => {}
            }
        }
        updates
    }

    /// Stop every worker job without waiting for the queues.
    pub fn cancel(&self) {
        self.service.handle().cancel_all();
    }

    fn accepted(submit: Submit) -> Result<(), SessionError> {
        match submit {
            Submit::Accepted => Ok(()),
            Submit::Busy => Err(SessionError::Busy),
            Submit::Closed | Submit::Stale => Err(SessionError::Closed),
            // A variant added later is not known to be accepted. Report it
            // as the recoverable failure instead of claiming the command
            // landed or that the worker is gone.
            _ => Err(SessionError::Busy),
        }
    }
}

impl Drop for ArchiveSession {
    fn drop(&mut self) {
        // Stop any scan before the senders disappear, so a dropped window does
        // not leave a lane finishing a long index build.
        self.cancel();
    }
}

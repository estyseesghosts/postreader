//! Cooperative cancellation and progress reports.
//!
//! Workers publish progress at a bounded rate; the UI coalesces it. A cancel
//! token is cheap to clone and checked at I/O boundaries, never only at the
//! end of a job.

use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::sync::Arc;

/// A shared cancellation flag.
#[derive(Debug, Clone, Default)]
pub struct CancelToken {
    flag: Arc<AtomicBool>,
}

impl CancelToken {
    /// A token that is not cancelled.
    pub fn new() -> Self {
        Self::default()
    }

    /// Ask the owning job to stop.
    pub fn cancel(&self) {
        self.flag.store(true, Ordering::Relaxed);
    }

    /// Whether cancellation was requested.
    pub fn is_cancelled(&self) -> bool {
        self.flag.load(Ordering::Relaxed)
    }
}

/// Which kind of work a progress report describes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum JobKind {
    /// Streaming the source into the index.
    Indexing,
    /// Evaluating a query.
    Searching,
    /// Grouping messages into conversations.
    Threading,
    /// Writing exported files.
    Exporting,
    /// Combining several mailboxes into one.
    Merging,
    /// Computing archive statistics.
    Statistics,
}

/// A progress report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    /// Work being done.
    pub kind: JobKind,
    /// Units completed: bytes for indexing, messages for other jobs.
    pub completed: u64,
    /// Total units, when known.
    pub total: Option<u64>,
    /// Intermediate matches or files, when meaningful.
    pub produced: u64,
}

impl Progress {
    /// A report with a known total.
    pub fn determinate(kind: JobKind, completed: u64, total: u64, produced: u64) -> Self {
        Self {
            kind,
            completed,
            total: Some(total),
            produced,
        }
    }

    /// A report whose total is not known yet.
    pub fn indeterminate(kind: JobKind, completed: u64, produced: u64) -> Self {
        Self {
            kind,
            completed,
            total: None,
            produced,
        }
    }
}

/// Receives progress reports.
///
/// Implementations must not block for long: the report is called from the job
/// thread, and a slow consumer slows the job it is watching.
pub trait ProgressSink: Send {
    /// Publish one report.
    fn report(&mut self, progress: Progress);
}

impl<F> ProgressSink for F
where
    F: FnMut(Progress) + Send,
{
    fn report(&mut self, progress: Progress) {
        self(progress);
    }
}

/// A sink that discards reports, for tests and callers that do not display
/// progress.
#[derive(Debug, Default)]
pub struct NoProgress;

impl ProgressSink for NoProgress {
    fn report(&mut self, _progress: Progress) {}
}

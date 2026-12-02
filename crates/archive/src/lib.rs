//! Headless archive operations for the MBOX desktop reader.
//!
//! The crate owns everything that touches an archive on disk: the persistent
//! index, source validation, bounded message reads, paged search, sorting,
//! threads, statistics and export jobs. It has no GUI dependency, so the same
//! code backs the window, the tests and the benchmark harness.

#![forbid(unsafe_code)]

pub mod access;
pub mod body;
pub mod builder;
pub mod error;
pub mod export;
pub mod fingerprint;
pub mod identity;
pub mod index;
pub mod merge;
pub mod preview;
pub mod progress;
pub mod query;
pub mod row;
pub mod schema;
pub mod service;
pub mod source;
pub mod stats;

pub use access::ArchiveReader;
pub use access::IndexRead;
pub use access::MAX_PAGE;
pub use builder::IndexOptions;
pub use error::ArchiveError;
pub use error::Result;
pub use export::export;
pub use export::export_attachments;
pub use export::extract_attachment;
pub use export::extract_attachment_to;
pub use export::save_full_body;
pub use export::AttachmentReport;
pub use export::ExportFormat;
pub use export::ExportNaming;
pub use export::ExportOptions;
pub use export::ExportReport;
pub use export::ExportScope;
pub use export::HtmlExportOptions;
pub use identity::ArchiveId;
pub use identity::MessageId;
pub use identity::Revision;
pub use index::ArchiveIndex;
pub use merge::merge;
pub use merge::MergeOptions;
pub use merge::MergeReport;
pub use progress::CancelToken;
pub use progress::JobKind;
pub use progress::NoProgress;
pub use progress::Progress;
pub use progress::ProgressSink;
pub use query::query_needs_body_scan;
pub use query::query_problems;
pub use row::Direction;
pub use row::Row;
pub use row::SortKey;
pub use row::ViewInfo;
pub use row::ViewKind;
pub use row::ViewSpec;
pub use service::ArchiveService;
pub use service::Generation;
pub use service::Lifecycle;
pub use service::OpenedArchive;
pub use service::RequestTag;
pub use service::ServiceEvent;
pub use service::ServiceHandle;
pub use service::SessionState;
pub use service::Submit;
pub use stats::ArchiveStats;

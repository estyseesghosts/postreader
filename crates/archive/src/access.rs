//! Read-only access to a published index from another worker thread.
//!
//! The index lane owns the single writing handle (redb's default mode allows
//! one writer per database). Preview, paging, export and statistics run on
//! other lanes, which must not borrow that handle. Each opens its own
//! [`redb::ReadOnlyDatabase`] over the same cache file: redb shares the file
//! with the live writer and follows its commits, and no handle is moved
//! between threads.
//!
//! [`IndexRead`] is the small surface those lanes need. [`crate::index::ArchiveIndex`]
//! and [`ArchiveReader`] both implement it, so a job is written once and runs
//! on either.

use std::path::Path;
use std::path::PathBuf;

use mboxshell::model::mail::MailEntry;
use redb::ReadableDatabase;
use redb::ReadableMultimapTable;
use redb::ReadableTable;

use crate::error::ArchiveError;
use crate::error::Result;
use crate::fingerprint::SourceFingerprint;
use crate::identity::ArchiveId;
use crate::identity::MessageId;
use crate::row::Row;
use crate::row::ViewInfo;
use crate::schema;
use crate::schema::StoredView;
use crate::schema::StoredViewRow;

/// Most rows one page request may ask for.
///
/// A caller that wants more can ask again; the cap keeps a single request from
/// becoming an accidental all-row read.
pub const MAX_PAGE: u32 = 512;

/// What every archive job needs from an index.
pub trait IndexRead {
    /// The open store.
    fn database(&self) -> &dyn ReadableDatabase;

    /// Source path as the user opened it.
    fn source(&self) -> &Path;

    /// Cache file backing this index.
    fn cache_path(&self) -> &Path;

    /// Fingerprint the cache was built from.
    fn fingerprint(&self) -> &SourceFingerprint;

    /// Identity issued for this open.
    fn archive_id(&self) -> ArchiveId;

    /// Number of messages.
    fn message_count(&self) -> u64;

    /// Stable identity for a sequence.
    fn message_id(&self, sequence: u64) -> MessageId {
        MessageId::new(self.archive_id(), sequence)
    }

    /// Decode the full entry for one message.
    fn entry(&self, sequence: u64) -> Result<MailEntry> {
        read_entry(self.database(), sequence)
    }

    /// Read one page of rows from a view.
    fn rows(&self, view: u64, offset: u64, limit: u32) -> Result<Vec<Row>> {
        read_rows(self.database(), self.archive_id(), view, offset, limit)
    }

    /// Labels present in the archive and how many messages carry each.
    fn label_counts(&self) -> Result<Vec<(String, u64)>> {
        read_label_counts(self.database())
    }

    /// Describe a published view.
    fn view(&self, view: u64) -> Result<Option<ViewInfo>> {
        read_view(self.database(), view)
    }
}

/// Decode one entry, checking it belongs to the sequence asked for.
pub(crate) fn read_entry(database: &dyn ReadableDatabase, sequence: u64) -> Result<MailEntry> {
    let transaction = database.begin_read()?;
    let table = transaction.open_table(schema::ENTRIES)?;
    let guard = table
        .get(sequence)?
        .ok_or_else(|| ArchiveError::Unsupported(format!("no message at {sequence}")))?;
    let entry: MailEntry = postcard::from_bytes(guard.value()).map_err(|error| {
        ArchiveError::Unsupported(format!("message {sequence} cannot be decoded: {error}"))
    })?;
    if entry.sequence != sequence {
        return Err(ArchiveError::Unsupported(format!(
            "message {sequence} decoded with sequence {}",
            entry.sequence
        )));
    }
    Ok(entry)
}

/// Read one bounded page of rows from a published view.
pub(crate) fn read_rows(
    database: &dyn ReadableDatabase,
    archive: ArchiveId,
    view: u64,
    offset: u64,
    limit: u32,
) -> Result<Vec<Row>> {
    let limit = u64::from(limit.min(MAX_PAGE));
    if limit == 0 {
        return Ok(Vec::new());
    }
    let end = offset.saturating_add(limit);
    let transaction = database.begin_read()?;
    let view_rows = transaction.open_table(schema::VIEW_ROWS)?;
    let messages = transaction.open_table(schema::MESSAGES)?;

    let mut page = Vec::with_capacity(usize::try_from(limit).unwrap_or(0));
    for item in view_rows.range((view, offset)..(view, end))? {
        let (_key, value) = item?;
        let stored: StoredViewRow = postcard::from_bytes(value.value()).map_err(|error| {
            ArchiveError::Unsupported(format!("view row cannot be decoded: {error}"))
        })?;
        let guard = messages.get(stored.sequence)?.ok_or_else(|| {
            ArchiveError::Unsupported(format!(
                "view points at missing message {}",
                stored.sequence
            ))
        })?;
        let row: schema::StoredRow = postcard::from_bytes(guard.value()).map_err(|error| {
            ArchiveError::Unsupported(format!(
                "message {} row cannot be decoded: {error}",
                stored.sequence
            ))
        })?;
        page.push(row.as_row(archive, stored.sequence, stored.thread));
    }
    Ok(page)
}

/// Count messages under each label.
pub(crate) fn read_label_counts(database: &dyn ReadableDatabase) -> Result<Vec<(String, u64)>> {
    let transaction = database.begin_read()?;
    let table = transaction.open_multimap_table(schema::LABELS)?;
    let mut counts = Vec::new();
    for item in table.iter()? {
        let (label, values) = item?;
        let mut count = 0u64;
        for value in values {
            let _ = value?;
            count += 1;
        }
        counts.push((label.value().to_string(), count));
    }
    counts.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(counts)
}

/// Describe one published view.
pub(crate) fn read_view(database: &dyn ReadableDatabase, view: u64) -> Result<Option<ViewInfo>> {
    let transaction = database.begin_read()?;
    let table = transaction.open_table(schema::VIEWS)?;
    let Some(guard) = table.get(view)? else {
        return Ok(None);
    };
    let stored: StoredView = postcard::from_bytes(guard.value()).map_err(|error| {
        ArchiveError::Unsupported(format!("view metadata cannot be decoded: {error}"))
    })?;
    Ok(Some(stored.as_info(view)))
}

/// A read-only handle on a published index.
///
/// Open it on the thread that will use it. The handle never writes, so several
/// lanes can hold one each while the index lane keeps the writing handle.
pub struct ArchiveReader {
    database: redb::ReadOnlyDatabase,
    source: PathBuf,
    cache_path: PathBuf,
    fingerprint: SourceFingerprint,
    archive: ArchiveId,
    message_count: u64,
}

impl std::fmt::Debug for ArchiveReader {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ArchiveReader")
            .field("source", &self.source)
            .field("cache_path", &self.cache_path)
            .field("message_count", &self.message_count)
            .finish_non_exhaustive()
    }
}

impl ArchiveReader {
    /// Open a published cache without building or changing it.
    ///
    /// A cache that is missing, of another schema version or for a source that
    /// has since changed is refused; the index lane is the only place that
    /// rebuilds.
    pub fn open(cache_path: &Path, source: &Path, archive: ArchiveId) -> Result<Self> {
        let database = schema::open_read_only(cache_path).map_err(|error| ArchiveError::Cache {
            path: cache_path.to_path_buf(),
            reason: error.to_string(),
        })?;
        let message_count = schema::validate(&database).map_err(|error| match error {
            ArchiveError::Cache { reason, .. } => ArchiveError::Cache {
                path: cache_path.to_path_buf(),
                reason,
            },
            other => other,
        })?;
        let fingerprint =
            schema::load_fingerprint(&database)?.ok_or_else(|| ArchiveError::Cache {
                path: cache_path.to_path_buf(),
                reason: "the cache records no source fingerprint".to_string(),
            })?;
        if !fingerprint.matches(source) {
            return Err(ArchiveError::SourceChanged {
                path: source.to_path_buf(),
            });
        }
        Ok(Self {
            database,
            source: source.to_path_buf(),
            cache_path: cache_path.to_path_buf(),
            fingerprint,
            archive,
            message_count,
        })
    }

    /// Decode the full entry for one message.
    pub fn entry(&self, sequence: u64) -> Result<MailEntry> {
        read_entry(&self.database, sequence)
    }

    /// Read one page of rows.
    pub fn rows(&self, view: u64, offset: u64, limit: u32) -> Result<Vec<Row>> {
        read_rows(&self.database, self.archive, view, offset, limit)
    }

    /// Labels and their counts.
    pub fn label_counts(&self) -> Result<Vec<(String, u64)>> {
        read_label_counts(&self.database)
    }

    /// Describe one published view.
    pub fn view(&self, view: u64) -> Result<Option<ViewInfo>> {
        read_view(&self.database, view)
    }
}

impl IndexRead for ArchiveReader {
    fn database(&self) -> &dyn ReadableDatabase {
        &self.database
    }

    fn source(&self) -> &Path {
        &self.source
    }

    fn cache_path(&self) -> &Path {
        &self.cache_path
    }

    fn fingerprint(&self) -> &SourceFingerprint {
        &self.fingerprint
    }

    fn archive_id(&self) -> ArchiveId {
        self.archive
    }

    fn message_count(&self) -> u64 {
        self.message_count
    }

    fn entry(&self, sequence: u64) -> Result<MailEntry> {
        read_entry(&self.database, sequence)
    }

    fn rows(&self, view: u64, offset: u64, limit: u32) -> Result<Vec<Row>> {
        read_rows(&self.database, self.archive, view, offset, limit)
    }

    fn label_counts(&self) -> Result<Vec<(String, u64)>> {
        read_label_counts(&self.database)
    }

    fn view(&self, view: u64) -> Result<Option<ViewInfo>> {
        read_view(&self.database, view)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builder::IndexOptions;
    use crate::index::ArchiveIndex;
    use crate::progress::CancelToken;
    use crate::progress::NoProgress;
    use crate::row::ViewSpec;

    fn fixture(path: &Path) {
        let mut data = String::new();
        for index in 0..8 {
            data.push_str(&format!(
                "From a@b Thu Jan 01 00:00:00 2024\n\
                 Subject: Message {index}\n\
                 Date: Mon, 01 Jan 2024 10:00:00 +0000\n\
                 Message-ID: <{index}@example.com>\n\nbody {index}\n\n"
            ));
        }
        std::fs::write(path, data).expect("fixture");
    }

    #[test]
    fn a_read_only_handle_works_while_the_index_lane_writes() {
        let dir = tempfile::tempdir().expect("tempdir");
        let source = dir.path().join("inbox.mbox");
        fixture(&source);
        let cache = dir.path().join("cache");
        let index = ArchiveIndex::open(
            &source,
            &cache,
            ArchiveId::new(1),
            IndexOptions::default(),
            &mut NoProgress,
            &CancelToken::new(),
        )
        .expect("index");
        let view = index
            .build_view(&ViewSpec::default(), &mut NoProgress, &CancelToken::new())
            .expect("view");

        let reader = ArchiveReader::open(index.cache_path(), &source, ArchiveId::new(1))
            .expect("read-only handle");
        assert_eq!(reader.message_count(), 8);
        assert_eq!(reader.entry(3).expect("entry").subject, "Message 3");
        let rows = reader.rows(view.id, 0, 3).expect("rows");
        assert_eq!(rows.len(), 3);

        // The writer can still publish a new view while the reader exists.
        let second = index
            .build_view(
                &ViewSpec {
                    query: "Message 5".to_string(),
                    ..ViewSpec::default()
                },
                &mut NoProgress,
                &CancelToken::new(),
            )
            .expect("second view");
        assert!(reader.view(second.id).expect("view").is_some());
    }

    #[test]
    fn a_read_only_handle_refuses_a_missing_or_stale_cache() {
        let dir = tempfile::tempdir().expect("tempdir");
        let source = dir.path().join("inbox.mbox");
        fixture(&source);
        let missing = dir.path().join("nothing.redb");
        let error =
            ArchiveReader::open(&missing, &source, ArchiveId::new(1)).expect_err("missing cache");
        assert!(matches!(error, ArchiveError::Cache { .. }));

        let cache = dir.path().join("cache");
        let index = ArchiveIndex::open(
            &source,
            &cache,
            ArchiveId::new(1),
            IndexOptions::default(),
            &mut NoProgress,
            &CancelToken::new(),
        )
        .expect("index");
        let mut bytes = std::fs::read(&source).expect("read");
        let position = bytes
            .windows(7)
            .position(|window| window == b"Message")
            .expect("fixture text");
        bytes[position] = b'm';
        std::fs::write(&source, &bytes).expect("rewrite");
        let error = ArchiveReader::open(index.cache_path(), &source, ArchiveId::new(2))
            .expect_err("stale cache");
        assert!(matches!(error, ArchiveError::SourceChanged { .. }));
    }
}

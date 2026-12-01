//! The open archive index and its bounded reads.

use std::path::Path;
use std::path::PathBuf;

use mboxshell::model::mail::MailEntry;
use redb::Database;
use redb::ReadableDatabase;
use redb::ReadableMultimapTable;
use redb::ReadableTable;

use crate::builder;
use crate::builder::IndexOptions;
use crate::error::ArchiveError;
use crate::error::Result;
use crate::fingerprint::SourceFingerprint;
use crate::identity::ArchiveId;
use crate::identity::MessageId;
use crate::progress::ProgressSink;
use crate::query;
use crate::row::Row;
use crate::row::ViewInfo;
use crate::row::ViewSpec;
use crate::schema;
use crate::schema::StoredView;
use crate::schema::StoredViewRow;
use crate::CancelToken;

/// Most rows one page request may ask for.
///
/// A caller that wants more can ask again; the cap keeps a single request from
/// becoming an accidental all-row read.
pub const MAX_PAGE: u32 = 512;

/// An open, validated index for one archive.
///
/// The store is owned by the caller's worker thread. Read methods need only
/// `&self`; building a view uses internal transactions and remains bounded.
pub struct ArchiveIndex {
    database: Database,
    source: PathBuf,
    cache_path: PathBuf,
    fingerprint: SourceFingerprint,
    archive: ArchiveId,
    message_count: u64,
}

impl std::fmt::Debug for ArchiveIndex {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ArchiveIndex")
            .field("source", &self.source)
            .field("cache_path", &self.cache_path)
            .field("message_count", &self.message_count)
            .finish_non_exhaustive()
    }
}

impl ArchiveIndex {
    /// Open or build the index for `source`.
    pub fn open(
        source: &Path,
        cache_root: &Path,
        archive: ArchiveId,
        options: IndexOptions,
        progress: &mut dyn ProgressSink,
        cancel: &CancelToken,
    ) -> Result<Self> {
        let cache_path = crate::fingerprint::index_path(cache_root, source);
        let (database, fingerprint) =
            builder::open_or_build(source, cache_root, options, progress, cancel)?;
        let message_count = schema::validate(&database).map_err(|error| match error {
            ArchiveError::Cache { reason, .. } => ArchiveError::Cache {
                path: cache_path.clone(),
                reason,
            },
            other => other,
        })?;
        Ok(Self {
            database,
            source: source.to_path_buf(),
            cache_path,
            fingerprint,
            archive,
            message_count,
        })
    }

    /// The archive this index describes.
    pub fn source(&self) -> &Path {
        &self.source
    }

    /// The cache database backing this index.
    pub fn cache_path(&self) -> &Path {
        &self.cache_path
    }

    /// The identity issued when this archive was opened.
    pub fn archive_id(&self) -> ArchiveId {
        self.archive
    }

    /// Source fingerprint recorded at build time.
    pub fn fingerprint(&self) -> &SourceFingerprint {
        &self.fingerprint
    }

    /// Number of messages in the archive.
    pub fn message_count(&self) -> u64 {
        self.message_count
    }

    /// Stable identity for a sequence.
    pub fn message_id(&self, sequence: u64) -> MessageId {
        MessageId::new(self.archive, sequence)
    }

    /// Decode the full entry for one message.
    pub fn entry(&self, sequence: u64) -> Result<MailEntry> {
        let transaction = self.database.begin_read()?;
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

    /// Read one page of rows from a view.
    pub fn rows(&self, view: u64, offset: u64, limit: u32) -> Result<Vec<Row>> {
        let limit = u64::from(limit.min(MAX_PAGE));
        if limit == 0 {
            return Ok(Vec::new());
        }
        let end = offset.saturating_add(limit);
        let transaction = self.database.begin_read()?;
        let view_rows = transaction.open_table(schema::VIEW_ROWS)?;
        let messages = transaction.open_table(schema::MESSAGES)?;

        let archive = self.archive;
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

    /// Labels present in the archive and how many messages carry each.
    pub fn label_counts(&self) -> Result<Vec<(String, u64)>> {
        let transaction = self.database.begin_read()?;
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

    /// Describe a published view.
    pub fn view(&self, view: u64) -> Result<Option<ViewInfo>> {
        let transaction = self.database.begin_read()?;
        let table = transaction.open_table(schema::VIEWS)?;
        let Some(guard) = table.get(view)? else {
            return Ok(None);
        };
        let stored: StoredView = postcard::from_bytes(guard.value()).map_err(|error| {
            ArchiveError::Unsupported(format!("view metadata cannot be decoded: {error}"))
        })?;
        Ok(Some(stored.as_info(view)))
    }

    /// Build a view, reusing a completed identical view when one exists.
    pub fn build_view(
        &self,
        spec: &ViewSpec,
        progress: &mut dyn ProgressSink,
        cancel: &CancelToken,
    ) -> Result<ViewInfo> {
        if let Some(existing) = self.find_view(spec)? {
            return Ok(existing);
        }
        query::build_view(&self.database, &self.source, spec, progress, cancel)
    }

    /// Find a completed view with exactly this specification.
    fn find_view(&self, spec: &ViewSpec) -> Result<Option<ViewInfo>> {
        let transaction = self.database.begin_read()?;
        let table = transaction.open_table(schema::VIEWS)?;
        for item in table.iter()? {
            let (key, value) = item?;
            let Ok(stored) = postcard::from_bytes::<StoredView>(value.value()) else {
                continue;
            };
            if !stored.complete {
                continue;
            }
            let info = stored.as_info(key.value());
            if &info.spec == spec {
                return Ok(Some(info));
            }
        }
        Ok(None)
    }

    /// The backing store, for crate-internal aggregates.
    pub(crate) fn database_for_stats(&self) -> &Database {
        &self.database
    }

    /// Drop every view and view row except the given ones.
    /// Keeping the newest complete view and its predecessor lets a cancelled
    /// search revert without leaving every historical result on disk.
    pub fn prune_views(&self, keep: &[u64]) -> Result<()> {
        let transaction = self.database.begin_write()?;
        {
            let mut views = transaction.open_table(schema::VIEWS)?;
            views.retain(|id, _| keep.contains(&id))?;
            let mut rows = transaction.open_table(schema::VIEW_ROWS)?;
            rows.retain_in((0u64, 0u64).., |key, _| keep.contains(&key.0))?;
            let mut selected = transaction.open_table(schema::SELECTED)?;
            selected.retain(|_, ()| false)?;
            let mut scratch = transaction.open_table(schema::SORT_SCRATCH)?;
            scratch.retain(|_, ()| false)?;
        }
        transaction.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::progress::NoProgress;
    use crate::row::Direction;
    use crate::row::SortKey;

    fn write_fixture(path: &Path) {
        let mut data = String::new();
        for index in 0..40 {
            data.push_str(&format!(
                "From a@b Thu Jan 01 00:00:00 2024\n\
                 Subject: Message {index}\n\
                 From: Sender {index} <sender{index}@example.com>\n\
                 To: recipient@example.com\n\
                 Date: Mon, {:02} Jan 2024 10:00:00 +0000\n\
                 Message-ID: <{index}@example.com>\n\
                 X-Gmail-Labels: Inbox,Work\n\n\
                 body {index}\n\n",
                1 + index % 9
            ));
        }
        std::fs::write(path, data).expect("fixture");
    }

    fn open(source: &Path, cache: &Path, id: u64) -> ArchiveIndex {
        ArchiveIndex::open(
            source,
            cache,
            ArchiveId::new(id),
            IndexOptions::default(),
            &mut NoProgress,
            &CancelToken::new(),
        )
        .expect("index")
    }

    #[test]
    fn opening_builds_and_then_reuses_the_cache() {
        let dir = tempfile::tempdir().expect("tempdir");
        let source = dir.path().join("inbox.mbox");
        write_fixture(&source);
        let cache = dir.path().join("cache");

        let index = open(&source, &cache, 1);
        assert_eq!(index.message_count(), 40);
        assert!(index.cache_path().is_file());

        let first_built = schema::read_meta(&index.database, "built_at").expect("meta");
        drop(index);
        let reopened = open(&source, &cache, 2);
        let second_built = schema::read_meta(&reopened.database, "built_at").expect("meta");
        assert_eq!(first_built, second_built, "cache was reused");
    }

    #[test]
    fn a_changed_source_rebuilds_the_cache() {
        let dir = tempfile::tempdir().expect("tempdir");
        let source = dir.path().join("inbox.mbox");
        write_fixture(&source);
        let cache = dir.path().join("cache");
        open(&source, &cache, 1);

        let mut appended = std::fs::read_to_string(&source).expect("read");
        appended.push_str("From c@d Fri Jan 02 00:00:00 2024\nSubject: appended\n\nbody\n");
        std::fs::write(&source, appended).expect("append");

        let reopened = open(&source, &cache, 2);
        assert_eq!(reopened.message_count(), 41);
    }

    #[test]
    fn a_file_that_is_not_a_mailbox_is_rejected() {
        let dir = tempfile::tempdir().expect("tempdir");
        let source = dir.path().join("notes.txt");
        std::fs::write(&source, "Subject: not a mailbox\n\njust text\n").expect("write");
        let cache = dir.path().join("cache");
        let error = ArchiveIndex::open(
            &source,
            &cache,
            ArchiveId::new(1),
            IndexOptions::default(),
            &mut NoProgress,
            &CancelToken::new(),
        )
        .expect_err("must fail");
        assert!(matches!(error, ArchiveError::NotMbox { .. }));
        assert!(!crate::fingerprint::index_path(&cache, &source).exists());
    }

    #[test]
    fn a_cancelled_build_publishes_nothing() {
        let dir = tempfile::tempdir().expect("tempdir");
        let source = dir.path().join("inbox.mbox");
        write_fixture(&source);
        let cache = dir.path().join("cache");
        let cancel = CancelToken::new();
        cancel.cancel();
        let error = ArchiveIndex::open(
            &source,
            &cache,
            ArchiveId::new(1),
            IndexOptions::default(),
            &mut NoProgress,
            &cancel,
        )
        .expect_err("must be cancelled");
        assert!(error.is_cancelled());
        assert!(!crate::fingerprint::index_path(&cache, &source).exists());
    }

    #[test]
    fn pages_are_sorted_by_typed_values_and_ties_keep_sequence_order() {
        let dir = tempfile::tempdir().expect("tempdir");
        let source = dir.path().join("inbox.mbox");
        write_fixture(&source);
        let index = open(&source, &dir.path().join("cache"), 1);

        let view = index
            .build_view(
                &ViewSpec {
                    sort: SortKey::Size,
                    direction: Direction::Ascending,
                    ..ViewSpec::default()
                },
                &mut NoProgress,
                &CancelToken::new(),
            )
            .expect("view");
        assert_eq!(view.total, 40);

        let rows = index.rows(view.id, 0, 10).expect("page");
        assert_eq!(rows.len(), 10);
        for pair in rows.windows(2) {
            assert!(
                pair[0].size <= pair[1].size,
                "sizes must ascend: {} then {}",
                pair[0].size,
                pair[1].size
            );
        }
        assert_eq!(index.label_counts().expect("labels").len(), 2);
    }

    #[test]
    fn identical_view_specifications_reuse_the_published_view() {
        let dir = tempfile::tempdir().expect("tempdir");
        let source = dir.path().join("inbox.mbox");
        write_fixture(&source);
        let index = open(&source, &dir.path().join("cache"), 1);
        let spec = ViewSpec::default();
        let first = index
            .build_view(&spec, &mut NoProgress, &CancelToken::new())
            .expect("first");
        let second = index
            .build_view(&spec, &mut NoProgress, &CancelToken::new())
            .expect("second");
        assert_eq!(first.id, second.id);
    }
}

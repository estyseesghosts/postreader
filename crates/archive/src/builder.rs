//! Streaming index construction and cache publication.
//!
//! The scanner is mboxShell's own `MboxParser`; this module only decides where
//! each completed record goes. Records are written to a staging store, the
//! source fingerprint is rechecked, and only then is the staged file published
//! by rename. A cancelled or failed build leaves the previous valid cache
//! untouched.

use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;
use std::time::Instant;

use chrono::Utc;
use mboxshell::error::MboxError;
use mboxshell::parser::header;
use mboxshell::parser::mbox::MboxParser;
use redb::Database;

use crate::error::ArchiveError;
use crate::error::Result;
use crate::fingerprint;
use crate::fingerprint::SourceFingerprint;
use crate::progress::JobKind;
use crate::progress::Progress;
use crate::progress::ProgressSink;
use crate::schema;
use crate::schema::StoredRow;
use crate::CancelToken;

/// Options for opening or building an index.
#[derive(Debug, Clone, Copy, Default)]
pub struct IndexOptions {
    /// Ignore a valid cache and scan the source again.
    pub force_rebuild: bool,
}

/// Counters written as metadata after a successful scan.
#[derive(Debug, Default)]
struct BuildStats {
    written: u64,
    skipped: u64,
    with_attachments: u64,
    earliest: Option<i64>,
    latest: Option<i64>,
}

/// Open a published index for `source`, or build one when the cache is
/// missing, stale or explicitly invalidated.
pub fn open_or_build(
    source: &Path,
    cache_root: &Path,
    options: IndexOptions,
    progress: &mut dyn ProgressSink,
    cancel: &CancelToken,
) -> Result<(Database, SourceFingerprint)> {
    let current = SourceFingerprint::read(source)?;
    let cache_path = fingerprint::index_path(cache_root, source);

    if !options.force_rebuild {
        if let Some(database) = open_valid(&cache_path, &current)? {
            return Ok((database, current));
        }
    }

    build(source, cache_root, &cache_path, &current, progress, cancel)
}

/// Open an existing cache when it validates against the current source.
fn open_valid(cache_path: &Path, current: &SourceFingerprint) -> Result<Option<Database>> {
    if !cache_path.is_file() {
        return Ok(None);
    }
    let database = match schema::open(cache_path) {
        Ok(database) => database,
        Err(error) => {
            tracing::debug!(path = %cache_path.display(), %error, "unreadable cache index");
            return Ok(None);
        }
    };
    let valid = (|| -> Result<bool> {
        schema::validate(&database)?;
        let Some(stored) = schema::load_fingerprint(&database)? else {
            return Ok(false);
        };
        Ok(&stored == current)
    })();
    match valid {
        Ok(true) => Ok(Some(database)),
        Ok(false) => {
            tracing::debug!(path = %cache_path.display(), "cache index is stale");
            Ok(None)
        }
        Err(error) => {
            tracing::debug!(path = %cache_path.display(), %error, "cache index is invalid");
            Ok(None)
        }
    }
}

/// Scan `source` into a staging index and publish it.
fn build(
    source: &Path,
    cache_root: &Path,
    cache_path: &Path,
    fingerprint: &SourceFingerprint,
    progress: &mut dyn ProgressSink,
    cancel: &CancelToken,
) -> Result<(Database, SourceFingerprint)> {
    let started = Instant::now();
    let staging = unique_staging_path(cache_root, source);
    if let Some(parent) = staging.parent() {
        std::fs::create_dir_all(parent).map_err(|e| ArchiveError::io(parent, e))?;
    }
    // A stale staging file from a killed process is ours to remove.
    let _ = std::fs::remove_file(&staging);

    let result = build_into(source, &staging, fingerprint, progress, cancel);
    let elapsed = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    if let Err(error) = result {
        let _ = std::fs::remove_file(&staging);
        return Err(error);
    }

    // The source may have been replaced while it was being read. Publishing
    // an index of the old bytes under the new file would serve wrong offsets.
    if !fingerprint.matches(source) {
        let _ = std::fs::remove_file(&staging);
        return Err(ArchiveError::Cache {
            path: cache_path.to_path_buf(),
            reason: "the source changed while it was being indexed".to_string(),
        });
    }

    if let Some(parent) = cache_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| ArchiveError::io(parent, e))?;
    }
    std::fs::rename(&staging, cache_path).map_err(|e| ArchiveError::io(cache_path, e))?;

    let database = schema::open(cache_path)?;
    schema::validate(&database)?;
    tracing::debug!(millis = elapsed, "published archive index");
    Ok((database, fingerprint.clone()))
}

/// Build the staging database.
fn build_into(
    source: &Path,
    staging: &Path,
    fingerprint: &SourceFingerprint,
    progress: &mut dyn ProgressSink,
    cancel: &CancelToken,
) -> Result<()> {
    let started = Instant::now();
    let database = schema::create(staging)?;
    schema::store_fingerprint(&database, fingerprint)?;
    schema::write_meta(
        &database,
        &[("source_path", source.to_string_lossy().to_string())],
    )?;

    let parser = MboxParser::new(source)?;
    if parser.file_size() != fingerprint.length {
        return Err(ArchiveError::Cache {
            path: staging.to_path_buf(),
            reason: "source size changed before indexing".to_string(),
        });
    }

    let transaction = database.begin_write()?;
    {
        let mut messages = transaction.open_table(schema::MESSAGES)?;
        let mut entries = transaction.open_table(schema::ENTRIES)?;
        let mut by_date = transaction.open_multimap_table(schema::BY_DATE)?;
        let mut by_size = transaction.open_multimap_table(schema::BY_SIZE)?;
        let mut by_from = transaction.open_multimap_table(schema::BY_FROM)?;
        let mut by_subject = transaction.open_multimap_table(schema::BY_SUBJECT)?;
        let mut labels = transaction.open_multimap_table(schema::LABELS)?;
        let mut ids = transaction.open_multimap_table(schema::IDS)?;

        let stats = std::cell::RefCell::new(BuildStats::default());
        let progress = std::cell::RefCell::new(progress);
        let report_at = std::cell::Cell::new(Instant::now() - Duration::from_secs(1));

        let parse_result = parser.parse_headers_scanned_cancelable(
            &mut |offset, length, header_bytes, body_has_attachment| {
                let mut stats = stats.borrow_mut();
                if offset
                    .checked_add(length)
                    .is_none_or(|end| end > fingerprint.length)
                {
                    tracing::warn!(offset, length, "skipping an entry outside the source");
                    stats.skipped += 1;
                    return true;
                }
                let entry = match header::parse_headers_to_entry_scanned(
                    header_bytes,
                    offset,
                    length,
                    stats.written,
                    Some(body_has_attachment),
                ) {
                    Ok(entry) => entry,
                    Err(error) => {
                        tracing::warn!(offset, %error, "skipping an unparseable message");
                        stats.skipped += 1;
                        return true;
                    }
                };
                match store_entry(
                    &entry,
                    &mut messages,
                    &mut entries,
                    &mut by_date,
                    &mut by_size,
                    &mut by_from,
                    &mut by_subject,
                    &mut labels,
                    &mut ids,
                ) {
                    Ok(()) => {
                        stats.written += 1;
                        if entry.has_attachments {
                            stats.with_attachments += 1;
                        }
                        let seconds = entry.date.timestamp();
                        stats.earliest =
                            Some(stats.earliest.map_or(seconds, |old| old.min(seconds)));
                        stats.latest = Some(stats.latest.map_or(seconds, |old| old.max(seconds)));
                    }
                    Err(error) => {
                        tracing::warn!(offset, %error, "skipping an entry that cannot be indexed");
                        stats.skipped += 1;
                    }
                }
                true
            },
            Some(&|bytes, total| {
                if report_at.get().elapsed() >= Duration::from_millis(100) {
                    let written = stats.borrow().written;
                    progress.borrow_mut().report(Progress::determinate(
                        JobKind::Indexing,
                        bytes,
                        total,
                        written,
                    ));
                    report_at.set(Instant::now());
                }
            }),
            &|| cancel.is_cancelled(),
        );

        match parse_result {
            Ok(_) => {}
            Err(MboxError::Cancelled) => return Err(ArchiveError::Cancelled),
            Err(error) => return Err(error.into()),
        }
        if cancel.is_cancelled() {
            return Err(ArchiveError::Cancelled);
        }

        let stats = stats.into_inner();
        if stats.written == 0 && fingerprint.length > 0 {
            return Err(ArchiveError::NotMbox {
                path: source.to_path_buf(),
            });
        }

        let mut meta = transaction.open_table(schema::META)?;
        meta.insert("message_count", stats.written.to_string().as_str())?;
        meta.insert("skipped_count", stats.skipped.to_string().as_str())?;
        meta.insert(
            "with_attachments",
            stats.with_attachments.to_string().as_str(),
        )?;
        meta.insert(
            "earliest_date",
            stats.earliest.unwrap_or(0).to_string().as_str(),
        )?;
        meta.insert(
            "latest_date",
            stats.latest.unwrap_or(0).to_string().as_str(),
        )?;
        meta.insert("built_at", Utc::now().timestamp().to_string().as_str())?;
        meta.insert(
            "build_millis",
            u64::try_from(started.elapsed().as_millis())
                .unwrap_or(u64::MAX)
                .to_string()
                .as_str(),
        )?;

        progress.borrow_mut().report(Progress::determinate(
            JobKind::Indexing,
            fingerprint.length,
            fingerprint.length,
            stats.written,
        ));
    }
    transaction.commit()?;
    Ok(())
}

/// Insert one message into every table that indexes it.
#[allow(clippy::too_many_arguments)]
fn store_entry(
    entry: &mboxshell::model::mail::MailEntry,
    messages: &mut redb::Table<'_, u64, &[u8]>,
    entries: &mut redb::Table<'_, u64, &[u8]>,
    by_date: &mut redb::MultimapTable<'_, i64, u64>,
    by_size: &mut redb::MultimapTable<'_, u64, u64>,
    by_from: &mut redb::MultimapTable<'_, &str, u64>,
    by_subject: &mut redb::MultimapTable<'_, &str, u64>,
    labels: &mut redb::MultimapTable<'_, &str, u64>,
    ids: &mut redb::MultimapTable<'_, &str, u64>,
) -> Result<()> {
    let row = StoredRow::from_entry(entry);
    let row_bytes = postcard::to_allocvec(&row).map_err(|error| {
        ArchiveError::Unsupported(format!("cannot encode message metadata: {error}"))
    })?;
    let entry_bytes = postcard::to_allocvec(entry).map_err(|error| {
        ArchiveError::Unsupported(format!("cannot encode message metadata: {error}"))
    })?;
    let sequence = entry.sequence;
    messages.insert(sequence, row_bytes.as_slice())?;
    entries.insert(sequence, entry_bytes.as_slice())?;
    by_date.insert(entry.date.timestamp(), sequence)?;
    by_size.insert(entry.length, sequence)?;
    by_from.insert(row.from_key.as_str(), sequence)?;
    by_subject.insert(row.subject_key.as_str(), sequence)?;
    for label in &entry.labels {
        labels.insert(label.as_str(), sequence)?;
    }
    if !entry.message_id.trim().is_empty() {
        ids.insert(entry.message_id.as_str(), sequence)?;
    }
    Ok(())
}

/// A staging path unique to this process and call.
fn unique_staging_path(cache_root: &Path, source: &Path) -> PathBuf {
    let base = fingerprint::staging_path(cache_root, source);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.subsec_nanos())
        .unwrap_or(0);
    base.with_extension(format!("redb.{nanos}"))
}

//! Store schema for the desktop cache index.
//!
//! The index is a redb database owned by this application. Its layout is
//! private and versioned; it is not mboxShell's legacy sidecar and never reads
//! or trusts one. Tables hold one metadata record per message, precomputed
//! order indexes, and the paged results of the views the window is showing.

use chrono::DateTime;
use chrono::Utc;
use mboxshell::model::mail::MailEntry;
use redb::Database;
use redb::MultimapTableDefinition;
use redb::ReadableDatabase;
use redb::ReadableTable;
use redb::TableDefinition;
use serde::Deserialize;
use serde::Serialize;

use crate::error::ArchiveError;
use crate::error::Result;
use crate::fingerprint::SourceFingerprint;
use crate::identity::ArchiveId;
use crate::row::Direction;
use crate::row::Row;
use crate::row::SortKey;
use crate::row::ThreadRow;
use crate::row::ViewInfo;
use crate::row::ViewSpec;

/// Current schema version. Bump when a table or record changes meaning.
///
/// Version 2 opens the store in multi-writer mode, which lets each worker lane
/// have its own handle; version 1 caches were single-writer.
pub const SCHEMA_VERSION: u64 = 2;

/// Projected row records, keyed by message sequence.
pub const MESSAGES: TableDefinition<u64, &[u8]> = TableDefinition::new("messages");
/// Full postcard-encoded `MailEntry`, keyed by sequence.
pub const ENTRIES: TableDefinition<u64, &[u8]> = TableDefinition::new("entries");
/// Dates, oldest first, each with its sequences.
pub const BY_DATE: MultimapTableDefinition<i64, u64> = MultimapTableDefinition::new("by_date");
/// Sizes, smallest first.
pub const BY_SIZE: MultimapTableDefinition<u64, u64> = MultimapTableDefinition::new("by_size");
/// Sender keys, case-folded.
pub const BY_FROM: MultimapTableDefinition<&str, u64> = MultimapTableDefinition::new("by_from");
/// Subject keys, case-folded.
pub const BY_SUBJECT: MultimapTableDefinition<&str, u64> =
    MultimapTableDefinition::new("by_subject");
/// Labels, each with the sequences that carry it.
pub const LABELS: MultimapTableDefinition<&str, u64> = MultimapTableDefinition::new("labels");
/// Non-empty Message-IDs, for duplicate statistics.
pub const IDS: MultimapTableDefinition<&str, u64> = MultimapTableDefinition::new("ids");
/// Published views.
pub const VIEWS: TableDefinition<u64, &[u8]> = TableDefinition::new("views");
/// Published view rows, keyed by `(view_id, ordinal)`.
pub const VIEW_ROWS: TableDefinition<(u64, u64), &[u8]> = TableDefinition::new("view_rows");
/// Temporary match set while a searched view is built.
pub const SELECTED: TableDefinition<u64, ()> = TableDefinition::new("selected");
/// Temporary ordering table while a searched view is built.
pub const SORT_SCRATCH: TableDefinition<(&[u8], u64), ()> = TableDefinition::new("sort_scratch");
/// Store metadata.
pub const META: TableDefinition<&str, &str> = TableDefinition::new("meta");

/// The projected part of one message, serialized with postcard.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredRow {
    /// Byte offset in the source.
    pub offset: u64,
    /// Message length in bytes.
    pub length: u64,
    /// Date as Unix seconds.
    pub date: i64,
    /// Sender address.
    pub from_address: String,
    /// Sender display name.
    pub from_name: String,
    /// Case-folded sender key.
    pub from_key: String,
    /// Decoded subject.
    pub subject: String,
    /// Case-folded subject key.
    pub subject_key: String,
    /// Message-ID value.
    pub message_id: String,
    /// Recipient display strings.
    pub to: Vec<String>,
    /// Labels.
    pub labels: Vec<String>,
    /// Whether the message has attachments.
    pub has_attachments: bool,
}

impl StoredRow {
    /// Project an entry into the row table's shape.
    pub fn from_entry(entry: &MailEntry) -> Self {
        Self {
            offset: entry.offset,
            length: entry.length,
            date: entry.date.timestamp(),
            from_address: entry.from.address.clone(),
            from_name: entry.from.display_name.clone(),
            from_key: entry.from.display().to_lowercase(),
            subject: entry.subject.clone(),
            subject_key: entry.subject.to_lowercase(),
            message_id: entry.message_id.clone(),
            to: entry.to.iter().map(|address| address.display()).collect(),
            labels: entry.labels.clone(),
            has_attachments: entry.has_attachments,
        }
    }

    /// Build the row DTO handed to the window.
    pub fn as_row(&self, archive: ArchiveId, sequence: u64, thread: Option<ThreadRow>) -> Row {
        Row {
            id: crate::identity::MessageId::new(archive, sequence),
            sequence,
            has_attachments: self.has_attachments,
            from_name: self.from_name.clone(),
            from_address: self.from_address.clone(),
            subject: self.subject.clone(),
            date: DateTime::from_timestamp(self.date, 0).unwrap_or(DateTime::<Utc>::UNIX_EPOCH),
            size: self.length,
            to: self.to.clone(),
            labels: self.labels.clone(),
            thread,
        }
    }
}

/// One published view.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredView {
    /// Query string.
    pub query: String,
    /// Label scope.
    pub label: Option<String>,
    /// Sort key.
    pub sort: SortKey,
    /// Direction.
    pub direction: Direction,
    /// Threaded.
    pub threaded: bool,
    /// Row count.
    pub total: u64,
    /// Whether the build completed.
    pub complete: bool,
    /// Whether some input could not be read completely.
    pub truncated: bool,
    /// Parent view for a search-within-results scope.
    pub within: Option<u64>,
}

impl StoredView {
    /// Wrap as the window-facing view information.
    pub fn as_info(&self, id: u64) -> ViewInfo {
        ViewInfo {
            id,
            spec: ViewSpec {
                query: self.query.clone(),
                label: self.label.clone(),
                sort: self.sort,
                direction: self.direction,
                threaded: self.threaded,
                within: self.within,
                only: None,
            },
            total: self.total,
            complete: self.complete,
            truncated: self.truncated,
        }
    }
}

/// One row of a published view.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredViewRow {
    /// Message sequence.
    pub sequence: u64,
    /// Thread decoration.
    pub thread: Option<ThreadRow>,
}

/// Create the store with a bounded page cache.
///
/// The store is opened for multiple writers so that each worker lane can hold
/// its own handle: the index lane keeps the writing one, and the reader,
/// export and statistics lanes share the file read-only. redb's default
/// single-writer mode refuses a second handle, even a read-only one.
pub fn create(path: &std::path::Path) -> Result<Database> {
    let mut builder = redb::Builder::new();
    builder
        .set_cache_size(64 * 1024 * 1024)
        .set_concurrency_mode(redb::ConcurrencyMode::MultiWriter);
    let database = builder.create(path)?;
    // redb creates a table when it is first written. Opening every table once
    // in a committed transaction makes an empty archive's views and scans
    // work before anything has been indexed.
    let transaction = database.begin_write()?;
    {
        let _messages = transaction.open_table(MESSAGES)?;
        let _entries = transaction.open_table(ENTRIES)?;
        let _by_date = transaction.open_multimap_table(BY_DATE)?;
        let _by_size = transaction.open_multimap_table(BY_SIZE)?;
        let _by_from = transaction.open_multimap_table(BY_FROM)?;
        let _by_subject = transaction.open_multimap_table(BY_SUBJECT)?;
        let _labels = transaction.open_multimap_table(LABELS)?;
        let _ids = transaction.open_multimap_table(IDS)?;
        let _views = transaction.open_table(VIEWS)?;
        let _view_rows = transaction.open_table(VIEW_ROWS)?;
        let _selected = transaction.open_table(SELECTED)?;
        let _scratch = transaction.open_table(SORT_SCRATCH)?;
        let _meta = transaction.open_table(META)?;
    }
    transaction.commit()?;
    write_meta(
        &database,
        &[
            ("schema_version", SCHEMA_VERSION.to_string()),
            ("next_view", "1".to_string()),
        ],
    )?;
    Ok(database)
}

/// Open an existing store.
pub fn open(path: &std::path::Path) -> Result<Database> {
    let mut builder = redb::Builder::new();
    builder
        .set_cache_size(64 * 1024 * 1024)
        .set_concurrency_mode(redb::ConcurrencyMode::MultiWriter);
    Ok(builder.open(path)?)
}

/// Open an existing store for reading only, sharing it with the writer lane.
pub fn open_read_only(path: &std::path::Path) -> Result<redb::ReadOnlyDatabase> {
    let mut builder = redb::Builder::new();
    builder
        .set_cache_size(16 * 1024 * 1024)
        .set_concurrency_mode(redb::ConcurrencyMode::MultiWriter);
    Ok(builder.open_read_only(path)?)
}

/// Write several metadata values in one transaction.
pub fn write_meta(database: &Database, values: &[(&str, String)]) -> Result<()> {
    let transaction = database.begin_write()?;
    {
        let mut table = transaction.open_table(META)?;
        for (key, value) in values {
            table.insert(*key, value.as_str())?;
        }
    }
    transaction.commit()?;
    Ok(())
}

/// Read one metadata value.
pub fn read_meta(database: &dyn ReadableDatabase, key: &str) -> Result<Option<String>> {
    let transaction = database.begin_read()?;
    let table = transaction.open_table(META)?;
    let value = table.get(key)?.map(|value| value.value().to_string());
    Ok(value)
}

/// Validate the schema version and return the message count.
pub fn validate(database: &dyn ReadableDatabase) -> Result<u64> {
    let version =
        read_meta(database, "schema_version")?.and_then(|value| value.parse::<u64>().ok());
    if version != Some(SCHEMA_VERSION) {
        return Err(ArchiveError::Cache {
            path: std::path::PathBuf::from("<index>"),
            reason: format!("store version {version:?}, expected {SCHEMA_VERSION}"),
        });
    }
    read_meta(database, "message_count")?
        .and_then(|value| value.parse::<u64>().ok())
        .ok_or_else(|| ArchiveError::Cache {
            path: std::path::PathBuf::from("<index>"),
            reason: "message count is missing".to_string(),
        })
}

/// Record the source fingerprint.
pub fn store_fingerprint(database: &Database, fingerprint: &SourceFingerprint) -> Result<()> {
    let prefix = fingerprint
        .prefix_sha256
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    write_meta(
        database,
        &[
            ("source_length", fingerprint.length.to_string()),
            ("source_mtime_nanos", fingerprint.modified_nanos.to_string()),
            ("source_prefix_sha256", prefix),
        ],
    )
}

/// Read the fingerprint recorded at build time.
pub fn load_fingerprint(database: &dyn ReadableDatabase) -> Result<Option<SourceFingerprint>> {
    let Some(length) = read_meta(database, "source_length")? else {
        return Ok(None);
    };
    let Some(modified) = read_meta(database, "source_mtime_nanos")? else {
        return Ok(None);
    };
    let Some(prefix) = read_meta(database, "source_prefix_sha256")? else {
        return Ok(None);
    };
    let (Ok(length), Ok(modified), Ok(prefix)) = (
        length.parse::<u64>(),
        modified.parse::<i64>(),
        decode_hex(&prefix),
    ) else {
        return Ok(None);
    };
    Ok(Some(SourceFingerprint {
        length,
        modified_nanos: modified,
        prefix_sha256: prefix,
    }))
}

fn decode_hex(text: &str) -> std::result::Result<[u8; 32], ()> {
    if text.len() != 64 {
        return Err(());
    }
    let mut bytes = [0u8; 32];
    for (index, pair) in text.as_bytes().as_chunks::<2>().0.iter().enumerate() {
        let pair = std::str::from_utf8(pair).map_err(|_| ())?;
        bytes[index] = u8::from_str_radix(pair, 16).map_err(|_| ())?;
    }
    Ok(bytes)
}

/// Encode a typed sort key so byte order equals the intended order.
pub fn sort_key(sort: SortKey, row: &StoredRow) -> Vec<u8> {
    match sort {
        SortKey::Date => {
            // Signed timestamps sort correctly when the sign bit is flipped
            // and the result is written big-endian.
            ((row.date as u64) ^ (1 << 63)).to_be_bytes().to_vec()
        }
        SortKey::Size => row.length.to_be_bytes().to_vec(),
        SortKey::From => row.from_key.as_bytes().to_vec(),
        SortKey::Subject => row.subject_key.as_bytes().to_vec(),
    }
}

/// Convert a date to the index's Unix-second representation.
pub fn date_seconds(date: DateTime<Utc>) -> i64 {
    date.timestamp()
}

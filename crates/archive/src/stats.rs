//! Archive statistics computed from the disk index.
//!
//! Every aggregate streams the index tables; no per-message collection is
//! built. The result is intentionally small and can be shown, exported as
//! JSON, or exported as CSV without recomputing.

use std::path::Path;

use chrono::DateTime;
use chrono::Utc;
use redb::ReadableDatabase;
use redb::ReadableMultimapTable;
use redb::ReadableTable;
use serde::Serialize;
use serde::Serializer;

use crate::error::Result;
use crate::index::ArchiveIndex;
use crate::schema;

/// Top senders reported by default.
const TOP_SENDERS: usize = 10;

/// Aggregated archive information.
#[derive(Debug, Clone, Serialize)]
pub struct ArchiveStats {
    /// Source path as the user opened it.
    pub path: String,
    /// Source size in bytes.
    pub file_size: u64,
    /// Number of messages.
    pub message_count: u64,
    /// Messages the scan could not parse.
    pub skipped_count: u64,
    /// Oldest message date, RFC 3339.
    pub oldest: Option<String>,
    /// Newest message date, RFC 3339.
    pub newest: Option<String>,
    /// Cache index size in bytes.
    pub index_size: u64,
    /// Scan duration in milliseconds.
    pub indexing_time_ms: u64,
    /// Messages with attachments.
    pub with_attachments: u64,
    /// Percentage of messages with attachments.
    pub attachment_percentage: f64,
    /// Repeated Message-IDs beyond the first occurrence.
    pub duplicate_ids: u64,
    /// Distinct non-empty Message-IDs.
    pub unique_ids: u64,
    /// Messages without a Message-ID.
    pub without_message_id: u64,
    /// Most frequent senders, already sorted.
    #[serde(serialize_with = "serialize_senders")]
    pub top_senders: Vec<(String, u64)>,
}

fn serialize_senders<S: Serializer>(
    senders: &[(String, u64)],
    serializer: S,
) -> std::result::Result<S::Ok, S::Error> {
    use serde::ser::SerializeSeq;

    let mut sequence = serializer.serialize_seq(Some(senders.len()))?;
    for (name, count) in senders {
        sequence.serialize_element(&SenderEntry {
            sender: name,
            count: *count,
        })?;
    }
    sequence.end()
}

#[derive(Serialize)]
struct SenderEntry<'a> {
    sender: &'a str,
    count: u64,
}

impl ArchiveStats {
    /// Compute statistics for an open archive.
    pub fn compute(index: &ArchiveIndex) -> Result<Self> {
        let database = index.database_for_stats();
        let transaction = database.begin_read()?;
        let ids = transaction.open_multimap_table(schema::IDS)?;

        let mut unique_ids = 0u64;
        let mut messages_with_id = 0u64;
        for item in ids.iter()? {
            let (_, values) = item?;
            unique_ids += 1;
            for value in values {
                let _ = value?;
                messages_with_id += 1;
            }
        }
        let message_count = index.message_count();
        let duplicates = messages_with_id.saturating_sub(unique_ids);

        let by_from = transaction.open_multimap_table(schema::BY_FROM)?;
        let mut top: Vec<(String, u64)> = Vec::new();
        for item in by_from.iter()? {
            let (key, values) = item?;
            let mut count = 0u64;
            for value in values {
                let _ = value?;
                count += 1;
            }
            top.push((key.value().to_string(), count));
            // Keep only the best few: the table has one key per sender, which
            // can be large, but the retained list stays bounded.
            top.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            top.truncate(TOP_SENDERS);
        }

        let with_attachments = schema::read_meta(database, "with_attachments")?
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(0);
        let skipped = schema::read_meta(database, "skipped_count")?
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(0);
        let indexing_time_ms = schema::read_meta(database, "build_millis")?
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(0);
        let oldest = schema::read_meta(database, "earliest_date")?
            .and_then(|value| value.parse::<i64>().ok())
            .filter(|seconds| *seconds > 0)
            .and_then(|seconds| DateTime::<Utc>::from_timestamp(seconds, 0))
            .map(|date| date.to_rfc3339());
        let newest = schema::read_meta(database, "latest_date")?
            .and_then(|value| value.parse::<i64>().ok())
            .filter(|seconds| *seconds > 0)
            .and_then(|seconds| DateTime::<Utc>::from_timestamp(seconds, 0))
            .map(|date| date.to_rfc3339());

        let index_size = std::fs::metadata(index.cache_path())
            .map(|metadata| metadata.len())
            .unwrap_or(0);

        Ok(Self {
            path: index.source().to_string_lossy().to_string(),
            file_size: index.fingerprint().length,
            message_count,
            skipped_count: skipped,
            oldest,
            newest,
            index_size,
            indexing_time_ms,
            with_attachments,
            attachment_percentage: if message_count == 0 {
                0.0
            } else {
                with_attachments as f64 / message_count as f64 * 100.0
            },
            duplicate_ids: duplicates,
            unique_ids,
            without_message_id: message_count.saturating_sub(messages_with_id),
            top_senders: top,
        })
    }

    /// Render the statistics as a CSV document.
    pub fn to_csv(&self, separator: char) -> String {
        let mut out = String::new();
        let fields = [
            ("Path", self.path.clone()),
            ("File Size", self.file_size.to_string()),
            ("Messages", self.message_count.to_string()),
            ("Skipped", self.skipped_count.to_string()),
            ("Oldest", self.oldest.clone().unwrap_or_default()),
            ("Newest", self.newest.clone().unwrap_or_default()),
            ("Index Size", self.index_size.to_string()),
            ("Indexing Time (ms)", self.indexing_time_ms.to_string()),
            ("With Attachments", self.with_attachments.to_string()),
            (
                "Attachment Percentage",
                format!("{:.1}", self.attachment_percentage),
            ),
            ("Duplicate Message-IDs", self.duplicate_ids.to_string()),
            ("Unique Message-IDs", self.unique_ids.to_string()),
            ("Without Message-ID", self.without_message_id.to_string()),
        ];
        for (key, value) in fields {
            out.push_str(&quote(key, separator));
            out.push(separator);
            out.push_str(&quote(&value, separator));
            out.push('\n');
        }
        out.push('\n');
        out.push_str(&quote("Top Sender", separator));
        out.push(separator);
        out.push_str(&quote("Messages", separator));
        out.push('\n');
        for (sender, count) in &self.top_senders {
            out.push_str(&quote(sender, separator));
            out.push(separator);
            out.push_str(&count.to_string());
            out.push('\n');
        }
        out
    }

    /// Render a short human-readable summary used by the sheet.
    pub fn summary_lines(&self) -> Vec<String> {
        vec![
            format!("Path: {}", self.path),
            format!("Archive size: {} bytes", self.file_size),
            format!("Messages: {}", self.message_count),
            format!(
                "Date range: {} to {}",
                self.oldest.as_deref().unwrap_or("unknown"),
                self.newest.as_deref().unwrap_or("unknown")
            ),
            format!("Index size: {} bytes", self.index_size),
            format!("Indexing time: {} ms", self.indexing_time_ms),
            format!(
                "Attachments: {} ({:.1}%)",
                self.with_attachments, self.attachment_percentage
            ),
            format!(
                "Message-IDs: {} unique, {} duplicates, {} missing",
                self.unique_ids, self.duplicate_ids, self.without_message_id
            ),
        ]
    }
}

fn quote(value: &str, separator: char) -> String {
    if value.contains([separator, '"', '\n', '\r']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}

/// Path suffix used when exporting statistics next to a user choice.
pub fn default_statistics_name(source: &Path, extension: &str) -> String {
    let stem = source
        .file_stem()
        .map(|stem| stem.to_string_lossy().to_string())
        .unwrap_or_else(|| "archive".to_string());
    format!("{stem}-statistics.{extension}")
}

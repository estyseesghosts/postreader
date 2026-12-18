//! Paged query execution.
//!
//! The query string is parsed and evaluated by mboxShell's own code. This
//! module only decides which messages to feed it, in which order the answers
//! are published, and how progress and cancellation are reported. It never
//! translates a search into a substring query over stored strings.

use std::path::Path;
use std::time::Duration;
use std::time::Instant;

use mboxshell::model::mail::MailEntry;
use mboxshell::search::metadata;
use mboxshell::search::needs_body_scan;
use mboxshell::search::query::parse_query;
use mboxshell::search::query::SearchField;
use mboxshell::search::query::SearchOperator;
use mboxshell::search::query::SearchQuery;
use mboxshell::search::query::SearchTerm;
use mboxshell::search::query::TermGroup;
use mboxshell::store::reader::MboxStore;
use redb::Database;
use redb::ReadableDatabase;
use redb::ReadableMultimapTable;
use redb::ReadableTable;
use redb::ReadableTableMetadata;
use redb::Table;

use crate::error::ArchiveError;
use crate::error::Result;
use crate::progress::JobKind;
use crate::progress::Progress;
use crate::progress::ProgressSink;
use crate::row::Direction;
use crate::row::SortKey;
use crate::row::ViewInfo;
use crate::row::ViewSpec;
use crate::schema;
use crate::schema::StoredRow;
use crate::schema::StoredView;
use crate::schema::StoredViewRow;
use crate::CancelToken;

/// Messages read per scan batch.
const SCAN_BATCH: u64 = 256;

/// Largest message a body scan will decode. Larger messages make the result
/// explicitly incomplete instead of allocating an unbounded body.
pub const SEARCH_TEXT_BUDGET: u64 = 16 * 1024 * 1024;

/// Most messages a threaded view will hold while grouping. The upstream JWZ
/// algorithm keeps its containers in memory; past this the archive stays in
/// flat mode with an explicit message.
pub const MAX_THREAD_MESSAGES: u64 = 50_000;

/// Terms of `query` the upstream parser could not understand, as typed.
///
/// A window uses this to report an invalid filter before a search is sent.
#[must_use]
pub fn query_problems(query: &str) -> Vec<String> {
    parse_query(query).invalid
}

/// Whether `query` needs the bounded body scan rather than metadata alone.
#[must_use]
pub fn query_needs_body_scan(query: &str) -> bool {
    needs_body_scan(&parse_query(query))
}

/// Build and publish one view.
pub fn build_view(
    database: &Database,
    source: &Path,
    spec: &ViewSpec,
    progress: &mut dyn ProgressSink,
    cancel: &CancelToken,
) -> Result<ViewInfo> {
    let parsed = parse_query(&spec.query);
    if !parsed.invalid.is_empty() {
        return Err(ArchiveError::Query(parsed.invalid.clone()));
    }
    let view_id = allocate_view_id(database)?;

    let outcome = (|| -> Result<(u64, bool)> {
        let filtered = !parsed.is_empty()
            || spec.label.is_some()
            || spec.within.is_some()
            || spec.only.is_some();
        let (matched, mut truncated) = if filtered {
            scan_matches(database, source, spec, &parsed, progress, cancel)?
        } else {
            (0, false)
        };
        let coverage = if filtered {
            Coverage::Matches
        } else {
            Coverage::WholeArchive
        };
        let total = if spec.threaded {
            build_threaded(database, view_id, spec, coverage, matched, progress, cancel)?
        } else {
            build_flat(database, view_id, spec, coverage, progress, cancel)?
        };
        truncated |= total.truncated;
        Ok((total.count, truncated))
    })();

    let (total, truncated) = match outcome {
        Ok(result) => result,
        Err(error) => {
            let _ = delete_view(database, view_id);
            return Err(error);
        }
    };

    let transaction = database.begin_write()?;
    {
        let mut views = transaction.open_table(schema::VIEWS)?;
        let stored = StoredView {
            query: spec.query.clone(),
            label: spec.label.clone(),
            sort: spec.sort,
            direction: spec.direction,
            threaded: spec.threaded,
            total,
            complete: true,
            truncated,
            within: spec.within,
        };
        let bytes = postcard::to_allocvec(&stored).map_err(|error| {
            ArchiveError::Unsupported(format!("cannot encode view metadata: {error}"))
        })?;
        views.insert(view_id, bytes.as_slice())?;
    }
    transaction.commit()?;

    Ok(ViewInfo {
        id: view_id,
        spec: spec.clone(),
        total,
        complete: true,
        truncated,
    })
}

/// Which messages a view is built from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Coverage {
    /// Only the messages the query selected.
    Matches,
    /// Every message in the archive.
    WholeArchive,
}

/// Result of writing the rows of a view.
struct BuiltView {
    count: u64,
    truncated: bool,
}

/// Populate a flat view from the precomputed order indexes.
fn build_flat(
    database: &Database,
    view_id: u64,
    spec: &ViewSpec,
    coverage: Coverage,
    progress: &mut dyn ProgressSink,
    cancel: &CancelToken,
) -> Result<BuiltView> {
    match coverage {
        Coverage::Matches => build_sorted_selection(database, view_id, spec, progress, cancel),
        Coverage::WholeArchive => build_indexed_view(
            database,
            view_id,
            spec.sort,
            spec.direction,
            progress,
            cancel,
        ),
    }
}

/// Write every message in the chosen precomputed order.
fn build_indexed_view(
    database: &Database,
    view_id: u64,
    sort: SortKey,
    direction: Direction,
    progress: &mut dyn ProgressSink,
    cancel: &CancelToken,
) -> Result<BuiltView> {
    let transaction = database.begin_write()?;
    let mut count = 0u64;
    {
        let mut rows = transaction.open_table(schema::VIEW_ROWS)?;
        let mut visit = |sequence: u64| -> Result<()> {
            if cancel.is_cancelled() {
                return Err(ArchiveError::Cancelled);
            }
            write_view_row(&mut rows, view_id, count, sequence, None)?;
            count += 1;
            Ok(())
        };
        match sort {
            SortKey::Date => {
                let table = transaction.open_multimap_table(schema::BY_DATE)?;
                walk_multimap(&table, direction, &mut visit)?;
            }
            SortKey::Size => {
                let table = transaction.open_multimap_table(schema::BY_SIZE)?;
                walk_multimap(&table, direction, &mut visit)?;
            }
            SortKey::From => {
                let table = transaction.open_multimap_table(schema::BY_FROM)?;
                walk_multimap(&table, direction, &mut visit)?;
            }
            SortKey::Subject => {
                let table = transaction.open_multimap_table(schema::BY_SUBJECT)?;
                walk_multimap(&table, direction, &mut visit)?;
            }
        }
    }
    transaction.commit()?;
    progress.report(Progress::determinate(
        JobKind::Searching,
        count,
        count,
        count,
    ));
    Ok(BuiltView {
        count,
        truncated: false,
    })
}

/// Write only selected messages, ordered by the requested typed key.
fn build_sorted_selection(
    database: &Database,
    view_id: u64,
    spec: &ViewSpec,
    progress: &mut dyn ProgressSink,
    cancel: &CancelToken,
) -> Result<BuiltView> {
    let transaction = database.begin_write()?;
    let count;
    {
        let selected = transaction.open_table(schema::SELECTED)?;
        let messages = transaction.open_table(schema::MESSAGES)?;
        let mut scratch = transaction.open_table(schema::SORT_SCRATCH)?;
        scratch.retain(|_, ()| false)?;

        for item in selected.iter()? {
            if cancel.is_cancelled() {
                return Err(ArchiveError::Cancelled);
            }
            let (key, _) = item?;
            let sequence = key.value();
            let Some(guard) = messages.get(sequence)? else {
                continue;
            };
            let row: StoredRow = postcard::from_bytes(guard.value()).map_err(|error| {
                ArchiveError::Unsupported(format!(
                    "message {sequence} row cannot be decoded: {error}"
                ))
            })?;
            let sort_key = schema::sort_key(spec.sort, &row);
            scratch.insert((sort_key.as_slice(), sequence), ())?;
        }
    }

    {
        let scratch = transaction.open_table(schema::SORT_SCRATCH)?;
        let mut rows = transaction.open_table(schema::VIEW_ROWS)?;
        let reverse = spec.direction == Direction::Descending;
        let mut ordinal = 0u64;
        if reverse {
            for item in scratch.iter()?.rev() {
                let (key, _) = item?;
                if cancel.is_cancelled() {
                    return Err(ArchiveError::Cancelled);
                }
                write_view_row(&mut rows, view_id, ordinal, key.value().1, None)?;
                ordinal += 1;
            }
        } else {
            for item in scratch.iter()? {
                let (key, _) = item?;
                if cancel.is_cancelled() {
                    return Err(ArchiveError::Cancelled);
                }
                write_view_row(&mut rows, view_id, ordinal, key.value().1, None)?;
                ordinal += 1;
            }
        }
        count = ordinal;
    }

    {
        let mut selected = transaction.open_table(schema::SELECTED)?;
        selected.retain(|_, ()| false)?;
        let mut scratch = transaction.open_table(schema::SORT_SCRATCH)?;
        scratch.retain(|_, ()| false)?;
    }

    transaction.commit()?;
    progress.report(Progress::determinate(
        JobKind::Searching,
        count,
        count,
        count,
    ));
    Ok(BuiltView {
        count,
        truncated: false,
    })
}

/// Build a threaded view using the upstream JWZ algorithm.
///
/// The query itself was already evaluated by `scan_matches`; this step only
/// reads the resulting selection, so it needs the spec, not the parsed terms.
fn build_threaded(
    database: &Database,
    view_id: u64,
    spec: &ViewSpec,
    coverage: Coverage,
    matched: u64,
    progress: &mut dyn ProgressSink,
    cancel: &CancelToken,
) -> Result<BuiltView> {
    let candidates = match coverage {
        Coverage::Matches => matched,
        Coverage::WholeArchive => database.begin_read()?.open_table(schema::MESSAGES)?.len()?,
    };
    if candidates > MAX_THREAD_MESSAGES {
        return Err(ArchiveError::Limit(format!(
            "This result has {candidates} messages. Threading would need more memory \
             than the viewer's budget; the archive stays in flat view. Narrow the \
             search to thread it."
        )));
    }

    let mut entries: Vec<MailEntry> = Vec::with_capacity(usize::try_from(candidates).unwrap_or(0));
    {
        let transaction = database.begin_read()?;
        let entries_table = transaction.open_table(schema::ENTRIES)?;
        if coverage == Coverage::Matches {
            let selected = transaction.open_table(schema::SELECTED)?;
            for item in selected.iter()? {
                if cancel.is_cancelled() {
                    return Err(ArchiveError::Cancelled);
                }
                let (key, _) = item?;
                let Some(value) = entries_table.get(key.value())? else {
                    continue;
                };
                entries.push(decode_entry(value.value(), key.value())?);
            }
        } else {
            for item in entries_table.iter()? {
                if cancel.is_cancelled() {
                    return Err(ArchiveError::Cancelled);
                }
                let (key, value) = item?;
                entries.push(decode_entry(value.value(), key.value())?);
            }
        }
    }
    if cancel.is_cancelled() {
        return Err(ArchiveError::Cancelled);
    }

    let mut threads = mboxshell::threading::build_threads(&entries);
    sort_threads(&mut threads, &entries, spec.sort, spec.direction);

    let transaction = database.begin_write()?;
    let mut count = 0u64;
    {
        let mut rows = transaction.open_table(schema::VIEW_ROWS)?;
        for (thread_index, thread) in threads.iter().enumerate() {
            let count_in_thread = u64::try_from(thread.total_count).unwrap_or(0);
            let thread_count = u32::try_from(count_in_thread).unwrap_or(u32::MAX);
            for (entry_index, depth) in &thread.nodes {
                if cancel.is_cancelled() {
                    return Err(ArchiveError::Cancelled);
                }
                let Some(entry) = entries.get(*entry_index) else {
                    continue;
                };
                let thread_row = crate::row::ThreadRow {
                    ordinal: u32::try_from(thread_index).unwrap_or(u32::MAX),
                    depth: u16::try_from(*depth).unwrap_or(u16::MAX),
                    count: thread_count,
                };
                write_view_row(&mut rows, view_id, count, entry.sequence, Some(thread_row))?;
                count += 1;
            }
        }
    }
    transaction.commit()?;
    progress.report(Progress::determinate(
        JobKind::Threading,
        count,
        count,
        count,
    ));
    Ok(BuiltView {
        count,
        truncated: false,
    })
}

/// Scan the archive and record the matching sequences in `SELECTED`.
/// Populate the selection table from an explicit identity set.
///
/// Rows that no longer exist in the index are skipped, so a bookmark from an
/// older archive revision cannot fail the view.
fn scan_selected(
    database: &Database,
    only: &[u64],
    progress: &mut dyn ProgressSink,
    cancel: &CancelToken,
) -> Result<(u64, bool)> {
    let transaction = database.begin_write()?;
    let mut matched = 0u64;
    {
        let entries = transaction.open_table(schema::ENTRIES)?;
        let mut selected = transaction.open_table(schema::SELECTED)?;
        selected.retain(|_, ()| false)?;
        for sequence in only {
            if cancel.is_cancelled() {
                return Err(ArchiveError::Cancelled);
            }
            if entries.get(*sequence)?.is_some() {
                selected.insert(*sequence, ())?;
                matched += 1;
            }
        }
    }
    transaction.commit()?;
    progress.report(Progress::determinate(
        JobKind::Searching,
        matched,
        matched,
        matched,
    ));
    Ok((matched, false))
}

fn scan_matches(
    database: &Database,
    source: &Path,
    spec: &ViewSpec,
    parsed: &SearchQuery,
    progress: &mut dyn ProgressSink,
    cancel: &CancelToken,
) -> Result<(u64, bool)> {
    if let Some(only) = &spec.only {
        return scan_selected(database, only, progress, cancel);
    }
    let transaction = database.begin_write()?;
    let mut matched = 0u64;
    let mut truncated = false;
    {
        let entries_table = transaction.open_table(schema::ENTRIES)?;
        let mut selected = transaction.open_table(schema::SELECTED)?;
        selected.retain(|_, ()| false)?;

        let parent_rows = match spec.within {
            Some(_) => Some(transaction.open_table(schema::VIEW_ROWS)?),
            None => None,
        };

        let mut store: Option<MboxStore> = None;
        let needs_body = needs_body_scan(parsed);
        let mut cursor = 0u64;
        let mut scanned = 0u64;
        let mut last_report = Instant::now() - Duration::from_secs(1);

        loop {
            if cancel.is_cancelled() {
                return Err(ArchiveError::Cancelled);
            }
            let mut batch: Vec<MailEntry> = Vec::new();
            match (spec.within, parent_rows.as_ref()) {
                (Some(parent), Some(rows)) => {
                    for item in rows
                        .range((parent, cursor)..(parent, u64::MAX))?
                        .take(SCAN_BATCH as usize)
                    {
                        let (key, value) = item?;
                        cursor = key.value().1.saturating_add(1);
                        let stored: StoredViewRow =
                            postcard::from_bytes(value.value()).map_err(|error| {
                                ArchiveError::Unsupported(format!(
                                    "parent view row cannot be decoded: {error}"
                                ))
                            })?;
                        if let Some(entry) = entries_table.get(stored.sequence)? {
                            batch.push(decode_entry(entry.value(), stored.sequence)?);
                        }
                    }
                }
                _ => {
                    for item in entries_table.range(cursor..)?.take(SCAN_BATCH as usize) {
                        let (key, value) = item?;
                        cursor = key.value().saturating_add(1);
                        batch.push(decode_entry(value.value(), key.value())?);
                    }
                }
            }
            if batch.is_empty() {
                break;
            }

            let candidates = if parsed.is_empty() {
                (0..batch.len()).collect::<Vec<_>>()
            } else if needs_body {
                metadata::search_metadata_candidates(&batch, parsed)
            } else {
                metadata::search_metadata(&batch, parsed)
            };

            if needs_body && !candidates.is_empty() && store.is_none() {
                store = Some(MboxStore::open(source)?);
            }
            for position in candidates {
                let entry = &batch[position];
                if !label_matches(entry, spec.label.as_deref()) {
                    continue;
                }
                let keep = if needs_body {
                    if entry.length > SEARCH_TEXT_BUDGET {
                        truncated = true;
                        false
                    } else {
                        let Some(store) = store.as_mut() else {
                            return Err(ArchiveError::Unsupported(
                                "the mailbox could not be opened for full-text search".to_string(),
                            ));
                        };
                        match readable_body_match(store, entry, parsed) {
                            Ok(outcome) => {
                                if outcome.partial {
                                    truncated = true;
                                }
                                outcome.matched
                            }
                            Err(error) => {
                                tracing::warn!(
                                    sequence = entry.sequence,
                                    %error,
                                    "body scan skipped a message"
                                );
                                truncated = true;
                                false
                            }
                        }
                    }
                } else {
                    true
                };
                if keep {
                    selected.insert(entry.sequence, ())?;
                    matched += 1;
                }
            }

            scanned += batch.len() as u64;
            if last_report.elapsed() >= Duration::from_millis(100) {
                progress.report(Progress::indeterminate(
                    JobKind::Searching,
                    scanned,
                    matched,
                ));
                last_report = Instant::now();
            }
        }
    }
    transaction.commit()?;
    Ok((matched, truncated))
}

/// One message's verdict from the readable-body pass.
struct BodyMatch {
    /// Whether every deferred group holds.
    matched: bool,
    /// Whether unreadable or truncated content means a negative is not final.
    partial: bool,
}

/// Evaluate the groups that need a body against the same readable text the
/// reader shows.
///
/// The search grammar and boolean precedence stay the upstream fork's: groups
/// are AND-ed, terms inside a group are OR-ed, and negation belongs to its
/// term. Only the body source differs, so an HTML-only message is searched as
/// readable prose instead of mail-parser's bare tag stripper. A message that
/// cannot be decoded, or whose readable text was cut, is marked partial; a
/// partial message may prove a positive but never a complete negative.
fn readable_body_match(
    store: &mut MboxStore,
    entry: &MailEntry,
    query: &SearchQuery,
) -> Result<BodyMatch> {
    let groups: Vec<&TermGroup> = query
        .groups
        .iter()
        .filter(|group| group.needs_body())
        .collect();
    if groups.is_empty() {
        return Ok(BodyMatch {
            matched: true,
            partial: false,
        });
    }
    let raw = store.get_raw_message(entry)?;
    let Some(message) = crate::body::parse(&raw) else {
        return Ok(BodyMatch {
            matched: false,
            partial: true,
        });
    };
    let readable = crate::body::readable_body(&message, SEARCH_TEXT_BUDGET);
    if matches!(
        readable.source,
        crate::body::BodySource::TooLarge | crate::body::BodySource::Unavailable
    ) {
        return Ok(BodyMatch {
            matched: false,
            partial: true,
        });
    }
    let text = readable.text.to_lowercase();
    let needs_names = groups.iter().any(|group| {
        group
            .terms
            .iter()
            .any(|term| term.field == SearchField::Filename)
    });
    let names = if needs_names {
        crate::body::attachment_filenames(&message)
    } else {
        Vec::new()
    };
    let matched = groups.iter().all(|group| {
        group
            .terms
            .iter()
            .any(|term| term_matches(entry, term, &text, &names))
    });
    Ok(BodyMatch {
        matched,
        partial: readable.truncated,
    })
}

/// One term against metadata, readable body text and attachment names.
fn term_matches(entry: &MailEntry, term: &SearchTerm, text: &str, names: &[String]) -> bool {
    let raw = match term.field {
        SearchField::All => {
            metadata_matches(entry, &term.operator) || operation_matches(text, &term.operator)
        }
        SearchField::Body => operation_matches(text, &term.operator),
        SearchField::Filename => names.iter().any(|name| match &term.operator {
            SearchOperator::Contains(needle) | SearchOperator::Exact(needle) => {
                name.to_lowercase().contains(needle)
            }
        }),
        SearchField::From => {
            operation_matches(&entry.from.address, &term.operator)
                || operation_matches(&entry.from.display_name, &term.operator)
        }
        SearchField::To => entry.to.iter().any(|address| {
            operation_matches(&address.address, &term.operator)
                || operation_matches(&address.display_name, &term.operator)
        }),
        SearchField::Cc => entry.cc.iter().any(|address| {
            operation_matches(&address.address, &term.operator)
                || operation_matches(&address.display_name, &term.operator)
        }),
        SearchField::Subject => operation_matches(&entry.subject, &term.operator),
        SearchField::Label => entry
            .labels
            .iter()
            .any(|label| operation_matches(label, &term.operator)),
        SearchField::MessageId => operation_matches(&entry.message_id, &term.operator),
    };
    if term.negated {
        !raw
    } else {
        raw
    }
}

fn metadata_matches(entry: &MailEntry, operator: &SearchOperator) -> bool {
    operation_matches(&entry.subject, operator)
        || operation_matches(&entry.from.address, operator)
        || operation_matches(&entry.from.display_name, operator)
        || entry.to.iter().any(|address| {
            operation_matches(&address.address, operator)
                || operation_matches(&address.display_name, operator)
        })
}

fn operation_matches(haystack: &str, operator: &SearchOperator) -> bool {
    let needle = match operator {
        SearchOperator::Contains(needle) | SearchOperator::Exact(needle) => needle,
    };
    if needle.is_empty() {
        return true;
    }
    if haystack.is_ascii() && needle.is_ascii() {
        haystack
            .as_bytes()
            .windows(needle.len())
            .any(|window| window.eq_ignore_ascii_case(needle.as_bytes()))
    } else {
        haystack.to_lowercase().contains(needle)
    }
}

/// Iterate a multimap in `direction` key order, visiting every sequence.
fn walk_multimap<K>(
    table: &redb::MultimapTable<'_, K, u64>,
    direction: Direction,
    visit: &mut dyn FnMut(u64) -> Result<()>,
) -> Result<()>
where
    K: redb::Key + 'static,
{
    if direction == Direction::Descending {
        for item in table.iter()?.rev() {
            let (_, values) = item?;
            for value in values {
                visit(value?.value())?;
            }
        }
    } else {
        for item in table.iter()? {
            let (_, values) = item?;
            for value in values {
                visit(value?.value())?;
            }
        }
    }
    Ok(())
}

fn write_view_row(
    rows: &mut Table<'_, (u64, u64), &[u8]>,
    view_id: u64,
    ordinal: u64,
    sequence: u64,
    thread: Option<crate::row::ThreadRow>,
) -> Result<()> {
    let row = StoredViewRow { sequence, thread };
    let bytes = postcard::to_allocvec(&row)
        .map_err(|error| ArchiveError::Unsupported(format!("cannot encode view row: {error}")))?;
    rows.insert((view_id, ordinal), bytes.as_slice())?;
    Ok(())
}

fn decode_entry(bytes: &[u8], sequence: u64) -> Result<MailEntry> {
    let entry: MailEntry = postcard::from_bytes(bytes).map_err(|error| {
        ArchiveError::Unsupported(format!("message {sequence} cannot be decoded: {error}"))
    })?;
    Ok(entry)
}

fn allocate_view_id(database: &Database) -> Result<u64> {
    let transaction = database.begin_write()?;
    let id;
    {
        let mut meta = transaction.open_table(schema::META)?;
        let current = meta
            .get("next_view")?
            .and_then(|value| value.value().parse::<u64>().ok())
            .unwrap_or(1);
        id = current;
        meta.insert("next_view", (current + 1).to_string().as_str())?;
    }
    transaction.commit()?;
    Ok(id)
}

/// Remove a partially built view and its rows, ignoring cleanup failures.
fn delete_view(database: &Database, view_id: u64) -> Result<()> {
    let transaction = database.begin_write()?;
    {
        let mut rows = transaction.open_table(schema::VIEW_ROWS)?;
        rows.retain_in((view_id, 0)..(view_id, u64::MAX), |_, _| false)?;
        let mut views = transaction.open_table(schema::VIEWS)?;
        views.remove(view_id)?;
        let mut selected = transaction.open_table(schema::SELECTED)?;
        selected.retain(|_, ()| false)?;
        let mut scratch = transaction.open_table(schema::SORT_SCRATCH)?;
        scratch.retain(|_, ()| false)?;
    }
    transaction.commit()?;
    Ok(())
}

/// Order threads by the chosen column, keeping the upstream order for dates.
fn sort_threads(
    threads: &mut [mboxshell::threading::Thread],
    entries: &[MailEntry],
    sort: SortKey,
    direction: Direction,
) {
    if sort == SortKey::Date {
        if direction == Direction::Ascending {
            threads.reverse();
        }
        return;
    }
    let key = |thread: &mboxshell::threading::Thread| -> String {
        let root = thread
            .nodes
            .first()
            .and_then(|(index, _)| entries.get(*index));
        match (sort, root) {
            (SortKey::From, Some(entry)) => entry.from.display().to_lowercase(),
            (SortKey::Subject, Some(entry)) => entry.subject.to_lowercase(),
            (SortKey::Size, Some(entry)) => format!("{:020}", entry.length),
            _ => String::new(),
        }
    };
    threads.sort_by(|a, b| {
        let ordering = key(a).cmp(&key(b));
        match direction {
            Direction::Ascending => ordering,
            Direction::Descending => ordering.reverse(),
        }
        .then_with(|| a.nodes.first().cmp(&b.nodes.first()))
    });
}

fn label_matches(entry: &MailEntry, label: Option<&str>) -> bool {
    match label {
        Some(label) => entry.labels.iter().any(|value| value == label),
        None => true,
    }
}

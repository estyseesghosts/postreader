//! Streaming merge of several MBOX files into one.
//!
//! A merge reads each input through mboxShell's own scanner, copies one
//! message at a time through [`SourceReader`], and publishes the result by
//! rename. Nothing loads a whole mailbox, and deduplication keeps its evidence
//! in a temporary disk-backed store under the application's cache, so a merge
//! of a million messages does not retain a million identifiers in memory.
//!
//! The output receives a blank line only at a junction that needs one. A merge
//! of well-formed inputs without deduplication is therefore the exact
//! concatenation of its inputs, which is what the terminal tool produces.

use std::io::BufRead;
use std::io::BufWriter;
use std::io::Read;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;

use mboxshell::export::mbox;
use mboxshell::fsutil;
use mboxshell::mailbox_naming;
use mboxshell::model::mail::MailEntry;
use mboxshell::parser::header;
use mboxshell::parser::mbox::MboxParser;
use redb::ReadableTable;
use redb::TableDefinition;
use sha2::Digest;
use sha2::Sha256;

use crate::error::ArchiveError;
use crate::error::Result;
use crate::fingerprint::SourceFingerprint;
use crate::progress::CancelToken;
use crate::progress::JobKind;
use crate::progress::Progress;
use crate::progress::ProgressSink;
use crate::source::MessageReader;
use crate::source::SourceReader;

/// How a merge treats duplicates and provenance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MergeOptions {
    /// Drop a later message that repeats an earlier Message-ID and content.
    pub dedup: bool,
    /// Add `X-Mbox-Source: <mailbox name>` to every written message.
    pub source_header: bool,
}

impl Default for MergeOptions {
    fn default() -> Self {
        Self {
            dedup: true,
            source_header: false,
        }
    }
}

/// What a merge produced.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergeReport {
    /// The mailbox that was written.
    pub output: PathBuf,
    /// Input mailboxes, in merge order.
    pub inputs: usize,
    /// Messages written.
    pub messages: u64,
    /// Messages dropped because an identical Message-ID and content were
    /// already written.
    pub duplicates_removed: u64,
    /// Messages that received an `X-Mbox-Source` header.
    pub source_headers_added: u64,
    /// Size of the committed mailbox.
    pub bytes: u64,
    /// Whether the user stopped the merge before the end. A cancelled merge
    /// leaves no partial output.
    pub cancelled: bool,
}

impl MergeReport {
    /// One line for the status bar.
    #[must_use]
    pub fn summary(&self) -> String {
        if self.cancelled {
            return "Merge cancelled; no output was written.".to_string();
        }
        let duplicates = if self.duplicates_removed > 0 {
            format!(", {} duplicate(s) removed", self.duplicates_removed)
        } else {
            String::new()
        };
        format!(
            "Merged {} message(s) from {} mailbox(es) into {} ({}{duplicates})",
            self.messages,
            self.inputs,
            self.output.display(),
            size_label(self.bytes)
        )
    }
}

/// Merge `inputs` into `output` in the order given.
///
/// Every input is fingerprinted before it is read and checked again afterwards,
/// so a mailbox that changes mid-merge aborts instead of producing a mixed
/// result. `output` may not be one of the inputs. A cancelled or failed merge
/// removes its temporary file and leaves any earlier output untouched.
pub fn merge(
    inputs: &[PathBuf],
    output: &Path,
    cache_root: &Path,
    options: &MergeOptions,
    progress: &mut dyn ProgressSink,
    cancel: &CancelToken,
) -> Result<MergeReport> {
    if inputs.is_empty() {
        return Err(ArchiveError::Unsupported(
            "choose at least one mailbox to merge".to_string(),
        ));
    }
    if output.as_os_str().is_empty() {
        return Err(ArchiveError::Unsupported(
            "choose an output mailbox".to_string(),
        ));
    }
    if let Some(input) = inputs.iter().find(|input| fsutil::same_file(output, input)) {
        return Err(ArchiveError::DestinationIsSource {
            path: input.clone(),
        });
    }
    if output.exists() && output.is_dir() {
        return Err(ArchiveError::Unsupported(format!(
            "{} is a directory; choose a file name for the merged mailbox",
            output.display()
        )));
    }

    let mut fingerprints = Vec::with_capacity(inputs.len());
    let mut total_bytes = 0u64;
    for input in inputs {
        let fingerprint = SourceFingerprint::read(input)?;
        total_bytes = total_bytes.saturating_add(fingerprint.length);
        fingerprints.push(fingerprint);
    }

    if let Some(parent) = output.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|error| ArchiveError::io(parent, error))?;
        }
    }

    let (tmp_path, tmp_file) =
        fsutil::create_temp_beside(output).map_err(|error| ArchiveError::io(output, error))?;
    let mut guard = TempGuard::new(tmp_path);
    let mut out = BufWriter::new(tmp_file);

    let mut report = MergeReport {
        output: output.to_path_buf(),
        inputs: inputs.len(),
        messages: 0,
        duplicates_removed: 0,
        source_headers_added: 0,
        bytes: 0,
        cancelled: false,
    };

    // Deduplication evidence lives on disk. The table is temporary: it is
    // removed whether the merge succeeds, fails or is cancelled. One write
    // transaction stays open across the whole merge so the check-and-insert is
    // cheap; the table has a small cache and never mirrors the mailbox in RAM.
    let dedup = DedupStore::open(cache_root)?;
    let transaction = dedup.database.begin_write()?;
    let mut table = transaction.open_table(DEDUP)?;

    let labels = mailbox_naming::unique_display_names(inputs);
    // The gap the previous message owes the next one. It is written only when
    // another message follows, so the final record is not padded.
    let mut pending_gap: &'static [u8] = b"";
    let mut completed_bytes = 0u64;
    let progress_cell = std::cell::RefCell::new(&mut *progress);
    let written_messages = std::cell::Cell::new(0u64);
    let failure: std::cell::RefCell<Option<String>> = std::cell::RefCell::new(None);

    for (index, input) in inputs.iter().enumerate() {
        if cancel.is_cancelled() {
            report.cancelled = true;
            break;
        }
        let fingerprint = &fingerprints[index];
        let mut source = SourceReader::open(input, fingerprint.length)?;
        let parser = MboxParser::new(input)?;
        let label = mbox::sanitize_header_value(&labels[index]);
        let base = completed_bytes;
        let mut sequence = 0u64;

        let mut callback = |offset: u64, length: u64, headers: &[u8], has_attachments: bool| {
            if cancel.is_cancelled() {
                return false;
            }
            let entry = match header::parse_headers_to_entry_scanned(
                headers,
                offset,
                length,
                sequence,
                Some(has_attachments),
            ) {
                Ok(entry) => entry,
                Err(error) => {
                    *failure.borrow_mut() = Some(format!("a message could not be read: {error}"));
                    return false;
                }
            };
            sequence = sequence.saturating_add(1);
            if offset
                .checked_add(length)
                .is_none_or(|end| end > fingerprint.length)
            {
                *failure.borrow_mut() = Some(format!(
                    "a message at byte {offset} reaches past the end of {}",
                    input.display()
                ));
                return false;
            }

            if options.dedup && !entry.message_id.is_empty() {
                let digest = match digest_message(&mut source, &entry, input) {
                    Ok(digest) => digest,
                    Err(error) => {
                        *failure.borrow_mut() = Some(error.to_string());
                        return false;
                    }
                };
                let key = dedup_key(&entry.message_id, &digest);
                let seen = table.get(key.as_slice()).map(|found| found.is_some());
                match seen {
                    Ok(true) => {
                        report.duplicates_removed += 1;
                        return true;
                    }
                    Ok(false) => {
                        if let Err(error) = table.insert(key.as_slice(), ()) {
                            *failure.borrow_mut() =
                                Some(format!("duplicate evidence could not be recorded: {error}"));
                            return false;
                        }
                    }
                    Err(error) => {
                        *failure.borrow_mut() =
                            Some(format!("duplicate evidence could not be read: {error}"));
                        return false;
                    }
                }
            }

            if out.write_all(pending_gap).is_err() {
                *failure.borrow_mut() = Some("the output could not be written".to_string());
                return false;
            }
            let written = if options.source_header {
                match source.message(&entry) {
                    Ok(mut reader) => {
                        match write_with_source_header(&mut reader, &label, &mut out) {
                            Ok(written) => {
                                report.source_headers_added += 1;
                                written
                            }
                            Err(error) => {
                                *failure.borrow_mut() =
                                    Some(format!("the output could not be written: {error}"));
                                return false;
                            }
                        }
                    }
                    Err(error) => {
                        *failure.borrow_mut() = Some(error.to_string());
                        return false;
                    }
                }
            } else {
                match write_record(&mut source, &entry, &mut out) {
                    Ok(written) => written,
                    Err(error) => {
                        *failure.borrow_mut() = Some(error);
                        return false;
                    }
                }
            };
            report.messages += 1;
            written_messages.set(report.messages);
            pending_gap = mbox::separator_padding(&written.1);
            if report.messages.is_multiple_of(1024) {
                progress_cell.borrow_mut().report(Progress::determinate(
                    JobKind::Merging,
                    base.saturating_add(offset).saturating_add(length),
                    total_bytes,
                    written_messages.get(),
                ));
            }
            true
        };
        let progress_callback = |read: u64, _file_total: u64| {
            progress_cell.borrow_mut().report(Progress::determinate(
                JobKind::Merging,
                base.saturating_add(read),
                total_bytes,
                written_messages.get(),
            ));
        };

        let parsed = parser.parse_headers_scanned_cancelable(
            &mut callback,
            Some(&progress_callback),
            &|| cancel.is_cancelled(),
        );
        match parsed {
            Ok(_) => {}
            Err(mboxshell::error::MboxError::Cancelled) => {
                report.cancelled = true;
                break;
            }
            Err(error) => return Err(ArchiveError::from(error)),
        }
        if let Some(message) = failure.borrow_mut().take() {
            return Err(ArchiveError::Unsupported(message));
        }
        if cancel.is_cancelled() {
            report.cancelled = true;
            break;
        }
        if !fingerprint.matches(input) {
            return Err(ArchiveError::SourceChanged {
                path: input.clone(),
            });
        }
        completed_bytes = completed_bytes.saturating_add(fingerprint.length);
    }

    drop(table);
    if report.cancelled || cancel.is_cancelled() {
        report.cancelled = true;
        return Ok(report);
    }
    transaction.commit()?;
    drop(dedup);

    out.flush()
        .map_err(|error| ArchiveError::io(output, error))?;
    drop(out);
    std::fs::rename(guard.path(), output).map_err(|error| ArchiveError::io(output, error))?;
    guard.disarm();
    report.bytes = std::fs::metadata(output).map_or(0, |metadata| metadata.len());
    progress.report(Progress::determinate(
        JobKind::Merging,
        total_bytes,
        total_bytes,
        report.messages,
    ));
    Ok(report)
}

/// Temporary output that disappears unless it was renamed into place.
struct TempGuard {
    path: PathBuf,
    armed: bool,
}

impl TempGuard {
    fn new(path: PathBuf) -> Self {
        Self { path, armed: true }
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for TempGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// A temporary disk-backed set of duplicate evidence.
struct DedupStore {
    database: redb::Database,
    path: PathBuf,
}

const DEDUP: TableDefinition<&[u8], ()> = TableDefinition::new("merge_dedup");

impl DedupStore {
    fn open(cache_root: &Path) -> Result<Self> {
        let directory = cache_root.join("merge");
        std::fs::create_dir_all(&directory).map_err(|error| ArchiveError::io(&directory, error))?;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos());
        let path = directory.join(format!("dedup-{}-{stamp}.redb", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let mut builder = redb::Builder::new();
        builder.set_cache_size(8 * 1024 * 1024);
        let database = builder
            .create(&path)
            .map_err(|error| ArchiveError::io(&path, std::io::Error::other(error)))?;
        let transaction = database.begin_write()?;
        {
            let _ = transaction.open_table(DEDUP)?;
        }
        transaction.commit()?;
        Ok(Self { database, path })
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for DedupStore {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.path());
    }
}

/// A key that identifies one message's duplicate evidence.
fn dedup_key(message_id: &str, digest: &[u8; 32]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(message_id.as_bytes());
    hasher.update([0]);
    hasher.update(digest);
    let mut key = [0u8; 32];
    key.copy_from_slice(&hasher.finalize());
    key
}

/// SHA-256 of a message without its envelope line, BOM or trailing line
/// breaks, matching the terminal merger's evidence.
fn digest_message(source: &mut SourceReader, entry: &MailEntry, path: &Path) -> Result<[u8; 32]> {
    const BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];
    /// Longest trailing run held back. Real messages end in one line break.
    const HOLD: usize = 1024;

    let prefix = source.read_prefix(entry, 8192)?;
    let mut skip = 0usize;
    if prefix.starts_with(&BOM) {
        skip += BOM.len();
    }
    if prefix
        .get(skip..)
        .is_some_and(|rest| rest.starts_with(b"From "))
    {
        skip += prefix[skip..]
            .iter()
            .position(|&byte| byte == b'\n')
            .map_or(prefix.len() - skip, |newline| newline + 1);
    }

    let mut reader = source.message(entry)?;
    if skip > 0 {
        let mut sink = std::io::sink();
        std::io::copy(&mut (&mut reader).take(skip as u64), &mut sink)
            .map_err(|error| ArchiveError::io(path, error))?;
    }

    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 256 * 1024];
    let mut held: Vec<u8> = Vec::with_capacity(4);
    loop {
        let read = reader
            .read(&mut buffer)
            .map_err(|error| ArchiveError::io(path, error))?;
        if read == 0 {
            break;
        }
        for &byte in &buffer[..read] {
            if byte == b'\r' || byte == b'\n' {
                if held.len() < HOLD {
                    held.push(byte);
                } else {
                    hasher.update(&held);
                    held.clear();
                    held.push(byte);
                }
            } else {
                if !held.is_empty() {
                    hasher.update(&held);
                    held.clear();
                }
                hasher.update([byte]);
            }
        }
    }
    // `held` is the trailing run, deliberately not hashed.
    let mut digest = [0u8; 32];
    digest.copy_from_slice(&hasher.finalize());
    Ok(digest)
}

/// Copy one record exactly, returning its byte count and last four bytes.
///
/// A message with an envelope line is copied byte for byte. One without an
/// envelope (a hand-built or imported record) gets a synthesized one, within
/// the same bound the exporter uses for conversion.
fn write_record(
    source: &mut SourceReader,
    entry: &MailEntry,
    out: &mut impl Write,
) -> std::result::Result<(u64, Vec<u8>), String> {
    let prefix = source
        .read_prefix(entry, 8)
        .map_err(|error| error.to_string())?;
    let after_bom = prefix
        .strip_prefix(&[0xEF, 0xBB, 0xBF][..])
        .unwrap_or(&prefix);
    if after_bom.starts_with(b"From ") {
        let mut reader = source.message(entry).map_err(|error| error.to_string())?;
        copy_stream(&mut reader, out).map_err(|error| error.to_string())
    } else {
        let raw = source
            .read_all(entry, crate::export::MAX_CONVERT_BYTES)
            .map_err(|error| error.to_string())?;
        let record = mbox::mbox_record(&raw, entry);
        out.write_all(&record).map_err(|error| error.to_string())?;
        // A synthesized record already ends in the blank line the next
        // separator needs, so it owes no gap.
        Ok((record.len() as u64, Vec::new()))
    }
}

/// Write one message with an `X-Mbox-Source` header, streaming its body.
///
/// The header becomes the first real RFC 5322 header, matching the message's
/// own line endings. A message that already carries `X-Mbox-Source` has that
/// header demoted to `X-Original-Mbox-Source`, so a sender cannot impersonate
/// the archive a message came from.
fn write_with_source_header(
    reader: &mut MessageReader<'_>,
    label: &str,
    out: &mut impl Write,
) -> std::io::Result<(u64, Vec<u8>)> {
    const BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];
    /// Retained bytes of one header line. The rest is copied after it.
    const LINE_CAP: usize = 64 * 1024;

    let mut written = 0u64;
    let mut line = Vec::with_capacity(256);
    let (first, ended) = read_line_capped(reader, &mut line, LINE_CAP)?;
    if first == 0 {
        // An empty message has no header block to insert into.
        return Ok((0, Vec::new()));
    }

    let mut body_line = line.as_slice();
    if body_line.starts_with(&BOM) {
        out.write_all(&BOM)?;
        written += BOM.len() as u64;
        body_line = &body_line[BOM.len()..];
    }

    let envelope = body_line.starts_with(b"From ");
    let terminator: &[u8] = if body_line.ends_with(b"\r\n") {
        b"\r\n"
    } else {
        b"\n"
    };
    if envelope {
        out.write_all(body_line)?;
        written += body_line.len() as u64;
        if !ended {
            // A one-line message with no newline cannot carry a header after
            // its envelope; terminate the envelope first.
            out.write_all(b"\n")?;
            written += 1;
        }
    }
    out.write_all(b"X-Mbox-Source: ")?;
    out.write_all(label.as_bytes())?;
    out.write_all(terminator)?;
    written += 15 + label.len() as u64 + terminator.len() as u64;
    if !envelope {
        out.write_all(body_line)?;
        written += body_line.len() as u64;
    }
    if !ended {
        let copied = copy_line_tail(reader, out)?;
        written += copied.0;
    }

    loop {
        let (read, ended) = read_line_capped(reader, &mut line, LINE_CAP)?;
        if read == 0 {
            break;
        }
        let blank = line == b"\n" || line == b"\r\n";
        match demote_source_header(&line) {
            Some(rest) => {
                out.write_all(b"X-Original-Mbox-Source:")?;
                out.write_all(rest)?;
                written += 23 + rest.len() as u64;
            }
            None => {
                out.write_all(&line)?;
                written += line.len() as u64;
            }
        }
        if !ended {
            let copied = copy_line_tail(reader, out)?;
            written += copied.0;
            continue;
        }
        if blank {
            break;
        }
    }

    let (bytes, tail) = copy_stream(reader, out)?;
    Ok((written + bytes, tail))
}

/// If `line` is an `X-Mbox-Source` header, the bytes after its colon.
fn demote_source_header(line: &[u8]) -> Option<&[u8]> {
    const NAME: &[u8] = b"x-mbox-source";
    let colon = memchr::memchr(b':', line)?;
    if line
        .get(..colon)
        .is_some_and(|name| name.eq_ignore_ascii_case(NAME))
    {
        Some(&line[colon + 1..])
    } else {
        None
    }
}

/// Read one line, retaining at most `cap` bytes.
///
/// The returned flag is true when the line ending (or EOF) was reached. When
/// it is false the reader is still inside the line and the caller must copy the
/// rest with [`copy_line_tail`], so an arbitrarily long line is never lost.
fn read_line_capped(
    reader: &mut impl BufRead,
    out: &mut Vec<u8>,
    cap: usize,
) -> std::io::Result<(usize, bool)> {
    out.clear();
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            return Ok((out.len(), true));
        }
        let take = match memchr::memchr(b'\n', available) {
            Some(index) => index + 1,
            None => available.len(),
        };
        if out.len() < cap {
            let room = cap - out.len();
            out.extend_from_slice(&available[..take.min(room)]);
        }
        let ended = available.get(take - 1) == Some(&b'\n');
        reader.consume(take);
        if ended {
            return Ok((out.len(), true));
        }
        if out.len() >= cap {
            return Ok((out.len(), false));
        }
    }
}

/// Copy the rest of a long line, returning its byte count and whether the line
/// ended (newline or EOF).
fn copy_line_tail(reader: &mut impl BufRead, out: &mut impl Write) -> std::io::Result<(u64, bool)> {
    let mut written = 0u64;
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            return Ok((written, true));
        }
        let take = match memchr::memchr(b'\n', available) {
            Some(index) => index + 1,
            None => available.len(),
        };
        out.write_all(&available[..take])?;
        written += take as u64;
        let ended = available.get(take - 1) == Some(&b'\n');
        reader.consume(take);
        if ended {
            return Ok((written, true));
        }
    }
}

/// Copy the rest of a reader, returning the byte count and last four bytes.
fn copy_stream(reader: &mut impl Read, out: &mut impl Write) -> std::io::Result<(u64, Vec<u8>)> {
    let mut buffer = vec![0u8; 256 * 1024];
    let mut tail: Vec<u8> = Vec::with_capacity(4);
    let mut written = 0u64;
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        out.write_all(&buffer[..read])?;
        written += read as u64;
        tail.extend_from_slice(&buffer[..read]);
        if tail.len() > 4 {
            let excess = tail.len() - 4;
            tail.drain(..excess);
        }
    }
    Ok((written, tail))
}

fn size_label(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KiB", "MiB", "GiB"];
    let mut value = bytes as f64;
    let mut unit = 0usize;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

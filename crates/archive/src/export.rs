//! Bounded message, attachment and mailbox export.
//!
//! Every format is written one message at a time: raw EML, Maildir and MBOX
//! records stream through a fixed-size buffer, and formats that must parse the
//! message (plain text and HTML) are refused above [`MAX_CONVERT_BYTES`]
//! instead of allocating without a bound. Nothing here builds an all-message
//! collection, so a filtered scope over a million-message archive costs the
//! same memory as a single exported message.
//!
//! Formatting itself lives in mboxShell and is reused through its streaming
//! seams, so the desktop output is byte-identical to the terminal tool's.

use std::fs::File;
use std::io::BufRead;
use std::io::BufWriter;
use std::io::Read;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;
use std::time::Instant;

use mboxshell::export::attachment::write_attachment;
use mboxshell::export::attachment::FolderNaming;
use mboxshell::export::csv::CsvWriter;
use mboxshell::export::eml::MboxrdUnescaper;
use mboxshell::export::html::HtmlOptions;
use mboxshell::export::html::InlineImages;
use mboxshell::export::maildir::maildir_flags;
use mboxshell::export::maildir::MaildirWriter;
use mboxshell::model::mail::MailBody;
use mboxshell::model::mail::MailEntry;

use crate::access::IndexRead;
use crate::error::ArchiveError;
use crate::error::Result;
use crate::progress::CancelToken;
use crate::progress::JobKind;
use crate::progress::Progress;
use crate::progress::ProgressSink;
use crate::row::ViewKind;
use crate::source::MessageReader;
use crate::source::SourceReader;

/// Messages per index page while walking a scope.
const BATCH: u32 = 128;

/// Bytes per streaming read or write.
const COPY_BLOCK: usize = 256 * 1024;

/// Header bytes inspected for Maildir state flags.
const HEADER_SAMPLE: u64 = 1024 * 1024;

/// Largest message the parsing formats accept.
///
/// Text and HTML conversion need the whole message in memory, and `mail-parser`
/// allocates decoded parts on top of that. A bigger message is reported as a
/// per-message failure that names the lossless formats instead.
pub const MAX_CONVERT_BYTES: u64 = 64 * 1024 * 1024;

/// Most individual failures kept in a report.
pub const MAX_REPORTED_FAILURES: usize = 50;

/// Minimum time between progress reports.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

/// Message formats the desktop can write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ExportFormat {
    /// One RFC 5322 file per message.
    Eml,
    /// One spreadsheet row per message.
    Csv,
    /// Headers and decoded text, one file per message.
    Text,
    /// A standalone HTML page per message.
    Html,
    /// One concatenated mailbox file.
    Mbox,
    /// One Maildir with `cur/`, `new/` and `tmp/`.
    Maildir,
}

impl ExportFormat {
    /// Whether the destination is a single file rather than a directory.
    pub fn writes_file(self) -> bool {
        matches!(self, Self::Csv | Self::Mbox)
    }

    /// Extension suggested for a file destination.
    pub fn default_extension(self) -> &'static str {
        match self {
            Self::Eml => "eml",
            Self::Csv => "csv",
            Self::Text => "txt",
            Self::Html => "html",
            Self::Mbox => "mbox",
            Self::Maildir => "",
        }
    }

    /// Short name for menus and reports.
    pub fn label(self) -> &'static str {
        match self {
            Self::Eml => "EML",
            Self::Csv => "CSV",
            Self::Text => "Plain text",
            Self::Html => "HTML",
            Self::Mbox => "MBOX",
            Self::Maildir => "Maildir",
        }
    }

    /// Whether this format copies the source message without converting it.
    ///
    /// A conversion failure can point at these formats instead.
    pub fn is_lossless(self) -> bool {
        matches!(self, Self::Eml | Self::Mbox | Self::Maildir)
    }
}

/// How exported files are named.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum ExportNaming {
    /// Date, sender and subject, the terminal tool's `dts`.
    #[default]
    DateSubject,
    /// The message's position in the whole mailbox (`0007`).
    ///
    /// The number is the archive sequence plus `start`, padded to `width`
    /// digits (`0` asks for the width the archive size needs), exactly as the
    /// terminal tool numbers files and attachment folders.
    Sequence {
        /// Number given to the first message: 0 or 1.
        start: u64,
        /// Minimum digits; 0 derives them from the message count.
        width: usize,
    },
}

impl ExportNaming {
    /// The upstream naming for an archive of `total` messages.
    fn folder_naming(self, total: u64) -> FolderNaming {
        match self {
            Self::DateSubject => FolderNaming::DateSubject,
            Self::Sequence { start, width } => {
                FolderNaming::sequence(start, width, usize::try_from(total).unwrap_or(usize::MAX))
            }
        }
    }

    /// Description for the export dialog.
    pub fn description(self) -> String {
        match self {
            Self::DateSubject => "date, sender and subject".to_string(),
            Self::Sequence { start, width: 0 } => {
                format!("message number, starting at {start}")
            }
            Self::Sequence { start, width } => {
                format!("message number, starting at {start}, at least {width} digits")
            }
        }
    }
}

/// Options for the HTML exporter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HtmlExportOptions {
    /// Keep the message's original markup instead of sanitizing it.
    ///
    /// This is the terminal tool's `--raw-html` and is never the default: an
    /// exported page is opened in a browser, which would run whatever script
    /// the message carried.
    pub raw: bool,
    /// Let the sanitized page load remote images.
    ///
    /// Off by default: a remote image is a tracking beacon that reports when
    /// and from where the archive was read.
    pub allow_remote_images: bool,
    /// Replace `cid:` references with embedded `data:` images.
    pub inline_images: bool,
}

impl Default for HtmlExportOptions {
    fn default() -> Self {
        Self {
            raw: false,
            allow_remote_images: false,
            inline_images: true,
        }
    }
}

/// Everything an export needs besides the archive, the scope and the
/// destination.
#[derive(Debug, Clone, PartialEq)]
pub struct ExportOptions {
    /// Format to write.
    pub format: ExportFormat,
    /// How files are named.
    pub naming: ExportNaming,
    /// Re-encode text parts of EML output as quoted-printable.
    pub quoted_printable: bool,
    /// CSV field separator.
    pub csv_separator: char,
    /// HTML conversion options.
    pub html: HtmlExportOptions,
    /// Replace an existing destination file the user named.
    ///
    /// Directory exports never overwrite: each file is created under its own
    /// name, with a suffix when that name is taken.
    pub replace_existing: bool,
}

impl Default for ExportOptions {
    fn default() -> Self {
        Self {
            format: ExportFormat::Eml,
            naming: ExportNaming::default(),
            quoted_printable: false,
            csv_separator: ',',
            html: HtmlExportOptions::default(),
            replace_existing: false,
        }
    }
}

/// Which messages to export.
///
/// Scopes are resolved against the index, never against the rows the table
/// happens to be showing: an export covers the whole result set even when the
/// window has only drawn the first page.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ExportScope {
    /// Exactly these messages, in this order.
    Selected(Vec<u64>),
    /// Every message of a built view, in view order.
    View(u64),
    /// Every message in the archive, in source order.
    All,
}

/// A resolved scope: how many messages and what to call it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopeInfo {
    /// Number of messages in scope.
    pub count: u64,
    /// Human-readable description for the dialog and the report.
    pub description: String,
}

/// One message that could not be exported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportFailure {
    /// Archive sequence of the message.
    pub sequence: u64,
    /// Subject, shortened for display.
    pub subject: String,
    /// Why it was skipped.
    pub reason: String,
}

/// What an export wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportReport {
    /// Where the files went.
    pub destination: PathBuf,
    /// Format that was written.
    pub format: ExportFormat,
    /// Description of the frozen scope.
    pub scope: String,
    /// Messages in the scope.
    pub attempted: u64,
    /// Messages written.
    pub written: u64,
    /// Messages skipped, each with a reason.
    pub failed: u64,
    /// Bytes written to the destination.
    pub bytes: u64,
    /// Whether the user stopped the job before the end.
    pub cancelled: bool,
    /// The first [`MAX_REPORTED_FAILURES`] failures.
    pub failures: Vec<ExportFailure>,
    /// Whether more failures occurred than are listed.
    pub failures_truncated: bool,
}

impl ExportReport {
    /// A one-line summary for the sheet.
    pub fn summary(&self) -> String {
        let mut line = format!(
            "{} of {} messages written to {} ({} bytes)",
            self.written,
            self.attempted,
            self.destination.display(),
            self.bytes
        );
        if self.failed > 0 {
            line.push_str(&format!("; {} skipped", self.failed));
        }
        if self.cancelled {
            line.push_str("; cancelled");
        }
        line
    }
}

/// Write `scope` in `options.format` under `destination`.
///
/// Returns a report even when the user cancels: the files already committed
/// are real, and the caller must tell the user how many were written. A
/// destination that is the source, an unreadable message range, or a full disk
/// is an error, and a partially written single-file output is removed.
pub fn export(
    index: &impl IndexRead,
    scope: &ExportScope,
    options: &ExportOptions,
    destination: &Path,
    progress: &mut dyn ProgressSink,
    cancel: &CancelToken,
) -> Result<ExportReport> {
    let info = resolve_scope(index, scope)?;
    validate_options(index, options, destination)?;
    prepare_destination(index, options, destination)?;

    if !index.fingerprint().matches(index.source()) {
        return Err(ArchiveError::SourceChanged {
            path: index.source().to_path_buf(),
        });
    }

    let mut source = SourceReader::open(index.source(), index.fingerprint().length)?;
    let total = info.count;
    let mut sink = Sink::create(options, destination, total)?;
    let mut report = ExportReport {
        destination: destination.to_path_buf(),
        format: options.format,
        scope: info.description,
        attempted: 0,
        written: 0,
        failed: 0,
        bytes: 0,
        cancelled: false,
        failures: Vec::new(),
        failures_truncated: false,
    };
    let mut last_report = Instant::now() - PROGRESS_INTERVAL;
    progress.report(Progress::determinate(JobKind::Exporting, 0, total, 0));

    for_each_sequence(index, scope, &mut |sequences| {
        for &sequence in sequences {
            if cancel.is_cancelled() {
                report.cancelled = true;
                return Ok(false);
            }
            report.attempted += 1;
            match sink.write(index, &mut source, sequence) {
                Ok(bytes) => {
                    report.written += 1;
                    report.bytes += bytes;
                }
                Err(WriteError::Message(reason)) => {
                    report.failed += 1;
                    if report.failures.len() < MAX_REPORTED_FAILURES {
                        report.failures.push(ExportFailure {
                            sequence,
                            subject: subject_for_report(index, sequence),
                            reason,
                        });
                    } else {
                        report.failures_truncated = true;
                    }
                }
                Err(WriteError::Fatal(error)) => return Err(error),
            }
            if last_report.elapsed() >= PROGRESS_INTERVAL {
                progress.report(Progress::determinate(
                    JobKind::Exporting,
                    report.attempted,
                    total,
                    report.written,
                ));
                last_report = Instant::now();
            }
        }
        Ok(true)
    })?;

    if !report.cancelled {
        sink.finish()?;
        if options.format.writes_file() {
            // Single-file formats are written once; report the file that was
            // actually committed rather than a running total.
            report.bytes = file_size(destination);
        }
    }
    progress.report(Progress::determinate(
        JobKind::Exporting,
        report.attempted,
        total,
        report.written,
    ));
    Ok(report)
}

/// Resolve how many messages a scope covers, without collecting them.
pub fn resolve_scope(index: &impl IndexRead, scope: &ExportScope) -> Result<ScopeInfo> {
    match scope {
        ExportScope::Selected(sequences) => {
            for &sequence in sequences {
                if sequence >= index.message_count() {
                    return Err(ArchiveError::Unsupported(format!(
                        "selection contains message {sequence}, which this archive does not have"
                    )));
                }
            }
            let count = u64::try_from(sequences.len()).unwrap_or(u64::MAX);
            Ok(ScopeInfo {
                count,
                description: format!("{count} selected messages"),
            })
        }
        ExportScope::View(view_id) => {
            let view = index.view(*view_id)?.ok_or_else(|| {
                ArchiveError::Unsupported("the result set is no longer available".to_string())
            })?;
            if !view.complete {
                return Err(ArchiveError::Unsupported(
                    "the result set is incomplete; run the search again before exporting"
                        .to_string(),
                ));
            }
            let description = match view.spec.kind() {
                ViewKind::All => format!("all {} messages", view.total),
                ViewKind::Search => format!("{} search results", view.total),
                ViewKind::Threads => format!("{} threaded messages", view.total),
            };
            Ok(ScopeInfo {
                count: view.total,
                description,
            })
        }
        ExportScope::All => Ok(ScopeInfo {
            count: index.message_count(),
            description: format!("all {} messages", index.message_count()),
        }),
    }
}

/// Visit every sequence in `scope`, one bounded batch at a time.
///
/// `visit` returns `false` to stop: a cancelled job must not keep reading
/// later batches.
fn for_each_sequence(
    index: &impl IndexRead,
    scope: &ExportScope,
    visit: &mut dyn FnMut(&[u64]) -> Result<bool>,
) -> Result<()> {
    match scope {
        ExportScope::Selected(sequences) => {
            for batch in sequences.chunks(BATCH as usize) {
                if !visit(batch)? {
                    return Ok(());
                }
            }
            Ok(())
        }
        ExportScope::View(view_id) => {
            let mut offset = 0u64;
            loop {
                let rows = index.rows(*view_id, offset, BATCH)?;
                if rows.is_empty() {
                    return Ok(());
                }
                offset += rows.len() as u64;
                let sequences: Vec<u64> = rows.into_iter().map(|row| row.sequence).collect();
                if !visit(&sequences)? {
                    return Ok(());
                }
            }
        }
        ExportScope::All => {
            let total = index.message_count();
            let mut sequence = 0u64;
            let mut batch = Vec::with_capacity(BATCH as usize);
            while sequence < total {
                batch.clear();
                let end = total.min(sequence + u64::from(BATCH));
                batch.extend(sequence..end);
                if !visit(&batch)? {
                    return Ok(());
                }
                sequence = end;
            }
            Ok(())
        }
    }
}

fn validate_options(
    index: &impl IndexRead,
    options: &ExportOptions,
    destination: &Path,
) -> Result<()> {
    if destination.as_os_str().is_empty() {
        return Err(ArchiveError::Unsupported(
            "choose a destination for the export".to_string(),
        ));
    }
    if options.quoted_printable && options.format != ExportFormat::Eml {
        return Err(ArchiveError::Unsupported(
            "quoted-printable output is an EML option".to_string(),
        ));
    }
    if matches!(options.csv_separator, '"' | '\r' | '\n') {
        return Err(ArchiveError::Unsupported(
            "a CSV separator cannot be a quote or a line break".to_string(),
        ));
    }
    if index.message_count() == 0 {
        return Err(ArchiveError::Unsupported(
            "this archive has no messages to export".to_string(),
        ));
    }
    Ok(())
}

/// Reject a destination that would clobber the source or an unrelated file.
fn prepare_destination(
    index: &impl IndexRead,
    options: &ExportOptions,
    destination: &Path,
) -> Result<()> {
    if mboxshell::fsutil::same_file(destination, index.source()) {
        return Err(ArchiveError::DestinationIsSource {
            path: destination.to_path_buf(),
        });
    }
    if options.format.writes_file() {
        if destination.exists() && !options.replace_existing {
            return Err(ArchiveError::Unsupported(format!(
                "{} already exists; choose another name or confirm replacing it",
                destination.display()
            )));
        }
        if let Some(parent) = destination.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|error| ArchiveError::io(parent, error))?;
            }
        }
        return Ok(());
    }
    std::fs::create_dir_all(destination).map_err(|error| ArchiveError::io(destination, error))
}

/// A per-message failure that does not stop the job, or a job-level error.
enum WriteError {
    /// This message could not be written; the rest can still be.
    Message(String),
    /// The destination or source failed; stop and report.
    Fatal(ArchiveError),
}

impl From<std::io::Error> for WriteError {
    fn from(error: std::io::Error) -> Self {
        Self::Fatal(ArchiveError::Unsupported(format!("write failed: {error}")))
    }
}

/// Output that becomes visible only after a successful rename.
struct PendingFile {
    path: PathBuf,
    committed: bool,
}

impl PendingFile {
    fn create(destination: &Path) -> Result<(Self, File)> {
        let (path, file) = mboxshell::fsutil::create_temp_beside(destination)
            .map_err(|error| ArchiveError::io(destination, error))?;
        Ok((
            Self {
                path,
                committed: false,
            },
            file,
        ))
    }

    fn commit(&mut self, destination: &Path) -> Result<()> {
        std::fs::rename(&self.path, destination)
            .map_err(|error| ArchiveError::io(destination, error))?;
        self.committed = true;
        Ok(())
    }
}

impl Drop for PendingFile {
    fn drop(&mut self) {
        if !self.committed {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// Open writers for one export job.
enum Sink {
    Eml {
        directory: PathBuf,
        naming: FolderNaming,
        quoted_printable: bool,
    },
    Csv {
        writer: CsvWriter<BufWriter<File>>,
        pending: PendingFile,
        destination: PathBuf,
    },
    Text {
        directory: PathBuf,
        naming: FolderNaming,
    },
    Html {
        directory: PathBuf,
        naming: FolderNaming,
        options: HtmlExportOptions,
    },
    Mbox {
        writer: BufWriter<File>,
        pending: PendingFile,
        destination: PathBuf,
    },
    Maildir {
        directory: PathBuf,
        writer: MaildirWriter,
    },
}

impl Sink {
    fn create(options: &ExportOptions, destination: &Path, total: u64) -> Result<Self> {
        let naming = options.naming.folder_naming(total);
        match options.format {
            ExportFormat::Eml => Ok(Self::Eml {
                directory: destination.to_path_buf(),
                naming,
                quoted_printable: options.quoted_printable,
            }),
            ExportFormat::Csv => {
                let (pending, file) = PendingFile::create(destination)?;
                let mut writer = CsvWriter::new(
                    BufWriter::new(file),
                    options.csv_separator,
                    false,
                    Some(naming),
                );
                writer
                    .write_header()
                    .map_err(|error| ArchiveError::io(destination, error))?;
                Ok(Self::Csv {
                    writer,
                    pending,
                    destination: destination.to_path_buf(),
                })
            }
            ExportFormat::Text => Ok(Self::Text {
                directory: destination.to_path_buf(),
                naming,
            }),
            ExportFormat::Html => Ok(Self::Html {
                directory: destination.to_path_buf(),
                naming,
                options: options.html,
            }),
            ExportFormat::Mbox => {
                let (pending, file) = PendingFile::create(destination)?;
                Ok(Self::Mbox {
                    writer: BufWriter::new(file),
                    pending,
                    destination: destination.to_path_buf(),
                })
            }
            ExportFormat::Maildir => Ok(Self::Maildir {
                directory: destination.to_path_buf(),
                writer: MaildirWriter::new(destination)
                    .map_err(|error| ArchiveError::io(destination, error))?,
            }),
        }
    }

    fn write(
        &mut self,
        index: &impl IndexRead,
        source: &mut SourceReader,
        sequence: u64,
    ) -> std::result::Result<u64, WriteError> {
        let entry = index.entry(sequence).map_err(WriteError::Fatal)?;
        match self {
            Self::Eml {
                directory,
                naming,
                quoted_printable,
            } => {
                if *quoted_printable {
                    write_eml_quoted_printable_file(source, &entry, directory, *naming)
                } else {
                    write_eml(source, &entry, directory, *naming)
                }
            }
            Self::Csv {
                writer,
                destination,
                ..
            } => {
                writer.write_row(&entry, None).map_err(|error| {
                    WriteError::Fatal(ArchiveError::io(destination.as_path(), error))
                })?;
                Ok(0)
            }
            Self::Text { directory, naming } => {
                let raw = convertible(source, &entry)?;
                let body = parse_body(&raw)?;
                let path = mboxshell::export::text::export_text_opts(
                    &entry,
                    &body,
                    directory,
                    Some(*naming),
                )
                .map_err(|error| WriteError::Message(error.to_string()))?;
                Ok(file_size(&path))
            }
            Self::Html {
                directory,
                naming,
                options,
            } => {
                let raw = convertible(source, &entry)?;
                let body = parse_body(&raw)?;
                let inline_images = if options.raw || !options.inline_images {
                    InlineImages::default()
                } else {
                    InlineImages::from_raw(&raw, &body).map_err(|error| {
                        WriteError::Message(format!("inline images could not be decoded: {error}"))
                    })?
                };
                let path = mboxshell::export::html::export_html_with(
                    &entry,
                    &body,
                    directory,
                    &HtmlOptions {
                        raw: options.raw,
                        allow_remote_images: options.allow_remote_images,
                        inline_images,
                        naming: Some(*naming),
                    },
                )
                .map_err(|error| WriteError::Message(error.to_string()))?;
                Ok(file_size(&path))
            }
            Self::Mbox { writer, .. } => {
                let mut reader = source.message(&entry).map_err(WriteError::Fatal)?;
                write_mbox_record(&mut reader, &entry, writer)
            }
            Self::Maildir { directory, writer } => write_maildir(writer, directory, source, &entry),
        }
    }

    fn finish(&mut self) -> Result<()> {
        match self {
            Self::Eml { .. } | Self::Text { .. } | Self::Html { .. } | Self::Maildir { .. } => {
                Ok(())
            }
            Self::Csv {
                writer,
                pending,
                destination,
            } => {
                writer
                    .flush()
                    .map_err(|error| ArchiveError::io(destination.as_path(), error))?;
                pending.commit(destination.as_path())
            }
            Self::Mbox {
                writer,
                pending,
                destination,
            } => {
                writer
                    .flush()
                    .map_err(|error| ArchiveError::io(destination.as_path(), error))?;
                pending.commit(destination.as_path())
            }
        }
    }
}

/// Write one message as EML, with its source bytes unescaped.
fn write_eml(
    source: &mut SourceReader,
    entry: &MailEntry,
    directory: &Path,
    naming: FolderNaming,
) -> std::result::Result<u64, WriteError> {
    write_eml_file(entry, directory, naming, |created, writer| {
        let mut reader = source.message(entry).map_err(WriteError::Fatal)?;
        let mut buffer = vec![0u8; COPY_BLOCK];
        stream_unescaped(&mut reader, writer, &mut buffer).map_err(|error| fatal(created, error))
    })
}

/// Write one message as EML, re-encoding its text parts as quoted-printable.
fn write_eml_quoted_printable_file(
    source: &mut SourceReader,
    entry: &MailEntry,
    directory: &Path,
    naming: FolderNaming,
) -> std::result::Result<u64, WriteError> {
    write_eml_file(entry, directory, naming, |_, writer| {
        write_eml_quoted_printable(source, entry, writer)
    })
}

/// Create a unique EML file, let `write` fill it, and discard it on failure.
fn write_eml_file(
    entry: &MailEntry,
    directory: &Path,
    naming: FolderNaming,
    write: impl FnOnce(&Path, &mut BufWriter<File>) -> std::result::Result<u64, WriteError>,
) -> std::result::Result<u64, WriteError> {
    let file_name = match FolderNaming::file_stem(Some(naming), entry) {
        Some(stem) => format!("{stem}.eml"),
        None => mboxshell::export::eml::eml_filename(entry),
    };
    let target = directory.join(file_name);
    let (created, file) =
        mboxshell::fsutil::create_unique(&target).map_err(|error| fatal(&target, error))?;
    let mut writer = BufWriter::new(file);

    let result = write(&created, &mut writer);

    let bytes = match result {
        Ok(bytes) => bytes,
        Err(error) => {
            drop(writer);
            let _ = std::fs::remove_file(&created);
            return Err(error);
        }
    };
    if let Err(error) = writer.flush() {
        drop(writer);
        let _ = std::fs::remove_file(&created);
        return Err(fatal(&created, error));
    }
    drop(writer);
    Ok(bytes)
}

/// Quoted-printable EML needs the MIME tree whole; keep it inside the bound.
fn write_eml_quoted_printable(
    source: &mut SourceReader,
    entry: &MailEntry,
    writer: &mut impl Write,
) -> std::result::Result<u64, WriteError> {
    let raw = convertible(source, entry)?;
    let stripped = mboxshell::export::eml::skip_from_line(&raw);
    let unescaped = mboxshell::export::eml::unescape_mboxrd(stripped);
    let bytes = mboxshell::export::eml::reencode_message_as_qp(unescaped);
    writer.write_all(&bytes).map_err(WriteError::from)?;
    Ok(bytes.len() as u64)
}

fn write_maildir(
    writer: &mut MaildirWriter,
    directory: &Path,
    source: &mut SourceReader,
    entry: &MailEntry,
) -> std::result::Result<u64, WriteError> {
    // Flags live in the header block; read it separately so the message body
    // never has to be in memory.
    let header = source
        .read_prefix(entry, HEADER_SAMPLE)
        .map_err(WriteError::Fatal)?;
    let flags = maildir_flags(&header, &entry.labels);
    let mut reader = source.message(entry).map_err(WriteError::Fatal)?;
    let mut buffer = vec![0u8; COPY_BLOCK];
    let mut written = 0u64;
    writer
        .write_message(entry, &flags, |file| {
            let mut out = BufWriter::new(file);
            written = stream_unescaped(&mut reader, &mut out, &mut buffer)?;
            out.flush()
        })
        .map_err(|error| fatal(directory, error))?;
    Ok(written)
}

/// Copy one mbox record with the blank line the next `From ` needs.
fn write_mbox_record(
    reader: &mut MessageReader<'_>,
    entry: &MailEntry,
    writer: &mut impl Write,
) -> std::result::Result<u64, WriteError> {
    let (drop_bom, prefix) = {
        let buffer = reader.fill_buf().map_err(WriteError::from)?;
        let drop_bom = buffer.starts_with(&UTF8_BOM);
        let rest = if drop_bom {
            &buffer[UTF8_BOM.len()..]
        } else {
            buffer
        };
        (
            drop_bom,
            rest.get(..5).map(<[u8]>::to_vec).unwrap_or_default(),
        )
    };
    if drop_bom {
        // The store hands out messages without a leading BOM; match it so the
        // copied record is byte-identical to the terminal exporter's.
        reader.consume(UTF8_BOM.len());
    }
    let mut buffer = vec![0u8; COPY_BLOCK];
    if prefix == b"From " {
        // The index points at the envelope line, so the record is the source
        // bytes unchanged; stream it and add the separating gap.
        let mut tail: Vec<u8> = Vec::with_capacity(4);
        let mut written = 0u64;
        loop {
            let read = reader.read(&mut buffer).map_err(WriteError::from)?;
            if read == 0 {
                break;
            }
            tail.extend_from_slice(&buffer[..read]);
            if tail.len() > 4 {
                let excess = tail.len() - 4;
                tail.drain(..excess);
            }
            writer
                .write_all(&buffer[..read])
                .map_err(WriteError::from)?;
            written += read as u64;
        }
        let padding = mboxshell::export::mbox::separator_padding(&tail);
        writer.write_all(padding).map_err(WriteError::from)?;
        written += padding.len() as u64;
        Ok(written)
    } else {
        // No envelope line (a hand-built message): fall back to the upstream
        // record builder, which synthesizes one and escapes the body.
        let mut raw = Vec::new();
        reader
            .take(MAX_CONVERT_BYTES + 1)
            .read_to_end(&mut raw)
            .map_err(WriteError::from)?;
        if raw.len() as u64 > MAX_CONVERT_BYTES {
            return Err(WriteError::Message(format!(
                "message is over {} MiB and has no envelope line to copy",
                MAX_CONVERT_BYTES / (1024 * 1024)
            )));
        }
        let record = mboxshell::export::mbox::mbox_record(&raw, entry);
        writer.write_all(&record).map_err(WriteError::from)?;
        Ok(record.len() as u64)
    }
}

/// Stream an EML-format message: envelope and mboxrd quoting removed.
fn stream_unescaped(
    reader: &mut MessageReader<'_>,
    writer: &mut impl Write,
    buffer: &mut [u8],
) -> std::io::Result<u64> {
    strip_envelope(reader)?;
    let mut unescaper = MboxrdUnescaper::new();
    let mut out = Vec::with_capacity(buffer.len() + 64);
    let mut written = 0u64;
    loop {
        let read = reader.read(buffer)?;
        if read == 0 {
            break;
        }
        unescaper.push(&buffer[..read], &mut out);
        writer.write_all(&out)?;
        written += out.len() as u64;
        out.clear();
    }
    unescaper.finish(&mut out);
    writer.write_all(&out)?;
    written += out.len() as u64;
    Ok(written)
}

const UTF8_BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];

/// Drop a leading BOM and the `From ` envelope line, as EML/Maildir require.
fn strip_envelope(reader: &mut MessageReader<'_>) -> std::io::Result<()> {
    let (drop_bom, starts_with_from) = {
        let buffer = reader.fill_buf()?;
        let drop_bom = buffer.starts_with(&UTF8_BOM);
        let rest = if drop_bom {
            &buffer[UTF8_BOM.len()..]
        } else {
            buffer
        };
        (drop_bom, rest.starts_with(b"From "))
    };
    if starts_with_from {
        loop {
            let available = reader.fill_buf()?;
            if available.is_empty() {
                return Ok(());
            }
            match memchr::memchr(b'\n', available) {
                Some(position) => {
                    reader.consume(position + 1);
                    return Ok(());
                }
                None => {
                    let length = available.len();
                    reader.consume(length);
                }
            }
        }
    }
    if drop_bom {
        reader.consume(UTF8_BOM.len());
    }
    Ok(())
}

/// Read a message the parsing formats can convert, or say why not.
fn convertible(
    source: &mut SourceReader,
    entry: &MailEntry,
) -> std::result::Result<Vec<u8>, WriteError> {
    source
        .read_all(entry, MAX_CONVERT_BYTES)
        .map_err(|error| match error {
            ArchiveError::Limit(reason) => WriteError::Message(format!(
                "{reason}; export it as EML or MBOX, which copy it without converting"
            )),
            other => WriteError::Fatal(other),
        })
}

fn parse_body(raw: &[u8]) -> std::result::Result<MailBody, WriteError> {
    mboxshell::parser::mime::parse_message_body(raw)
        .map_err(|error| WriteError::Message(format!("the message could not be decoded: {error}")))
}

fn fatal(path: &Path, error: std::io::Error) -> WriteError {
    WriteError::Fatal(ArchiveError::io(path, error))
}

fn file_size(path: &Path) -> u64 {
    std::fs::metadata(path)
        .map(|metadata| metadata.len())
        .unwrap_or(0)
}

fn subject_for_report(index: &impl IndexRead, sequence: u64) -> String {
    match index.entry(sequence) {
        Ok(entry) => shorten(&entry.subject, 120),
        Err(_) => String::new(),
    }
}

fn shorten(text: &str, max_chars: usize) -> String {
    let mut shortened: String = text.chars().take(max_chars).collect();
    if shortened.len() < text.len() {
        shortened.push('\u{2026}');
    }
    shortened
}

/// What a bulk attachment extraction wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentReport {
    /// Where the folders went.
    pub destination: PathBuf,
    /// Description of the frozen scope.
    pub scope: String,
    /// Messages in the scope.
    pub attempted: u64,
    /// Messages that carried at least one attachment.
    pub messages_with_attachments: u64,
    /// Attachment files written.
    pub written: u64,
    /// Attachments that could not be written.
    pub failed: u64,
    /// Bytes written.
    pub bytes: u64,
    /// Whether the user stopped the job.
    pub cancelled: bool,
    /// The first [`MAX_REPORTED_FAILURES`] failures.
    pub failures: Vec<ExportFailure>,
    /// Whether more failures occurred than are listed.
    pub failures_truncated: bool,
}

/// Extract every attachment of every message in `scope`.
///
/// Each message's attachments go into their own folder, named exactly like an
/// export under the same naming, so a message file and its attachment folder
/// share a name. Decoding needs the whole message, so oversized messages are
/// skipped with a reason rather than truncated.
pub fn export_attachments(
    index: &impl IndexRead,
    scope: &ExportScope,
    naming: ExportNaming,
    destination: &Path,
    progress: &mut dyn ProgressSink,
    cancel: &CancelToken,
) -> Result<AttachmentReport> {
    let info = resolve_scope(index, scope)?;
    if destination.as_os_str().is_empty() {
        return Err(ArchiveError::Unsupported(
            "choose a folder for the attachments".to_string(),
        ));
    }
    if mboxshell::fsutil::same_file(destination, index.source()) {
        return Err(ArchiveError::DestinationIsSource {
            path: destination.to_path_buf(),
        });
    }
    if !index.fingerprint().matches(index.source()) {
        return Err(ArchiveError::SourceChanged {
            path: index.source().to_path_buf(),
        });
    }
    std::fs::create_dir_all(destination).map_err(|error| ArchiveError::io(destination, error))?;

    let total = info.count;
    let folder_naming = naming.folder_naming(total);
    let mut source = SourceReader::open(index.source(), index.fingerprint().length)?;
    let mut report = AttachmentReport {
        destination: destination.to_path_buf(),
        scope: info.description,
        attempted: 0,
        messages_with_attachments: 0,
        written: 0,
        failed: 0,
        bytes: 0,
        cancelled: false,
        failures: Vec::new(),
        failures_truncated: false,
    };
    let mut last_report = Instant::now() - PROGRESS_INTERVAL;
    progress.report(Progress::determinate(JobKind::Exporting, 0, total, 0));

    for_each_sequence(index, scope, &mut |sequences| {
        for &sequence in sequences {
            if cancel.is_cancelled() {
                report.cancelled = true;
                return Ok(false);
            }
            report.attempted += 1;
            let entry = index.entry(sequence)?;
            match extract_message_attachments(&mut source, &entry, destination, folder_naming) {
                Ok(result) => {
                    if result.found {
                        report.messages_with_attachments += 1;
                    }
                    report.written += result.written;
                    report.bytes += result.bytes;
                    for failure in result.failures {
                        report.failed += 1;
                        push_failure(&mut report, sequence, &entry.subject, failure.reason);
                    }
                }
                Err(WriteError::Message(reason)) => {
                    report.failed += 1;
                    push_failure(&mut report, sequence, &entry.subject, reason);
                }
                Err(WriteError::Fatal(error)) => return Err(error),
            }
            if last_report.elapsed() >= PROGRESS_INTERVAL {
                progress.report(Progress::determinate(
                    JobKind::Exporting,
                    report.attempted,
                    total,
                    report.written,
                ));
                last_report = Instant::now();
            }
        }
        Ok(true)
    })?;

    progress.report(Progress::determinate(
        JobKind::Exporting,
        report.attempted,
        total,
        report.written,
    ));
    Ok(report)
}

fn push_failure(report: &mut AttachmentReport, sequence: u64, subject: &str, reason: String) {
    if report.failures.len() < MAX_REPORTED_FAILURES {
        report.failures.push(ExportFailure {
            sequence,
            subject: shorten(subject, 120),
            reason,
        });
    } else {
        report.failures_truncated = true;
    }
}

struct MessageAttachments {
    found: bool,
    written: u64,
    bytes: u64,
    failures: Vec<AttachmentFailure>,
}

struct AttachmentFailure {
    reason: String,
}

/// Write one message's attachments into its own folder.
fn extract_message_attachments(
    source: &mut SourceReader,
    entry: &MailEntry,
    destination: &Path,
    naming: FolderNaming,
) -> std::result::Result<MessageAttachments, WriteError> {
    let raw = convertible(source, entry)?;
    let folder = destination.join(naming.folder_name(entry));
    let mut result = MessageAttachments {
        found: false,
        written: 0,
        bytes: 0,
        failures: Vec::new(),
    };
    let count = mboxshell::parser::mime::visit_named_attachments(&raw, |_, name, data| {
        let Ok(()) = ensure_folder(&folder) else {
            result.failures.push(AttachmentFailure {
                reason: format!("cannot create {}", folder.display()),
            });
            return;
        };
        result.found = true;
        match write_attachment(name, data, &folder) {
            Ok(path) => {
                result.written += 1;
                result.bytes += file_size(&path);
            }
            Err(error) => result.failures.push(AttachmentFailure {
                reason: format!("{name}: {error}"),
            }),
        }
    });
    if count == 0 {
        return Ok(result);
    }
    Ok(result)
}

fn ensure_folder(folder: &Path) -> std::io::Result<()> {
    mboxshell::fsutil::create_dir_no_follow(folder)
}

/// Extract one attachment part of one message.
pub fn extract_attachment(
    index: &impl IndexRead,
    sequence: u64,
    part_index: usize,
    destination: &Path,
) -> Result<PathBuf> {
    if mboxshell::fsutil::same_file(destination, index.source()) {
        return Err(ArchiveError::DestinationIsSource {
            path: destination.to_path_buf(),
        });
    }
    let (filename, bytes) = attachment_part(index, sequence, part_index)?;
    std::fs::create_dir_all(destination).map_err(|error| ArchiveError::io(destination, error))?;
    write_attachment(&filename, &bytes, destination)
        .map_err(|error| ArchiveError::io(destination, error))
}

/// Extract one attachment part of one message to exactly `file`.
///
/// The save panel has already asked the user about replacing an existing
/// file, so this writes the path itself rather than adding a unique suffix.
/// The source archive is still refused.
pub fn extract_attachment_to(
    index: &impl IndexRead,
    sequence: u64,
    part_index: usize,
    file: &Path,
) -> Result<PathBuf> {
    if mboxshell::fsutil::same_file(file, index.source()) {
        return Err(ArchiveError::DestinationIsSource {
            path: file.to_path_buf(),
        });
    }
    let Some(folder) = file
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    else {
        return Err(ArchiveError::Unsupported(
            "choose a file for the attachment".to_string(),
        ));
    };
    let (_, bytes) = attachment_part(index, sequence, part_index)?;
    ensure_folder(folder).map_err(|error| ArchiveError::io(folder, error))?;
    std::fs::write(file, &bytes).map_err(|error| ArchiveError::io(file, error))?;
    Ok(file.to_path_buf())
}

fn attachment_part(
    index: &impl IndexRead,
    sequence: u64,
    part_index: usize,
) -> Result<(String, Vec<u8>)> {
    let mut source = SourceReader::open(index.source(), index.fingerprint().length)?;
    let entry = index.entry(sequence)?;
    let raw = source.read_all(&entry, MAX_CONVERT_BYTES)?;
    let body = mboxshell::parser::mime::parse_message_body(&raw)?;
    let Some(attachment) = body
        .attachments
        .iter()
        .find(|attachment| attachment.part_index == part_index)
    else {
        return Err(ArchiveError::Unsupported(format!(
            "message {sequence} has no attachment part {part_index}"
        )));
    };
    let mut bytes = None;
    mboxshell::parser::mime::visit_attachments(&raw, |index, data| {
        if index == part_index && bytes.is_none() {
            bytes = Some(data.to_vec());
        }
    })?;
    let Some(bytes) = bytes else {
        return Err(ArchiveError::Unsupported(format!(
            "attachment part {part_index} of message {sequence} could not be decoded"
        )));
    };
    Ok((attachment.filename.clone(), bytes))
}

/// Write the full decoded text of one message to exactly `file`.
///
/// The preview is bounded; this reads the whole message instead and is the
/// explicit action offered when the preview was truncated. Messages above
/// [`MAX_CONVERT_BYTES`] are refused rather than silently cut.
pub fn save_full_body(index: &impl IndexRead, sequence: u64, file: &Path) -> Result<PathBuf> {
    if mboxshell::fsutil::same_file(file, index.source()) {
        return Err(ArchiveError::DestinationIsSource {
            path: file.to_path_buf(),
        });
    }
    let Some(folder) = file
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    else {
        return Err(ArchiveError::Unsupported(
            "choose a file for the body".to_string(),
        ));
    };
    let mut source = SourceReader::open(index.source(), index.fingerprint().length)?;
    let entry = index.entry(sequence)?;
    let raw = source.read_all(&entry, MAX_CONVERT_BYTES)?;
    let body = mboxshell::parser::mime::parse_message_body(&raw)?;
    let text = match (body.text, body.html) {
        (Some(text), _) => text,
        (None, Some(html)) => mboxshell::parser::mime::html_to_text(&html, 80),
        (None, None) => String::new(),
    };
    ensure_folder(folder).map_err(|error| ArchiveError::io(folder, error))?;
    std::fs::write(file, text.as_bytes()).map_err(|error| ArchiveError::io(file, error))?;
    Ok(file.to_path_buf())
}

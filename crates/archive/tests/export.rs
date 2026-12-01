//! Differential tests: the bounded desktop export must produce the same
//! bytes as mboxShell's terminal exporters for the same selection.

use std::collections::BTreeMap;
use std::path::Path;
use std::path::PathBuf;

use mbox_archive::ArchiveId;
use mbox_archive::ArchiveIndex;
use mbox_archive::CancelToken;
use mbox_archive::ExportFormat;
use mbox_archive::ExportNaming;
use mbox_archive::ExportOptions;
use mbox_archive::ExportScope;
use mbox_archive::IndexOptions;
use mbox_archive::NoProgress;
use mboxshell::export::attachment::FolderNaming;
use mboxshell::export::html::HtmlOptions;
use mboxshell::export::html::InlineImages;
use mboxshell::index::builder;
use mboxshell::model::mail::MailEntry;
use mboxshell::store::reader::MboxStore;

struct Fixture {
    _dir: tempfile::TempDir,
    source: PathBuf,
    archive: ArchiveIndex,
}

fn fixture_source() -> String {
    let messages = [
        // 0: plain text, an mboxrd-escaped From line, reference-style reply
        "From alice@example.com Mon, 01 Jan 2024 09:00:00 +0000\n\
         From: Alice Example <alice@example.com>\n\
         To: Bob <bob@example.com>\n\
         Cc: carol@example.com\n\
         Subject: Budget Q1\n\
         Date: Mon, 01 Jan 2024 09:00:00 +0000\n\
         Message-ID: <a1@example.com>\n\
         X-Gmail-Labels: Inbox,Finance\n\
         Content-Type: text/plain\n\n\
         The quarterly budget is attached in spirit.\n\
         >From the finance team.\n\n",
        // 1: unicode subject and body, no trailing blank line (last message)
        "From eve@example.com Fri, 08 Mar 2024 13:00:00 +0000\n\
         From: \u{00c9}ve <eve@example.com>\n\
         Subject: Caf\u{00e9} r\u{00e9}union\n\
         Date: Fri, 08 Mar 2024 13:00:00 +0000\n\
         Message-ID: <e1@example.com>\n\
         Content-Type: text/plain; charset=utf-8\n\n\
         Nous parlerons du budget.\n\
         Deuxi\u{00e8}me ligne.\n\n",
        // 2: multipart with a hostile attachment filename
        "From dave@example.com Thu, 07 Mar 2024 12:00:00 +0000\n\
         From: Dave <dave@example.com>\n\
         Subject: Report\n\
         Date: Thu, 07 Mar 2024 12:00:00 +0000\n\
         Message-ID: <d1@example.com>\n\
         Content-Type: multipart/mixed; boundary=B\n\n\
         --B\n\
         Content-Type: text/plain\n\n\
         Please review.\n\n\
         --B\n\
         Content-Type: application/pdf; name=\"..\\\\..\\\\evil report.pdf\"\n\
         Content-Disposition: attachment; filename=\"..\\\\..\\\\evil report.pdf\"\n\
         Content-Transfer-Encoding: base64\n\n\
         UERGQllURVM=\n\
         --B--\n\n",
        // 3: same date/from/subject as 2? no: duplicate-looking names
        "From dave@example.com Fri, 08 Mar 2024 12:00:00 +0000\n\
         From: Dave <dave@example.com>\n\
         Subject: Report\n\
         Date: Fri, 08 Mar 2024 12:00:00 +0000\n\
         Message-ID: <d2@example.com>\n\
         Content-Type: text/plain\n\n\
         Second report.\n\n",
    ];
    messages.concat()
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let source = dir.path().join("parity.mbox");
        std::fs::write(&source, fixture_source()).expect("write fixture");
        let cache = dir.path().join("cache");
        let archive = ArchiveIndex::open(
            &source,
            &cache,
            ArchiveId::new(1),
            IndexOptions::default(),
            &mut NoProgress,
            &CancelToken::new(),
        )
        .expect("index");
        Self {
            _dir: dir,
            source,
            archive,
        }
    }

    fn upstream_entries(&self) -> Vec<MailEntry> {
        builder::build_index(&self.source, true, None).expect("upstream index")
    }

    fn upstream_store(&self) -> MboxStore {
        MboxStore::open(&self.source).expect("store")
    }
}

fn selected(entries: &[MailEntry]) -> Vec<&MailEntry> {
    entries.iter().collect()
}

fn options(format: ExportFormat) -> ExportOptions {
    ExportOptions {
        format,
        naming: ExportNaming::DateSubject,
        ..ExportOptions::default()
    }
}

fn directory_files(directory: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut files = BTreeMap::new();
    for entry in std::fs::read_dir(directory).expect("read dir") {
        let entry = entry.expect("dir entry");
        if entry.file_type().expect("type").is_file() {
            let name = entry.file_name().to_string_lossy().to_string();
            files.insert(name, std::fs::read(entry.path()).expect("read file"));
        }
    }
    files
}

fn export_to(
    fixture: &Fixture,
    format: ExportFormat,
    destination: &Path,
) -> mbox_archive::ExportReport {
    mbox_archive::export(
        &fixture.archive,
        &ExportScope::All,
        &options(format),
        destination,
        &mut NoProgress,
        &CancelToken::new(),
    )
    .expect("export")
}

#[test]
fn eml_output_matches_the_terminal_exporter_byte_for_byte() {
    let fixture = Fixture::new();
    let entries = fixture.upstream_entries();
    let selected = selected(&entries);

    let expected_dir = fixture._dir.path().join("expected-eml");
    let mut store = fixture.upstream_store();
    mboxshell::export::eml::export_multiple_eml_opts(
        &mut store,
        &selected,
        &expected_dir,
        false,
        Some(FolderNaming::DateSubject),
        &|_, _| {},
    )
    .expect("upstream eml");

    let actual_dir = fixture._dir.path().join("actual-eml");
    let report = export_to(&fixture, ExportFormat::Eml, &actual_dir);
    assert_eq!(report.written, entries.len() as u64);
    assert_eq!(report.failed, 0, "failures: {:?}", report.failures);
    assert_eq!(
        directory_files(&actual_dir),
        directory_files(&expected_dir),
        "EML files must be byte-identical"
    );
}

#[test]
fn quoted_printable_eml_matches_the_terminal_exporter() {
    let fixture = Fixture::new();
    let entries = fixture.upstream_entries();
    let selected = selected(&entries);

    let expected_dir = fixture._dir.path().join("expected-eml-qp");
    let mut store = fixture.upstream_store();
    mboxshell::export::eml::export_multiple_eml_opts(
        &mut store,
        &selected,
        &expected_dir,
        true,
        Some(FolderNaming::DateSubject),
        &|_, _| {},
    )
    .expect("upstream eml qp");

    let actual_dir = fixture._dir.path().join("actual-eml-qp");
    let mut opts = options(ExportFormat::Eml);
    opts.quoted_printable = true;
    let report = mbox_archive::export(
        &fixture.archive,
        &ExportScope::All,
        &opts,
        &actual_dir,
        &mut NoProgress,
        &CancelToken::new(),
    )
    .expect("export");
    assert_eq!(report.written, entries.len() as u64);
    assert_eq!(directory_files(&actual_dir), directory_files(&expected_dir));
}

#[test]
fn mbox_output_matches_the_terminal_exporter_byte_for_byte() {
    let fixture = Fixture::new();
    let entries = fixture.upstream_entries();
    let selected = selected(&entries);

    let expected = fixture._dir.path().join("expected.mbox");
    let mut store = fixture.upstream_store();
    mboxshell::export::mbox::export_mbox(&mut store, &selected, &expected, &|_, _| {})
        .expect("upstream mbox");

    let actual = fixture._dir.path().join("actual.mbox");
    let report = export_to(&fixture, ExportFormat::Mbox, &actual);
    assert_eq!(report.written, entries.len() as u64);
    assert_eq!(
        std::fs::read(&actual).expect("actual"),
        std::fs::read(&expected).expect("expected")
    );
    assert_eq!(
        report.bytes,
        std::fs::metadata(&actual).expect("meta").len()
    );
}

#[test]
fn csv_output_matches_the_terminal_exporter() {
    let fixture = Fixture::new();
    let entries = fixture.upstream_entries();
    let selected = selected(&entries);

    let expected = fixture._dir.path().join("expected.csv");
    mboxshell::export::csv::export_csv_with_separator(&selected, &expected, None, ',')
        .expect("upstream csv");

    let actual = fixture._dir.path().join("actual.csv");
    let report = export_to(&fixture, ExportFormat::Csv, &actual);
    assert_eq!(report.written, entries.len() as u64);
    assert_eq!(
        std::fs::read(&actual).expect("actual"),
        std::fs::read(&expected).expect("expected")
    );
}

#[test]
fn text_output_matches_the_terminal_exporter() {
    let fixture = Fixture::new();
    let entries = fixture.upstream_entries();
    let expected_dir = fixture._dir.path().join("expected-text");
    std::fs::create_dir_all(&expected_dir).expect("mkdir");
    let mut store = fixture.upstream_store();
    for entry in &entries {
        let body = store.get_message(entry).expect("body");
        mboxshell::export::text::export_text_opts(
            entry,
            &body,
            &expected_dir,
            Some(FolderNaming::DateSubject),
        )
        .expect("upstream text");
    }

    let actual_dir = fixture._dir.path().join("actual-text");
    let report = export_to(&fixture, ExportFormat::Text, &actual_dir);
    assert_eq!(report.written, entries.len() as u64);
    assert_eq!(directory_files(&actual_dir), directory_files(&expected_dir));
}

#[test]
fn html_output_matches_the_terminal_exporter() {
    let fixture = Fixture::new();
    let entries = fixture.upstream_entries();
    let expected_dir = fixture._dir.path().join("expected-html");
    std::fs::create_dir_all(&expected_dir).expect("mkdir");
    let mut store = fixture.upstream_store();
    for entry in &entries {
        let body = store.get_message(entry).expect("body");
        mboxshell::export::html::export_html_with(
            entry,
            &body,
            &expected_dir,
            &HtmlOptions {
                raw: false,
                allow_remote_images: false,
                inline_images: InlineImages::default(),
                naming: Some(FolderNaming::DateSubject),
            },
        )
        .expect("upstream html");
    }

    let actual_dir = fixture._dir.path().join("actual-html");
    let report = export_to(&fixture, ExportFormat::Html, &actual_dir);
    assert_eq!(report.written, entries.len() as u64);
    assert_eq!(directory_files(&actual_dir), directory_files(&expected_dir));
}

#[test]
fn maildir_output_matches_the_terminal_exporter_body_for_body() {
    let fixture = Fixture::new();
    let entries = fixture.upstream_entries();
    let selected = selected(&entries);

    let expected_dir = fixture._dir.path().join("expected-maildir");
    let mut store = fixture.upstream_store();
    mboxshell::export::maildir::export_maildir(&mut store, &selected, &expected_dir, &|_, _| {})
        .expect("upstream maildir");

    let actual_dir = fixture._dir.path().join("actual-maildir");
    let report = export_to(&fixture, ExportFormat::Maildir, &actual_dir);
    assert_eq!(report.written, entries.len() as u64);

    let mut expected_bodies: Vec<Vec<u8>> = std::fs::read_dir(expected_dir.join("cur"))
        .expect("cur")
        .map(|entry| std::fs::read(entry.expect("entry").path()).expect("read"))
        .collect();
    let mut actual_bodies: Vec<Vec<u8>> = std::fs::read_dir(actual_dir.join("cur"))
        .expect("cur")
        .map(|entry| std::fs::read(entry.expect("entry").path()).expect("read"))
        .collect();
    expected_bodies.sort();
    actual_bodies.sort();
    assert_eq!(actual_bodies, expected_bodies);
    assert!(actual_dir.join("tmp").is_dir());
    assert!(actual_dir.join("new").is_dir());
}

#[test]
fn a_view_scope_exports_the_whole_result_set_not_the_drawn_page() {
    let fixture = Fixture::new();
    let view = fixture
        .archive
        .build_view(
            &mbox_archive::ViewSpec {
                query: "budget".to_string(),
                ..mbox_archive::ViewSpec::default()
            },
            &mut NoProgress,
            &CancelToken::new(),
        )
        .expect("view");
    assert_eq!(view.total, 2);

    let destination = fixture._dir.path().join("view-eml");
    let report = mbox_archive::export(
        &fixture.archive,
        &ExportScope::View(view.id),
        &options(ExportFormat::Eml),
        &destination,
        &mut NoProgress,
        &CancelToken::new(),
    )
    .expect("export");
    assert_eq!(report.scope, "2 search results");
    assert_eq!(report.written, 2);
    assert_eq!(directory_files(&destination).len(), 2);
}

#[test]
fn a_selected_scope_keeps_the_given_order() {
    let fixture = Fixture::new();
    let destination = fixture._dir.path().join("selected.csv");
    let report = mbox_archive::export(
        &fixture.archive,
        &ExportScope::Selected(vec![3, 0]),
        &options(ExportFormat::Csv),
        &destination,
        &mut NoProgress,
        &CancelToken::new(),
    )
    .expect("export");
    assert_eq!(report.written, 2);
    let csv = std::fs::read_to_string(&destination).expect("csv");
    let rows: Vec<&str> = csv.lines().collect();
    assert_eq!(rows.len(), 3, "header plus two rows");
    assert!(rows[1].contains("<d2@example.com>"));
    assert!(rows[2].contains("<a1@example.com>"));
}

#[test]
fn the_source_can_never_be_the_destination() {
    let fixture = Fixture::new();
    let error = mbox_archive::export(
        &fixture.archive,
        &ExportScope::All,
        &options(ExportFormat::Mbox),
        &fixture.source,
        &mut NoProgress,
        &CancelToken::new(),
    )
    .expect_err("must refuse");
    assert!(matches!(
        error,
        mbox_archive::ArchiveError::DestinationIsSource { .. }
    ));
    assert_eq!(
        std::fs::read(&fixture.source).expect("source intact"),
        fixture_source().as_bytes()
    );
}

#[test]
fn an_existing_destination_needs_explicit_replacement() {
    let fixture = Fixture::new();
    let destination = fixture._dir.path().join("taken.csv");
    std::fs::write(&destination, "keep me").expect("write");

    let error = export_result(&fixture, ExportFormat::Csv, &destination).expect_err("must refuse");
    assert!(matches!(error, mbox_archive::ArchiveError::Unsupported(_)));
    assert_eq!(
        std::fs::read_to_string(&destination).expect("unchanged"),
        "keep me"
    );

    let mut opts = options(ExportFormat::Csv);
    opts.replace_existing = true;
    mbox_archive::export(
        &fixture.archive,
        &ExportScope::All,
        &opts,
        &destination,
        &mut NoProgress,
        &CancelToken::new(),
    )
    .expect("replace");
    assert!(std::fs::read_to_string(&destination)
        .expect("csv")
        .contains("Budget Q1"));
}

fn export_result(
    fixture: &Fixture,
    format: ExportFormat,
    destination: &Path,
) -> mbox_archive::Result<mbox_archive::ExportReport> {
    mbox_archive::export(
        &fixture.archive,
        &ExportScope::All,
        &options(format),
        destination,
        &mut NoProgress,
        &CancelToken::new(),
    )
}

#[test]
fn cancelling_reports_completed_files_and_leaves_no_partial_output() {
    let fixture = Fixture::new();
    let destination = fixture._dir.path().join("cancelled.mbox");
    let cancel = CancelToken::new();
    cancel.cancel();
    let report = mbox_archive::export(
        &fixture.archive,
        &ExportScope::All,
        &options(ExportFormat::Mbox),
        &destination,
        &mut NoProgress,
        &cancel,
    )
    .expect("report");
    assert!(report.cancelled);
    assert_eq!(report.written, 0);
    assert!(!destination.exists(), "no half-written mailbox");
    assert!(!fixture._dir.path().join("cancelled.mbox").exists());
}

#[test]
fn bulk_attachment_extraction_matches_the_terminal_tool() {
    let fixture = Fixture::new();
    let entries = fixture.upstream_entries();
    let selected = selected(&entries);

    let expected_dir = fixture._dir.path().join("expected-attachments");
    let mut store = fixture.upstream_store();
    mboxshell::export::attachment::export_bulk_attachments(
        &mut store,
        &selected,
        &expected_dir,
        FolderNaming::DateSubject,
        &|_, _| {},
    )
    .expect("upstream attachments");

    let actual_dir = fixture._dir.path().join("actual-attachments");
    let report = mbox_archive::export_attachments(
        &fixture.archive,
        &ExportScope::All,
        ExportNaming::DateSubject,
        &actual_dir,
        &mut NoProgress,
        &CancelToken::new(),
    )
    .expect("attachments");
    assert!(report.written >= 1, "the fixture has one attachment");
    assert_eq!(report.failed, 0, "failures: {:?}", report.failures);

    let expected_files = all_files(&expected_dir);
    let actual_files = all_files(&actual_dir);
    assert_eq!(actual_files, expected_files);
    for (name, bytes) in &actual_files {
        assert!(
            !name.contains(".."),
            "an attachment name must never become a path: {name}"
        );
        assert!(!bytes.is_empty() || name.ends_with(".pdf"), "{name}");
    }
}

fn all_files(directory: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut files = BTreeMap::new();
    collect_files(directory, directory, &mut files);
    files
}

fn collect_files(root: &Path, directory: &Path, files: &mut BTreeMap<String, Vec<u8>>) {
    for entry in std::fs::read_dir(directory).expect("read dir") {
        let entry = entry.expect("entry");
        let path = entry.path();
        if path.is_dir() {
            collect_files(root, &path, files);
        } else {
            let relative = path
                .strip_prefix(root)
                .expect("relative")
                .to_string_lossy()
                .to_string();
            files.insert(relative, std::fs::read(&path).expect("read"));
        }
    }
}

#[test]
fn one_attachment_can_be_extracted_by_part() {
    let fixture = Fixture::new();
    let entry = fixture.archive.entry(2).expect("entry");
    let body = mboxshell::parser::mime::parse_message_body(
        &std::fs::read(&fixture.source).expect("source")
            [entry.offset as usize..(entry.offset + entry.length) as usize],
    )
    .expect("body");
    let part = body.attachments.first().expect("attachment").part_index;

    let destination = fixture._dir.path().join("one-attachment");
    let path = mbox_archive::export::extract_attachment(&fixture.archive, 2, part, &destination)
        .expect("extract");
    assert_eq!(std::fs::read(&path).expect("bytes"), b"PDFBYTES");
    assert_eq!(path.parent(), Some(destination.as_path()));
}

#[test]
fn a_record_without_a_leading_from_line_falls_back_like_upstream() {
    let dir = tempfile::tempdir().expect("tempdir");
    let source = dir.path().join("bom.mbox");
    // A BOM before the first separator is accepted, but the raw message then
    // does not start with `From `; both exporters must synthesize an envelope.
    std::fs::write(
        &source,
        b"\xEF\xBB\xBFFrom a@b Thu Jan 01 09:00:00 2024\n\
          Subject: with bom\nDate: Mon, 01 Jan 2024 09:00:00 +0000\n\nbody\n",
    )
    .expect("write");
    let cache = dir.path().join("cache");
    let archive = ArchiveIndex::open(
        &source,
        &cache,
        ArchiveId::new(1),
        IndexOptions::default(),
        &mut NoProgress,
        &CancelToken::new(),
    )
    .expect("index");
    let destination = dir.path().join("out.mbox");
    let report = mbox_archive::export(
        &archive,
        &ExportScope::All,
        &options(ExportFormat::Mbox),
        &destination,
        &mut NoProgress,
        &CancelToken::new(),
    )
    .expect("export");
    assert_eq!(report.written, 1);

    let entries = builder::build_index(&source, true, None).expect("upstream index");
    let mut store = MboxStore::open(&source).expect("store");
    let expected = dir.path().join("expected.mbox");
    mboxshell::export::mbox::export_mbox(
        &mut store,
        &entries.iter().collect::<Vec<_>>(),
        &expected,
        &|_, _| {},
    )
    .expect("upstream");
    assert_eq!(
        std::fs::read(&destination).expect("output"),
        std::fs::read(&expected).expect("expected")
    );
}

#[test]
fn sequence_naming_numbers_files_for_the_whole_mailbox_and_adds_the_file_column() {
    let fixture = Fixture::new();
    let naming = ExportNaming::Sequence { start: 1, width: 3 };

    let eml_dir = fixture._dir.path().join("sequence-eml");
    let mut eml_options = options(ExportFormat::Eml);
    eml_options.naming = naming;
    mbox_archive::export(
        &fixture.archive,
        &ExportScope::All,
        &eml_options,
        &eml_dir,
        &mut NoProgress,
        &CancelToken::new(),
    )
    .expect("eml");

    let mut names: Vec<String> = directory_files(&eml_dir).into_keys().collect();
    names.sort();
    assert_eq!(names, vec!["001.eml", "002.eml", "003.eml", "004.eml"]);

    let csv_path = fixture._dir.path().join("sequence.csv");
    let mut csv_options = options(ExportFormat::Csv);
    csv_options.naming = naming;
    mbox_archive::export(
        &fixture.archive,
        &ExportScope::All,
        &csv_options,
        &csv_path,
        &mut NoProgress,
        &CancelToken::new(),
    )
    .expect("csv");
    let csv = std::fs::read_to_string(&csv_path).expect("csv");
    let rows: Vec<&str> = csv.lines().collect();
    assert!(rows[0].ends_with(",File"), "header was {}", rows[0]);
    let files: Vec<&str> = rows[1..]
        .iter()
        .map(|row| row.rsplit(',').next().expect("field"))
        .collect();
    assert_eq!(files, vec!["001", "002", "003", "004"]);
}

#[test]
fn options_that_do_not_belong_to_the_format_are_refused() {
    let fixture = Fixture::new();
    let mut options = options(ExportFormat::Mbox);
    options.quoted_printable = true;
    // A format that ignores the EML-only option must not silently accept it.
    let error = mbox_archive::export(
        &fixture.archive,
        &ExportScope::All,
        &options,
        &fixture._dir.path().join("ignored.mbox"),
        &mut NoProgress,
        &CancelToken::new(),
    )
    .expect_err("must refuse");
    assert!(matches!(error, mbox_archive::ArchiveError::Unsupported(_)));
}

#[test]
fn a_changed_source_is_refused_before_writing() {
    let fixture = Fixture::new();
    let destination = fixture._dir.path().join("stale.mbox");
    // Rewrite the source after the index was built, keeping its length.
    let mut bytes = std::fs::read(&fixture.source).expect("read");
    let position = bytes
        .windows(4)
        .position(|window| window == b"Dave")
        .expect("fixture text");
    bytes[position] = b'D';
    bytes[position + 1] = b'e';
    bytes[position + 2] = b'b';
    bytes[position + 3] = b'e';
    std::fs::write(&fixture.source, &bytes).expect("rewrite");
    let error = mbox_archive::export(
        &fixture.archive,
        &ExportScope::All,
        &options(ExportFormat::Mbox),
        &destination,
        &mut NoProgress,
        &CancelToken::new(),
    )
    .expect_err("must refuse a stale index");
    assert!(matches!(
        error,
        mbox_archive::ArchiveError::SourceChanged { .. }
    ));
    assert!(!destination.exists());
}

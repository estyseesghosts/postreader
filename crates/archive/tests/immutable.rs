//! The source archive is byte-identical after every read path.
//!
//! Reading, searching, previewing, raw paging, exporting and a forced cache
//! rebuild all operate on the source but must never write to it.

use std::path::Path;

use mbox_archive::preview::read_preview;
use mbox_archive::preview::read_raw_page;
use mbox_archive::preview::ReadOptions;
use mbox_archive::ArchiveId;
use mbox_archive::ArchiveIndex;
use mbox_archive::CancelToken;
use mbox_archive::Direction;
use mbox_archive::ExportFormat;
use mbox_archive::ExportOptions;
use mbox_archive::ExportScope;
use mbox_archive::IndexOptions;
use mbox_archive::NoProgress;
use mbox_archive::SortKey;
use mbox_archive::ViewSpec;
use sha2::Digest;
use sha2::Sha256;

fn source_text() -> String {
    let mut data = String::new();
    data.push_str(
        "From alice@example.test Mon, 01 Jan 2024 09:00:00 +0000\n\
         From: Alice Example <alice@example.test>\n\
         Subject: January invoice\n\
         Date: Mon, 01 Jan 2024 09:00:00 +0000\n\
         Message-ID: <one@example.test>\n\
         Content-Type: text/plain; charset=utf-8\n\n\
         payment received\n\n",
    );
    data.push_str(
        "From carol@example.test Mon, 01 Jan 2024 09:01:00 +0000\n\
         From: Carol <carol@example.test>\n\
         Subject: HTML note\n\
         Date: Mon, 01 Jan 2024 09:01:00 +0000\n\
         Message-ID: <two@example.test>\n\
         Content-Type: text/html; charset=utf-8\n\n\
         <html><body><h1>Notice</h1><p>contract signed</p></body></html>\n\n",
    );
    data.push_str(
        "From dave@example.test Mon, 01 Jan 2024 09:02:00 +0000\n\
         From: Dave <dave@example.test>\n\
         Subject: Attachment\n\
         Date: Mon, 01 Jan 2024 09:02:00 +0000\n\
         Message-ID: <three@example.test>\n\
         Content-Type: multipart/mixed; boundary=B\n\n\
         --B\nContent-Type: text/plain\n\nnotes for the invoice\n\
         --B\nContent-Type: text/plain; name=invoice.txt\n\
         Content-Disposition: attachment; filename=invoice.txt\n\npayload\n--B--\n\n",
    );
    data
}

fn digest(path: &Path) -> [u8; 32] {
    let bytes = std::fs::read(path).expect("read source");
    let mut hasher = Sha256::new();
    hasher.update(&bytes);
    hasher.finalize().into()
}

#[test]
fn browsing_searching_raw_export_and_rebuild_leave_the_source_untouched() {
    let dir = tempfile::tempdir().expect("tempdir");
    let source = dir.path().join("archive.mbox");
    std::fs::write(&source, source_text()).expect("write fixture");
    let before = digest(&source);
    let cache = dir.path().join("cache");
    let id = ArchiveId::new(7);

    let archive = ArchiveIndex::open(
        &source,
        &cache,
        id,
        IndexOptions::default(),
        &mut NoProgress,
        &CancelToken::new(),
    )
    .expect("index");
    assert_eq!(archive.message_count(), 3);

    // Every ordinary search route, including the readable-body path.
    for query in [
        "",
        "from:alice",
        "subject:invoice",
        "body:\"contract signed\"",
        "invoice",
        "has:attachment",
    ] {
        let view = archive
            .build_view(
                &ViewSpec {
                    query: query.to_string(),
                    sort: SortKey::Date,
                    direction: Direction::Ascending,
                    ..ViewSpec::default()
                },
                &mut NoProgress,
                &CancelToken::new(),
            )
            .expect("view");
        let rows = archive.rows(view.id, 0, 50).expect("rows");
        for row in &rows {
            let preview =
                read_preview(&archive, row.id.sequence, ReadOptions::default()).expect("preview");
            let _ = preview.text();
            let raw = read_raw_page(&archive, row.id.sequence, 0, 4096).expect("raw page");
            let _ = raw.bytes;
        }
    }

    // A cancelled search must not touch the source either.
    let cancelled = CancelToken::new();
    cancelled.cancel();
    let _ = archive.build_view(
        &ViewSpec {
            query: "invoice".to_string(),
            ..ViewSpec::default()
        },
        &mut NoProgress,
        &cancelled,
    );

    let export_dir = dir.path().join("export");
    std::fs::create_dir_all(&export_dir).expect("export dir");
    mbox_archive::export(
        &archive,
        &ExportScope::All,
        &ExportOptions {
            format: ExportFormat::Eml,
            ..ExportOptions::default()
        },
        &export_dir,
        &mut NoProgress,
        &CancelToken::new(),
    )
    .expect("export");

    drop(archive);

    // A forced rebuild rereads and rewrites the app cache, never the source.
    let rebuilt = ArchiveIndex::open(
        &source,
        &cache,
        id,
        IndexOptions {
            force_rebuild: true,
        },
        &mut NoProgress,
        &CancelToken::new(),
    )
    .expect("rebuild");
    assert_eq!(rebuilt.message_count(), 3);
    drop(rebuilt);

    assert_eq!(digest(&source), before, "the source archive changed");
}

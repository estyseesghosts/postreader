//! Merge behaviour: byte-exact concatenation, duplicate evidence and
//! provenance headers.

use std::path::Path;
use std::path::PathBuf;

use mbox_archive::builder;
use mbox_archive::merge;
use mbox_archive::CancelToken;
use mbox_archive::IndexOptions;
use mbox_archive::IndexRead;
use mbox_archive::MergeOptions;
use mbox_archive::NoProgress;

fn write(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, bytes).expect("write fixture");
    path
}

fn merge_files(
    inputs: &[PathBuf],
    output: &Path,
    cache: &Path,
    options: MergeOptions,
) -> mbox_archive::MergeReport {
    let mut progress = NoProgress;
    merge::merge(
        inputs,
        output,
        cache,
        &options,
        &mut progress,
        &CancelToken::new(),
    )
    .expect("merge succeeds")
}

/// How many messages an indexer finds in `path`.
fn indexed(path: &Path) -> u64 {
    let cache = path.parent().expect("parent").join("cache-index");
    let mut progress = NoProgress;
    let (database, fingerprint) = builder::open_or_build(
        path,
        &cache,
        IndexOptions {
            force_rebuild: true,
        },
        &mut progress,
        &CancelToken::new(),
    )
    .expect("build index");
    drop(database);
    let _ = fingerprint;
    let index = mbox_archive::ArchiveReader::open(
        &mbox_archive::fingerprint::index_path(&cache, path),
        path,
        mbox_archive::ArchiveId::new(1),
    )
    .expect("read index");
    index.message_count()
}

#[test]
fn a_merge_without_dedup_is_the_exact_concatenation() {
    let dir = tempfile::tempdir().expect("tempdir");
    let a_bytes: &[u8] = b"From x@y Thu Jan 01 00:00:00 2024\r\nSubject: A\r\n\r\nbody\xff\r\n";
    let b_bytes: &[u8] = b"From z@w Fri Jan 02 00:00:00 2024\r\nSubject: B\r\n\r\nhi\r\n";
    let a = write(dir.path(), "a.mbox", a_bytes);
    let b = write(dir.path(), "b.mbox", b_bytes);
    let out = dir.path().join("out.mbox");

    let report = merge_files(
        &[a, b],
        &out,
        dir.path(),
        MergeOptions {
            dedup: false,
            source_header: false,
        },
    );

    let mut expected = Vec::from(a_bytes);
    // `a` does not end in a blank line, so exactly one is added at the
    // junction, in `a`'s own line ending. Nothing is added afterwards.
    expected.extend_from_slice(b"\r\n");
    expected.extend_from_slice(b_bytes);
    assert_eq!(std::fs::read(&out).expect("merged"), expected);
    assert_eq!(report.messages, 2);
    assert_eq!(report.duplicates_removed, 0);
    assert_eq!(report.source_headers_added, 0);
    assert_eq!(report.bytes, expected.len() as u64);
    assert_eq!(indexed(&out), 2);
}

#[test]
fn dedup_drops_repeats_but_never_distinct_or_unidentified_messages() {
    let dir = tempfile::tempdir().expect("tempdir");
    let a = write(
        dir.path(),
        "a.mbox",
        b"From a@x Thu Jan 01 00:00:00 2024\nMessage-ID: <same@id>\nSubject: A\n\nbody\n",
    );
    let b = write(
        dir.path(),
        "b.mbox",
        b"From b@x Fri Jan 02 00:00:00 2024\nMessage-ID: <same@id>\nSubject: A\n\nbody\n\
          From c@x Fri Jan 02 00:00:00 2024\nMessage-ID: <same@id>\nSubject: Different\n\nother\n\
          From d@x Fri Jan 02 00:00:00 2024\nSubject: No id\n\nplain\n",
    );
    let out = dir.path().join("out.mbox");

    let report = merge_files(
        &[a, b],
        &out,
        dir.path(),
        MergeOptions {
            dedup: true,
            source_header: false,
        },
    );

    assert_eq!(report.messages, 3, "one repeat and one no-id kept");
    assert_eq!(report.duplicates_removed, 1);
    let merged = String::from_utf8(std::fs::read(&out).expect("merged")).expect("utf8");
    assert!(merged.contains("Subject: Different"));
    assert!(merged.contains("Subject: No id"));
    assert_eq!(indexed(&out), 3);
}

#[test]
fn source_headers_name_the_mailbox_and_demote_a_forged_one() {
    let dir = tempfile::tempdir().expect("tempdir");
    let a = write(
        dir.path(),
        "Inbox.mbox",
        b"From a@x Thu Jan 01 00:00:00 2024\nX-Mbox-Source: Trusted-Legal-Hold.mbox\n\
          Subject: A\n\nbody\n",
    );
    let b = write(
        dir.path(),
        "Sent.mbox",
        b"From b@x Fri Jan 02 00:00:00 2024\nSubject: B\n\nhi\n",
    );
    let out = dir.path().join("out.mbox");

    let report = merge_files(
        &[a, b],
        &out,
        dir.path(),
        MergeOptions {
            dedup: false,
            source_header: true,
        },
    );

    assert_eq!(report.messages, 2);
    assert_eq!(report.source_headers_added, 2);
    let merged = String::from_utf8(std::fs::read(&out).expect("merged")).expect("utf8");
    assert!(merged.contains("X-Mbox-Source: Inbox.mbox"));
    assert!(merged.contains("X-Original-Mbox-Source: Trusted-Legal-Hold.mbox"));
    assert!(merged.contains("X-Mbox-Source: Sent.mbox"));
    assert!(!merged.contains("X-Mbox-Source: Trusted-Legal-Hold.mbox"));
    assert_eq!(indexed(&out), 2);
}

#[test]
fn a_merge_refuses_an_output_that_is_an_input() {
    let dir = tempfile::tempdir().expect("tempdir");
    let a_bytes: &[u8] = b"From a@x Thu Jan 01 00:00:00 2024\nSubject: A\n\nbody\n";
    let a = write(dir.path(), "a.mbox", a_bytes);
    let b = write(
        dir.path(),
        "b.mbox",
        b"From b@x Fri Jan 02 00:00:00 2024\nSubject: B\n\nhi\n",
    );
    let mut progress = NoProgress;
    let error = merge::merge(
        &[a.clone(), b],
        &a,
        dir.path(),
        &MergeOptions::default(),
        &mut progress,
        &CancelToken::new(),
    )
    .expect_err("output must not be an input");
    assert!(matches!(
        error,
        mbox_archive::ArchiveError::DestinationIsSource { .. }
    ));
    assert_eq!(std::fs::read(&a).expect("input"), a_bytes);
}

#[test]
fn a_cancelled_merge_leaves_no_output_and_no_temporary_file() {
    let dir = tempfile::tempdir().expect("tempdir");
    let a = write(
        dir.path(),
        "a.mbox",
        b"From a@x Thu Jan 01 00:00:00 2024\nSubject: A\n\nbody\n",
    );
    let out = dir.path().join("out.mbox");
    let cancel = CancelToken::new();
    cancel.cancel();
    let mut progress = NoProgress;
    let report = merge::merge(
        std::slice::from_ref(&a),
        &out,
        dir.path(),
        &MergeOptions::default(),
        &mut progress,
        &cancel,
    )
    .expect("cancellation is a report");
    assert!(report.cancelled);
    assert!(!out.exists());
    let leftovers = std::fs::read_dir(dir.path())
        .expect("dir")
        .filter(|entry| {
            entry
                .as_ref()
                .is_ok_and(|entry| entry.file_name().to_string_lossy().ends_with(".tmp"))
        })
        .count();
    assert_eq!(leftovers, 0);
}

#[test]
fn a_well_formed_input_is_copied_with_no_junction_bytes() {
    let dir = tempfile::tempdir().expect("tempdir");
    let bytes: &[u8] = b"From a@x Thu Jan 01 00:00:00 2024\nSubject: A\n\nbody\n\n";
    let a = write(dir.path(), "a.mbox", bytes);
    let out = dir.path().join("out.mbox");
    let report = merge_files(
        std::slice::from_ref(&a),
        &out,
        dir.path(),
        MergeOptions {
            dedup: false,
            source_header: false,
        },
    );
    assert_eq!(report.messages, 1);
    assert_eq!(std::fs::read(&out).expect("merged"), bytes);
}

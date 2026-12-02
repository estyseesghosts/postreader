//! Search fixtures with distinct answers, run through the real disk index.

use std::collections::BTreeSet;

use mbox_archive::ArchiveId;
use mbox_archive::ArchiveIndex;
use mbox_archive::CancelToken;
use mbox_archive::Direction;
use mbox_archive::IndexOptions;
use mbox_archive::NoProgress;
use mbox_archive::SortKey;
use mbox_archive::ViewSpec;

fn source_text() -> String {
    let mut data = String::new();
    data.push_str(
        "From alice@example.test Mon, 01 Jan 2024 09:00:00 +0000\n\
         From: Alice Example <alice@example.test>\n\
         To: Reader <reader@example.test>\n\
         Subject: January invoice\n\
         Date: Mon, 01 Jan 2024 09:00:00 +0000\n\
         Message-ID: <one@example.test>\n\
         Content-Type: text/plain; charset=utf-8\n\n\
         payment received\n\n",
    );
    data.push_str(
        "From bob@example.test Mon, 01 Jan 2024 09:01:00 +0000\n\
         From: Bob <bob@example.test>\n\
         To: Reader <reader@example.test>\n\
         Subject: Meeting\n\
         Date: Mon, 01 Jan 2024 09:01:00 +0000\n\
         Message-ID: <two@example.test>\n\
         Content-Type: text/plain\n\n\
         January invoice\n\n",
    );
    data.push_str(
        "From alice@example.test Mon, 01 Jan 2024 09:02:00 +0000\n\
         From: Alice Example <alice@example.test>\n\
         To: Reader <reader@example.test>\n\
         Subject: Meeting\n\
         Date: Mon, 01 Jan 2024 09:02:00 +0000\n\
         Message-ID: <three@example.test>\n\
         Content-Type: text/plain\n\n\
         contract signed\n\n",
    );
    data.push_str(
        "From carol@example.test Mon, 01 Jan 2024 09:03:00 +0000\n\
         From: Carol <carol@example.test>\n\
         To: Reader <reader@example.test>\n\
         Subject: HTML note\n\
         Date: Mon, 01 Jan 2024 09:03:00 +0000\n\
         Message-ID: <four@example.test>\n\
         Content-Type: text/html; charset=utf-8\n\n\
         <html><body><h1>Notice</h1><p>contract signed</p></body></html>\n\n",
    );
    data.push_str(
        "From jose@example.test Mon, 01 Jan 2024 09:04:00 +0000\n\
         From: =?UTF-8?B?Sm9zw6k=?= <jose@example.test>\n\
         To: Reader <reader@example.test>\n\
         Subject: =?UTF-8?B?UsOpc3Vtw6k=?=\n\
         Date: Mon, 01 Jan 2024 09:04:00 +0000\n\
         Message-ID: <five@example.test>\n\
         Content-Type: text/plain; charset=utf-8\n\n\
         Café naïve\n\n",
    );
    data.push_str(
        "From dave@example.test Mon, 01 Jan 2024 09:05:00 +0000\n\
         From: Dave <dave@example.test>\n\
         To: Reader <reader@example.test>\n\
         Subject: Attachment\n\
         Date: Mon, 01 Jan 2024 09:05:00 +0000\n\
         Message-ID: <six@example.test>\n\
         Content-Type: multipart/mixed; boundary=B\n\n\
         --B\nContent-Type: text/plain\n\nnotes\n\
         --B\nContent-Type: text/plain; name=invoice.txt\n\
         Content-Disposition: attachment; filename=invoice.txt\n\npayload\n--B--\n\n",
    );
    data.push_str(
        "From erin@example.test Mon, 01 Jan 2024 09:06:00 +0000\n\
         From: Erin <erin@example.test>\n\
         To: Reader <reader@example.test>\n\
         Subject: Link note\n\
         Date: Mon, 01 Jan 2024 09:06:00 +0000\n\
         Message-ID: <seven@example.test>\n\
         Content-Type: text/html; charset=utf-8\n\n\
         <p>Read <a href=\"https://example.test/contract\">the note</a>.</p>\n\n",
    );
    data
}

struct Fixture {
    _dir: tempfile::TempDir,
    source: std::path::PathBuf,
    archive: ArchiveIndex,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let source = dir.path().join("search.mbox");
        std::fs::write(&source, source_text()).expect("write fixture");
        let archive = ArchiveIndex::open(
            &source,
            &dir.path().join("cache"),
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

    fn sequences(&self, query: &str) -> BTreeSet<u64> {
        self.view(query, None).0
    }

    fn view(&self, query: &str, within: Option<u64>) -> (BTreeSet<u64>, mbox_archive::ViewInfo) {
        let view = self
            .archive
            .build_view(
                &ViewSpec {
                    query: query.to_string(),
                    sort: SortKey::Date,
                    direction: Direction::Ascending,
                    within,
                    ..ViewSpec::default()
                },
                &mut NoProgress,
                &CancelToken::new(),
            )
            .expect("view");
        let rows = self.archive.rows(view.id, 0, 100).expect("rows");
        let sequences = rows.iter().map(|row| row.id.sequence).collect();
        (sequences, view)
    }
}

fn set(values: &[u64]) -> BTreeSet<u64> {
    values.iter().copied().collect()
}

#[test]
fn field_and_free_text_searches_match_the_fixture() {
    let fixture = Fixture::new();
    assert_eq!(fixture.sequences("from:alice"), set(&[0, 2]));
    assert_eq!(fixture.sequences("subject:invoice"), set(&[0]));
    assert_eq!(fixture.sequences("from:alice subject:invoice"), set(&[0]));
    assert_eq!(
        fixture.sequences("from:alice OR subject:invoice"),
        set(&[0, 2])
    );
    assert_eq!(
        fixture.sequences("-from:alice"),
        set(&[1, 3, 4, 5, 6]),
        "negation excludes both Alice messages"
    );
    assert_eq!(fixture.sequences(""), set(&[0, 1, 2, 3, 4, 5, 6]));
    assert_eq!(
        fixture.sequences("invoice"),
        set(&[0, 1]),
        "bare text matches subject and readable body, not filenames"
    );
}

#[test]
fn body_search_reads_html_only_messages_as_prose() {
    let fixture = Fixture::new();
    assert_eq!(
        fixture.sequences("body:\"contract signed\""),
        set(&[2, 3]),
        "the HTML-only message must match its readable text"
    );
    assert_eq!(fixture.sequences("body:\"payment received\""), set(&[0]));
    assert_eq!(fixture.sequences("body:contract -from:carol"), set(&[2, 6]));
}

#[test]
fn body_search_finds_a_visible_link_target() {
    let fixture = Fixture::new();
    assert_eq!(fixture.sequences("body:example.test"), set(&[6]));
    assert_eq!(fixture.sequences("body:\"the note\""), set(&[6]));
}

#[test]
fn unicode_and_encoded_headers_are_searchable() {
    let fixture = Fixture::new();
    assert_eq!(fixture.sequences("body:\"café naïve\""), set(&[4]));
    assert_eq!(fixture.sequences("subject:résumé"), set(&[4]));
    assert_eq!(fixture.sequences("from:josé"), set(&[4]));
}

#[test]
fn attachment_names_are_their_own_field() {
    let fixture = Fixture::new();
    assert_eq!(fixture.sequences("filename:invoice"), set(&[5]));
    assert_eq!(
        fixture.sequences("body:invoice"),
        set(&[1]),
        "a filename is not body text"
    );
}

#[test]
fn a_within_result_view_reuses_its_parent_scope() {
    let fixture = Fixture::new();
    let (_, parent) = fixture.view("from:alice", None);
    let (inside, _) = fixture.view("subject:meeting", Some(parent.id));
    assert_eq!(inside, set(&[2]), "only Alice's Meeting remains");
}

#[test]
fn the_upstream_evaluator_agrees_except_on_readable_html() {
    let fixture = Fixture::new();
    let entries = mboxshell::index::builder::build_index(&fixture.source, true, None)
        .expect("upstream index");
    for query in [
        "from:alice",
        "subject:invoice",
        "from:alice subject:invoice",
        "from:alice OR subject:invoice",
        "-from:alice",
        "invoice",
    ] {
        let (_, upstream) =
            mboxshell::search::execute(&fixture.source, &entries, query, None).expect("search");
        let expected: BTreeSet<u64> = upstream.iter().map(|index| *index as u64).collect();
        assert_eq!(
            fixture.sequences(query),
            expected,
            "upstream agrees for {query:?}"
        );
    }

    let (_, upstream) =
        mboxshell::search::execute(&fixture.source, &entries, "body:\"contract signed\"", None)
            .expect("search");
    let upstream: BTreeSet<u64> = upstream.iter().map(|index| *index as u64).collect();
    assert_eq!(
        fixture.sequences("body:\"contract signed\""),
        upstream,
        "both evaluators find the HTML paragraph"
    );

    let (_, upstream) =
        mboxshell::search::execute(&fixture.source, &entries, "body:example.test", None)
            .expect("search");
    let upstream: BTreeSet<u64> = upstream.iter().map(|index| *index as u64).collect();
    assert_eq!(
        fixture.sequences("body:example.test"),
        set(&[6]),
        "the readable body keeps a restrained link footnote"
    );
    assert!(
        upstream.is_empty(),
        "the upstream tag stripper drops the link target; got {upstream:?}"
    );
}

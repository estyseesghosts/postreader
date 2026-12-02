//! Differential tests: the paged desktop search must return the same
//! messages as mboxShell's in-memory `search::execute` for every query shape.

use std::path::Path;
use std::path::PathBuf;

use mbox_archive::ArchiveId;
use mbox_archive::ArchiveIndex;
use mbox_archive::CancelToken;
use mbox_archive::Direction;
use mbox_archive::IndexOptions;
use mbox_archive::NoProgress;
use mbox_archive::SortKey;
use mbox_archive::ViewSpec;

struct Fixture {
    _dir: tempfile::TempDir,
    source: PathBuf,
    archive: ArchiveIndex,
}

fn fixture_source() -> String {
    let messages = [
        // 0
        "From alice@example.com Mon, 01 Jan 2024 09:00:00 +0000\n\
         From: Alice Example <alice@example.com>\n\
         To: Bob <bob@example.com>\n\
         Cc: carol@example.com\n\
         Subject: Budget Q1\n\
         Date: Mon, 01 Jan 2024 09:00:00 +0000\n\
         Message-ID: <a1@example.com>\n\
         X-Gmail-Labels: Inbox,Finance\n\
         Content-Type: text/plain\n\n\
         The quarterly budget is attached in spirit.\n\n",
        // 1
        "From bob@example.com Tue, 02 Jan 2024 10:00:00 +0000\n\
         From: Bob Builder <bob@example.com>\n\
         To: alice@example.com\n\
         Subject: Meeting Notes\n\
         Date: Tue, 02 Jan 2024 10:00:00 +0000\n\
         Message-ID: <b1@example.com>\n\
         X-Gmail-Labels: Inbox\n\
         Content-Type: text/plain\n\n\
         Notes from the planning meeting.\n\n",
        // 2
        "From carol@example.com Wed, 06 Mar 2024 11:00:00 +0000\n\
         From: Carol <carol@example.com>\n\
         To: alice@example.com\n\
         Subject: Re: Budget Q1\n\
         Date: Wed, 06 Mar 2024 11:00:00 +0000\n\
         Message-ID: <c1@example.com>\n\
         In-Reply-To: <a1@example.com>\n\
         References: <a1@example.com>\n\
         X-Gmail-Labels: Finance\n\
         Content-Type: text/plain\n\n\
         A reply about the numbers.\n\n",
        // 3: attachment and a filename-only word
        "From dave@example.com Thu, 07 Mar 2024 12:00:00 +0000\n\
         From: Dave <dave@example.com>\n\
         Subject: Report\n\
         Date: Thu, 07 Mar 2024 12:00:00 +0000\n\
         Message-ID: <d1@example.com>\n\
         Content-Type: multipart/mixed; boundary=B\n\n\
         --B\nContent-Type: text/plain\n\nPlease review.\n\
         --B\nContent-Type: application/pdf; name=quarterly-report.pdf\n\
         Content-Disposition: attachment; filename=quarterly-report.pdf\n\nPDFBYTES\n\
         --B--\n\n",
        // 4: unicode subject, duplicate Message-ID of 0
        "From eve@example.com Fri, 08 Mar 2024 13:00:00 +0000\n\
         From: \u{00c9}ve <eve@example.com>\n\
         Subject: Caf\u{00e9} r\u{00e9}union\n\
         Date: Fri, 08 Mar 2024 13:00:00 +0000\n\
         Message-ID: <a1@example.com>\n\
         X-Gmail-Labels: Inbox\n\
         Content-Type: text/plain\n\n\
         Nous parlerons du budget.\n\n",
        // 5: body-only needle, quoted phrase, no message id
        "From frank@example.com Sat, 09 Mar 2024 14:00:00 +0000\n\
         From: Frank <frank@example.com>\n\
         Subject: Unrelated subject\n\
         Date: Sat, 09 Mar 2024 14:00:00 +0000\n\
         Content-Type: text/plain\n\n\
         There is a hidden needle in this message body.\n\n",
        // 6: large-ish message, 2023
        "From grace@example.com Sun, 31 Dec 2023 23:00:00 +0000\n\
         From: Grace <grace@example.com>\n\
         Subject: Old Year\n\
         Date: Sun, 31 Dec 2023 23:00:00 +0000\n\
         Message-ID: <g1@example.com>\n\
         Content-Type: text/plain\n\n\
         The old year ends.\n\n",
        // 7: labels with no Inbox, no attachment
        "From heidi@example.com Mon, 01 Apr 2024 08:00:00 +0000\n\
         From: Heidi <heidi@example.com>\n\
         Subject: Spam offer\n\
         Date: Mon, 01 Apr 2024 08:00:00 +0000\n\
         Message-ID: <h1@example.com>\n\
         X-Gmail-Labels: Spam\n\
         Content-Type: text/plain\n\n\
         Buy something.\n\n",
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

    fn upstream_sequences(&self, query: &str) -> Vec<u64> {
        let entries =
            mboxshell::index::builder::build_index(&self.source, true, None).expect("upstream");
        let (_query, results) =
            mboxshell::search::execute(&self.source, &entries, query, None).expect("search");
        let mut sequences: Vec<u64> = results
            .iter()
            .map(|index| entries[*index].sequence)
            .collect();
        sequences.sort_unstable();
        sequences
    }

    fn paged_sequences(&self, spec: &ViewSpec) -> Vec<u64> {
        let view = self
            .archive
            .build_view(spec, &mut NoProgress, &CancelToken::new())
            .expect("paged view");
        let mut sequences = Vec::new();
        let mut offset = 0u64;
        loop {
            let rows = self.archive.rows(view.id, offset, 64).expect("page");
            if rows.is_empty() {
                break;
            }
            offset += rows.len() as u64;
            sequences.extend(rows.into_iter().map(|row| row.sequence));
        }
        sequences.sort_unstable();
        sequences
    }
}

fn unsorted_spec(query: &str) -> ViewSpec {
    ViewSpec {
        query: query.to_string(),
        sort: SortKey::Date,
        direction: Direction::Ascending,
        ..ViewSpec::default()
    }
}

#[test]
fn an_explicit_identity_set_selects_exactly_those_messages() {
    let fixture = Fixture::new();
    let sequences = fixture.paged_sequences(&ViewSpec {
        only: Some(vec![0, 3, 4]),
        ..ViewSpec::default()
    });
    assert_eq!(sequences, vec![0, 3, 4]);

    // A stale bookmark for a sequence the index no longer has is skipped
    // rather than failing the whole view.
    let sequences = fixture.paged_sequences(&ViewSpec {
        only: Some(vec![999, 1]),
        ..ViewSpec::default()
    });
    assert_eq!(sequences, vec![1]);
}

#[test]
fn paged_search_matches_upstream_for_every_query_shape() {
    let fixture = Fixture::new();
    let queries = [
        "",
        "budget",
        "BUDGET",
        "from:alice",
        "from:alice OR from:bob",
        "from:alice OR from:bob subject:budget",
        "to:bob",
        "cc:carol",
        "subject:budget",
        "subject:\"budget q1\"",
        "body:needle",
        "hidden needle",
        "filename:quarterly",
        "id:a1@example.com",
        "has:attachment",
        "has:no-attachment",
        "label:Finance",
        "label:Inbox",
        "date:2024-01-01",
        "date:2024-01",
        "date:2024",
        "date:2024-01-01..2024-03-31",
        "after:2024-03-01",
        "before:2024-03-01",
        "size:>1000",
        "size:<200",
        "subject:caf\u{00e9}",
        "r\u{00e9}union",
        "-subject:spam",
        "-body:needle",
        "budget -from:carol",
        "from:alice OR subject:Spam",
    ];
    for query in queries {
        let expected = fixture.upstream_sequences(query);
        let actual = fixture.paged_sequences(&unsorted_spec(query));
        assert_eq!(expected, actual, "query {query:?}");
    }
}

#[test]
fn within_results_scope_only_keeps_the_parent_messages() {
    let fixture = Fixture::new();
    let parent = fixture
        .archive
        .build_view(
            &unsorted_spec("label:Finance"),
            &mut NoProgress,
            &CancelToken::new(),
        )
        .expect("parent view");
    let child = fixture
        .archive
        .build_view(
            &ViewSpec {
                within: Some(parent.id),
                ..unsorted_spec("budget")
            },
            &mut NoProgress,
            &CancelToken::new(),
        )
        .expect("child view");

    let rows = fixture.archive.rows(child.id, 0, 64).expect("rows");
    let sequences: Vec<u64> = rows.iter().map(|row| row.sequence).collect();
    // Messages 0 and 2 carry Finance; both mention budget.
    assert_eq!(sequences, vec![0, 2]);
}

#[test]
fn sorting_is_by_the_typed_value_not_its_display_text() {
    let fixture = Fixture::new();
    for (sort, expected_first) in [
        (SortKey::Date, 6u64),
        (SortKey::From, 0u64),
        (SortKey::Subject, 0u64),
    ] {
        let view = fixture
            .archive
            .build_view(
                &ViewSpec {
                    sort,
                    direction: Direction::Ascending,
                    ..ViewSpec::default()
                },
                &mut NoProgress,
                &CancelToken::new(),
            )
            .expect("view");
        let rows = fixture.archive.rows(view.id, 0, 1).expect("row");
        assert_eq!(rows[0].sequence, expected_first, "sort {sort:?}");
    }

    // Size is numeric: the page must be non-decreasing even though the
    // display strings would sort "1024" before "900".
    let view = fixture
        .archive
        .build_view(
            &ViewSpec {
                sort: SortKey::Size,
                direction: Direction::Ascending,
                ..ViewSpec::default()
            },
            &mut NoProgress,
            &CancelToken::new(),
        )
        .expect("size view");
    let rows = fixture.archive.rows(view.id, 0, 32).expect("size rows");
    for pair in rows.windows(2) {
        assert!(pair[0].size <= pair[1].size);
    }
}

#[test]
fn a_cancelled_search_leaves_the_previous_view_intact() {
    let fixture = Fixture::new();
    let first = fixture
        .archive
        .build_view(
            &unsorted_spec("label:Finance"),
            &mut NoProgress,
            &CancelToken::new(),
        )
        .expect("first");
    let cancel = CancelToken::new();
    cancel.cancel();
    let error = fixture
        .archive
        .build_view(&unsorted_spec("budget"), &mut NoProgress, &cancel)
        .expect_err("cancelled");
    assert!(error.is_cancelled());
    assert!(fixture.archive.view(first.id).expect("view").is_some());
    assert_eq!(
        fixture.archive.rows(first.id, 0, 64).expect("rows").len(),
        2
    );
}

#[test]
fn an_invalid_filter_is_reported_instead_of_widening_the_search() {
    let fixture = Fixture::new();
    let error = fixture
        .archive
        .build_view(
            &unsorted_spec("after:2024-13-45"),
            &mut NoProgress,
            &CancelToken::new(),
        )
        .expect_err("invalid query");
    assert!(matches!(error, mbox_archive::ArchiveError::Query(_)));
}

#[test]
fn two_archives_with_the_same_name_have_separate_caches() {
    let dir = tempfile::tempdir().expect("tempdir");
    let one = dir.path().join("one");
    let two = dir.path().join("two");
    std::fs::create_dir_all(&one).expect("one");
    std::fs::create_dir_all(&two).expect("two");
    let a = one.join("Inbox.mbox");
    let b = two.join("Inbox.mbox");
    std::fs::write(&a, "From a@b Thu Jan 01 00:00:00 2024\nSubject: A\n\n").expect("a");
    std::fs::write(&b, "From c@d Thu Jan 01 00:00:00 2024\nSubject: B\n\n").expect("b");

    let cache = dir.path().join("cache");
    let index_a = fixture_open(&a, &cache, 1);
    let index_b = fixture_open(&b, &cache, 2);
    assert_eq!(index_a.entry(0).expect("a").subject, "A");
    assert_eq!(index_b.entry(0).expect("b").subject, "B");
    assert_ne!(index_a.cache_path(), index_b.cache_path());
}

fn fixture_open(source: &Path, cache: &Path, id: u64) -> ArchiveIndex {
    ArchiveIndex::open(
        source,
        cache,
        ArchiveId::new(id),
        IndexOptions::default(),
        &mut NoProgress,
        &CancelToken::new(),
    )
    .expect("index")
}

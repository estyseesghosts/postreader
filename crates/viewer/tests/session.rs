//! Headless archive session: real worker lanes, real index, real pages.

use std::path::PathBuf;
use std::time::Duration;
use std::time::Instant;

use mbox_viewer::session::ArchiveSession;
use mbox_viewer::session::SessionUpdate;

const DEADLINE: Duration = Duration::from_secs(30);

struct Fixture {
    _dir: tempfile::TempDir,
    source: PathBuf,
    cache: PathBuf,
}

impl Fixture {
    fn new(name: &str, messages: usize) -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let source = dir.path().join(name);
        let mut data = String::new();
        for index in 0..messages {
            data.push_str(&format!(
                "From sender{index}@example.com Mon, 01 Jan 2024 09:00:00 +0000\n\
                 From: Sender {index} <sender{index}@example.com>\n\
                 Subject: Message {index}\n\
                 Date: Mon, 01 Jan 2024 09:0{index}:00 +0000\n\
                 Message-ID: <{index}@example.com>\n\
                 Content-Type: text/plain\n"
            ));
            if index == 0 {
                data.push_str("X-Gmail-Labels: Work,Important\n");
            }
            data.push_str("\nBody number {index}.\n\n");
        }
        std::fs::write(&source, data).expect("fixture");
        let cache = dir.path().join("cache");
        Self {
            _dir: dir,
            source,
            cache,
        }
    }

    fn session(&self) -> ArchiveSession {
        ArchiveSession::start(self.cache.clone()).expect("session")
    }
}

/// Pump until `accept` sees an update it wants. Panics with a useful message
/// when the deadline passes, so a stalled lane fails the test instead of
/// hanging it.
fn wait_for(
    session: &mut ArchiveSession,
    mut accept: impl FnMut(&SessionUpdate) -> bool,
) -> SessionUpdate {
    let deadline = Instant::now() + DEADLINE;
    while Instant::now() < deadline {
        for update in session.pump(64) {
            if accept(&update) {
                return update;
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("timed out waiting for a session update");
}

#[test]
fn opens_builds_the_default_view_and_reads_a_page() {
    let fixture = Fixture::new("inbox.mbox", 6);
    let mut session = fixture.session();
    session.open(&fixture.source).expect("open submitted");
    let opened = wait_for(&mut session, |update| {
        matches!(update, SessionUpdate::Opened(_))
    });
    let SessionUpdate::Opened(info) = opened else {
        unreachable!("guarded by wait_for");
    };
    assert_eq!(info.message_count, 6);
    assert!(session.is_ready());

    session.request_default_view().expect("view submitted");
    let built = wait_for(&mut session, |update| {
        matches!(update, SessionUpdate::ViewBuilt(_))
    });
    let SessionUpdate::ViewBuilt(view) = built else {
        unreachable!("guarded by wait_for");
    };
    assert_eq!(view.total, 6);
    assert!(session.view().is_some());

    session.request_page(0, 50).expect("page submitted");
    let page = wait_for(&mut session, |update| {
        matches!(update, SessionUpdate::Page { .. })
    });
    let SessionUpdate::Page {
        offset,
        total,
        rows,
        ..
    } = page
    else {
        unreachable!("guarded by wait_for");
    };
    assert_eq!(offset, 0);
    assert_eq!(total, 6);
    assert_eq!(rows.len(), 6);
    // Newest first is the default order.
    assert_eq!(rows[0].subject, "Message 5");
    assert_eq!(rows[5].subject, "Message 0");

    session.request_labels().expect("labels submitted");
    let labels = wait_for(&mut session, |update| {
        matches!(update, SessionUpdate::Labels(_))
    });
    let SessionUpdate::Labels(labels) = labels else {
        unreachable!("guarded by wait_for");
    };
    assert!(
        labels
            .iter()
            .any(|(name, count)| name == "Work" && *count == 1),
        "labels come from the index: {labels:?}"
    );

    session.close().expect("close submitted");
    wait_for(&mut session, |update| {
        matches!(update, SessionUpdate::Closed)
    });
    assert!(!session.is_ready());
}

#[test]
fn a_file_that_is_not_a_mailbox_reports_an_open_failure() {
    let fixture = Fixture::new("broken.mbox", 0);
    std::fs::write(&fixture.source, "not a mailbox\n").expect("write");
    let mut session = fixture.session();
    session.open(&fixture.source).expect("open submitted");
    let failed = wait_for(&mut session, |update| {
        matches!(update, SessionUpdate::OpenFailed(_))
    });
    let SessionUpdate::OpenFailed(message) = failed else {
        unreachable!("guarded by wait_for");
    };
    assert!(
        message.contains("MBOX"),
        "failure names the file type: {message}"
    );
    assert!(session.failure().is_some());
    assert!(!session.is_ready());
}

#[test]
fn reopening_replaces_the_generation_and_its_view() {
    let first = Fixture::new("first.mbox", 3);
    let second = Fixture::new("second.mbox", 5);
    let mut session = first.session();

    session.open(&first.source).expect("first open");
    wait_for(&mut session, |update| {
        matches!(update, SessionUpdate::Opened(_))
    });
    session.request_default_view().expect("first view");
    wait_for(&mut session, |update| {
        matches!(update, SessionUpdate::ViewBuilt(_))
    });
    assert_eq!(session.view().map(|view| view.total), Some(3));

    session.open(&second.source).expect("second open");
    let opened = wait_for(&mut session, |update| {
        matches!(update, SessionUpdate::Opened(_))
    });
    let SessionUpdate::Opened(info) = opened else {
        unreachable!("guarded by wait_for");
    };
    assert_eq!(info.message_count, 5);
    assert_eq!(
        session.archive().map(|archive| archive.source.as_path()),
        Some(second.source.as_path())
    );
    // The old view is gone until the new generation publishes one.
    assert!(session.view().is_none());
}

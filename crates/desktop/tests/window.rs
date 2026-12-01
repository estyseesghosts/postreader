//! Window wiring: opening a real archive, the first page, the reader and the
//! source list.

use std::path::PathBuf;
use std::time::Duration;
use std::time::Instant;

use gpui::App;
use gpui::TestAppContext;
use mbox_desktop::app::AppView;
use mbox_desktop::reader::ReaderMode;
use mbox_desktop::settings::Settings;
use mbox_viewer::session::ArchiveSession;

const DEADLINE: Duration = Duration::from_secs(30);

struct Fixture {
    dir: tempfile::TempDir,
    source: PathBuf,
}

impl Fixture {
    fn new(messages: usize) -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let source = dir.path().join("inbox.mbox");
        let mut data = String::new();
        for index in 0..messages {
            data.push_str(&format!(
                "From sender{index}@example.com Mon, 01 Jan 2024 09:00:00 +0000\n\
                 From: Sender {index} <sender{index}@example.com>\n\
                 To: Reader <reader@example.com>\n\
                 Subject: Message {index}\n\
                 Date: Mon, 01 Jan 2024 09:0{index}:00 +0000\n\
                 Message-ID: <{index}@example.com>\n\
                 Content-Type: text/plain\n\n\
                 Body number {index}.\n\n"
            ));
        }
        std::fs::write(&source, data).expect("fixture");
        Self { dir, source }
    }

    fn cache(&self) -> PathBuf {
        self.dir.path().join("cache")
    }

    fn settings(&self) -> Settings {
        Settings::load(self.dir.path().join("settings.json"))
    }
}

fn install_theme(app: &mut TestAppContext) {
    app.update(|cx| {
        silvestris::theme::install(
            silvestris::ThemePreference::explicit(silvestris::ThemeId::AQUA_LIGHT),
            cx,
        );
    });
}

#[test]
fn opening_an_archive_shows_the_first_page_of_the_table() {
    let fixture = Fixture::new(3);
    let mut app = TestAppContext::single();
    install_theme(&mut app);

    let source = fixture.source.clone();
    let cache = fixture.cache();
    let settings = fixture.settings();
    let (view, cx) = app.add_window_view(move |window, cx| {
        let session = ArchiveSession::start(cache).expect("worker lanes");
        AppView::new(window, session, settings, Some(source), cx)
    });
    cx.run_until_parked();
    cx.update(|window, _: &mut App| window.refresh());
    cx.run_until_parked();

    let deadline = Instant::now() + DEADLINE;
    let mut rendered = false;
    while Instant::now() < deadline {
        cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.drain_once(cx);
            });
        });
        cx.run_until_parked();
        if cx.debug_bounds("table-row-2").is_some() {
            rendered = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }

    assert!(
        rendered,
        "the newest message row was drawn after the first page arrived"
    );
    let count = cx.read(|cx| view.read(cx).message_count());
    assert_eq!(count, 3);
    let selected = cx.read(|cx| view.read(cx).selected_count());
    assert_eq!(selected, 0);
    assert!(
        cx.debug_bounds("table-row-0").is_some(),
        "the whole first page is laid out"
    );
}

#[test]
fn selecting_a_row_loads_its_body_in_the_reader() {
    let fixture = Fixture::new(3);
    let mut app = TestAppContext::single();
    install_theme(&mut app);

    let source = fixture.source.clone();
    let cache = fixture.cache();
    let settings = fixture.settings();
    let (view, cx) = app.add_window_view(move |window, cx| {
        let session = ArchiveSession::start(cache).expect("worker lanes");
        AppView::new(window, session, settings, Some(source), cx)
    });
    cx.run_until_parked();
    cx.update(|window, _: &mut App| window.refresh());
    cx.run_until_parked();

    // Wait for the first page, then select the newest message.
    let deadline = Instant::now() + DEADLINE;
    while Instant::now() < deadline {
        cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.drain_once(cx);
            });
        });
        cx.run_until_parked();
        if cx.debug_bounds("table-row-0").is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    view.update(cx, |view, cx| view.select_row(0, cx));
    cx.run_until_parked();

    let deadline = Instant::now() + DEADLINE;
    let mut loaded = false;
    while Instant::now() < deadline {
        cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.drain_once(cx);
            });
        });
        cx.run_until_parked();
        loaded = cx.read(|cx| {
            let reader = view.read(cx).reader().clone();
            reader.read(cx).preview().is_some()
        });
        if loaded {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(loaded, "the selected message's preview arrived");

    let (subject, body, mode, attachments) = cx.read(|cx| {
        let reader = view.read(cx).reader().clone();
        let reader = reader.read(cx);
        let preview = reader.preview().expect("preview");
        (
            preview.subject.clone(),
            preview.text().to_owned(),
            reader.mode(),
            preview.attachments.len(),
        )
    });
    assert_eq!(subject, "Message 2");
    assert!(
        body.contains("Body number 2"),
        "the decoded body is shown, got {body:?}"
    );
    assert_eq!(mode, ReaderMode::Plain);
    assert_eq!(attachments, 0);
    let selected = cx.read(|cx| view.read(cx).selected_count());
    assert_eq!(selected, 1, "the status line counts the selected row");
}

#[test]
fn searches_use_the_upstream_query_language_and_within_scope() {
    let fixture = Fixture::new(3);
    let mut app = TestAppContext::single();
    install_theme(&mut app);

    let source = fixture.source.clone();
    let cache = fixture.cache();
    let settings = fixture.settings();
    let (view, cx) = app.add_window_view(move |window, cx| {
        let session = ArchiveSession::start(cache).expect("worker lanes");
        AppView::new(window, session, settings, Some(source), cx)
    });
    cx.run_until_parked();
    cx.update(|window, _: &mut App| window.refresh());
    cx.run_until_parked();

    let wait_for =
        |view: &gpui::Entity<AppView>, cx: &mut gpui::VisualTestContext, expected: u64| -> bool {
            let deadline = Instant::now() + DEADLINE;
            while Instant::now() < deadline {
                cx.update(|_, cx| {
                    view.update(cx, |view, cx| {
                        view.drain_once(cx);
                    });
                });
                cx.run_until_parked();
                if cx.read(|cx| view.read(cx).message_count()) == expected {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            false
        };

    let deadline = Instant::now() + DEADLINE;
    let mut ready = false;
    while Instant::now() < deadline {
        cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.drain_once(cx);
            });
        });
        cx.run_until_parked();
        if cx.read(|cx| view.read(cx).message_count()) == 3 {
            ready = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(ready, "the archive opened before searching");

    // A metadata filter is answered from the index.
    view.update(cx, |view, cx| {
        view.run_search("subject:Message 1", false, cx);
    });
    let matched = wait_for(&view, cx, 1);
    let count = cx.read(|cx| view.read(cx).message_count());
    let committed = cx.read(|cx| view.read(cx).committed_query().to_string());
    let error = cx.read(|cx| view.read(cx).search_error().map(str::to_owned));
    assert!(
        matched,
        "subject filter matched one message; count={count} committed={committed:?} error={error:?}"
    );

    // A body term takes the bounded full-text path.
    view.update(cx, |view, cx| {
        view.run_search("body:\"Body number 2\"", false, cx);
    });
    assert!(wait_for(&view, cx, 1), "body filter matched one message");
    let committed = cx.read(|cx| view.read(cx).committed_query().to_string());
    assert_eq!(committed, "body:\"Body number 2\"");

    // Freeze the current results, then narrow inside them.
    view.update(cx, |view, cx| {
        view.run_search("subject:Message", false, cx);
    });
    assert!(wait_for(&view, cx, 3), "the broad search matched all three");
    view.update(cx, |view, cx| {
        view.run_search("body:\"Body number 2\"", true, cx);
    });
    assert!(
        wait_for(&view, cx, 1),
        "the within-results search kept only the match"
    );

    // An invalid filter is reported inline and never reaches the backend.
    view.update(cx, |view, cx| {
        view.run_search("after:2024-13-45", false, cx);
    });
    cx.run_until_parked();
    let error = cx.read(|cx| view.read(cx).search_error().map(str::to_owned));
    assert!(error.is_some(), "the invalid date is reported");
    let count = cx.read(|cx| view.read(cx).message_count());
    assert_eq!(count, 1, "the previous complete results stay");
}

#[test]
fn a_missing_path_leaves_the_window_empty() {
    let fixture = Fixture::new(0);
    let missing = fixture.dir.path().join("absent.mbox");
    let mut app = TestAppContext::single();
    install_theme(&mut app);

    let cache = fixture.cache();
    let settings = fixture.settings();
    let (view, cx) = app.add_window_view(move |window, cx| {
        let session = ArchiveSession::start(cache).expect("worker lanes");
        AppView::new(window, session, settings, Some(missing), cx)
    });
    cx.run_until_parked();
    cx.update(|window, _: &mut App| window.refresh());
    cx.run_until_parked();

    // The open is refused before the workers are asked; nothing is selected
    // and no row exists.
    let count = cx.read(|cx| view.read(cx).message_count());
    assert_eq!(count, 0);
    let selected = cx.read(|cx| view.read(cx).selected_count());
    assert_eq!(selected, 0);
    assert!(cx.debug_bounds("table-row-0").is_none());
}

//! Window wiring: opening a real archive, the first page, the reader and the
//! source list.

use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::time::Duration;
use std::time::Instant;

use gpui::px;
use gpui::App;
use gpui::Modifiers;
use gpui::TestAppContext;
use mbox_archive::ExportFormat;
use mbox_archive::ExportOptions;
use mbox_archive::ExportScope;
use mbox_desktop::app::AppView;
use mbox_desktop::app::ExportKind;
use mbox_desktop::app::RowGrouping;
use mbox_desktop::app::SearchScope;
use mbox_desktop::reader::ReaderMode;
use mbox_desktop::settings::DirectionPreference;
use mbox_desktop::settings::LayoutMode;
use mbox_desktop::settings::NamingPreference;
use mbox_desktop::settings::Settings;
use mbox_desktop::settings::SortPreference;
use mbox_viewer::session::ArchiveSession;
use silvestris::core::scale_preferences::ScalePercent;
use silvestris::core::scale_preferences::ScalePreferences;
use silvestris::scaling;
use silvestris::ActiveTheme;
use silvestris::Appearance;
use silvestris::ThemeFamily;
use silvestris::ThemePreference;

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

/// Several gpui test contexts in one process contend for the test platform and
/// the archive worker lanes; running them at once makes timing assertions
/// flaky. These window tests take turns; the archive tests still run in
/// parallel in their own binaries.
static WINDOW_TEST_LOCK: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    WINDOW_TEST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn install_theme(app: &mut TestAppContext) {
    app.update(|cx| {
        silvestris::theme::install(
            silvestris::ThemePreference::explicit(silvestris::ThemeId::AQUA_LIGHT),
            cx,
        );
    });
}

fn wait_for_rows(
    view: &gpui::Entity<AppView>,
    cx: &mut gpui::VisualTestContext,
    expected: u64,
) -> bool {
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
}

fn wait_for_row(
    view: &gpui::Entity<AppView>,
    cx: &mut gpui::VisualTestContext,
    id: &'static str,
) -> bool {
    let deadline = Instant::now() + DEADLINE;
    while Instant::now() < deadline {
        cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.drain_once(cx);
            });
        });
        // Row bounds only exist after a frame; keep drawing while the page or
        // the replacement view is still arriving.
        draw(cx);
        if cx.debug_bounds(id).is_some() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

fn wait_for_preview(view: &gpui::Entity<AppView>, cx: &mut gpui::VisualTestContext) -> bool {
    let deadline = Instant::now() + DEADLINE;
    while Instant::now() < deadline {
        cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.drain_once(cx);
            });
        });
        cx.run_until_parked();
        if cx.read(|cx| {
            let reader = view.read(cx).reader().clone();
            reader.read(cx).preview().is_some()
        }) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

fn draw(cx: &mut gpui::VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    cx.run_until_parked();
}

#[test]
fn opening_an_archive_shows_the_first_page_of_the_table() {
    let _guard = serial();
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
    let _guard = serial();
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
    let _guard = serial();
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
        view.run_search("subject:Message 1", SearchScope::All, cx);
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
        view.run_search("body:\"Body number 2\"", SearchScope::All, cx);
    });
    assert!(wait_for(&view, cx, 1), "body filter matched one message");
    let committed = cx.read(|cx| view.read(cx).committed_query().to_string());
    assert_eq!(committed, "body:\"Body number 2\"");

    // Freeze the current results, then narrow inside them.
    view.update(cx, |view, cx| {
        view.run_search("subject:Message", SearchScope::All, cx);
    });
    assert!(wait_for(&view, cx, 3), "the broad search matched all three");
    view.update(cx, |view, cx| {
        view.run_search("body:\"Body number 2\"", SearchScope::WithinResults, cx);
    });
    assert!(
        wait_for(&view, cx, 1),
        "the within-results search kept only the match"
    );

    // An invalid filter is reported inline and never reaches the backend.
    view.update(cx, |view, cx| {
        view.run_search("after:2024-13-45", SearchScope::All, cx);
    });
    cx.run_until_parked();
    let error = cx.read(|cx| view.read(cx).search_error().map(str::to_owned));
    assert!(error.is_some(), "the invalid date is reported");
    let count = cx.read(|cx| view.read(cx).message_count());
    assert_eq!(count, 1, "the previous complete results stay");
}

#[test]
fn marks_bookmarks_and_threading_are_window_state() {
    let _guard = serial();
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

    assert!(wait_for_rows(&view, cx, 3), "the archive opened");
    assert!(
        wait_for_row(&view, cx, "table-row-2"),
        "the first page arrived"
    );

    // Mark the newest message and narrow the list to marks.
    view.update(cx, |view, cx| {
        view.select_row(0, cx);
        view.toggle_mark(cx);
    });
    assert_eq!(cx.read(|cx| view.read(cx).mark_count()), 1);
    view.update(cx, |view, cx| view.view_marks(cx));
    assert!(wait_for_rows(&view, cx, 1), "the marks view holds one row");
    assert!(
        wait_for_row(&view, cx, "table-row-2"),
        "the marks page arrived"
    );

    // Unmarking the row empties the marks view.
    view.update(cx, |view, cx| {
        view.select_row(0, cx);
        view.toggle_mark(cx);
    });
    assert_eq!(cx.read(|cx| view.read(cx).mark_count()), 0);
    assert!(wait_for_rows(&view, cx, 0), "the marks view is empty");

    // Leave the marks view, bookmark the newest message and reopen it.
    view.update(cx, |view, cx| view.view_marks(cx));
    assert!(wait_for_rows(&view, cx, 3), "the marks view closed");
    assert!(wait_for_row(&view, cx, "table-row-2"), "all rows are back");
    view.update(cx, |view, cx| {
        view.select_row(0, cx);
        view.toggle_bookmark(cx);
    });
    assert_eq!(cx.read(|cx| view.read(cx).bookmark_count()), 1);
    view.update(cx, |view, cx| view.view_bookmarks(cx));
    assert!(
        wait_for_rows(&view, cx, 1),
        "the bookmarks view holds one row"
    );

    // Bookmarks are in the settings document, not the archive.
    let reloaded = Settings::load(fixture.dir.path().join("settings.json"));
    assert_eq!(reloaded.bookmarks(&fixture.source).len(), 1);

    // Threading is a persisted list preference.
    view.update(cx, |view, cx| view.view_bookmarks(cx));
    assert!(wait_for_rows(&view, cx, 3), "the bookmarks view closed");
    view.update(cx, |view, cx| view.set_threaded(RowGrouping::Threaded, cx));
    assert!(cx.read(|cx| view.read(cx).is_threaded()));
    assert!(wait_for_rows(&view, cx, 3), "threading keeps the row count");
    view.update(cx, |view, cx| view.set_threaded(RowGrouping::Flat, cx));
    assert!(wait_for_rows(&view, cx, 3), "flat view restored");
}

#[test]
fn exporting_through_the_window_writes_the_chosen_format() {
    let _guard = serial();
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
    assert!(wait_for_rows(&view, cx, 3), "the archive opened");
    // The row count arrives with the first page, but the export scope needs
    // the published view. Keep draining until the list is actually drawn.
    assert!(
        wait_for_row(&view, cx, "table-row-0"),
        "the view was published"
    );

    let destination = fixture.dir.path().join("messages.csv");
    view.update(cx, |view, cx| {
        view.start_export(
            ExportScope::All,
            ExportOptions {
                format: ExportFormat::Csv,
                ..ExportOptions::default()
            },
            destination.clone(),
            cx,
        )
        .expect("export started");
    });

    let deadline = Instant::now() + DEADLINE;
    let mut written = false;
    while Instant::now() < deadline {
        cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.drain_once(cx);
            });
        });
        cx.run_until_parked();
        if std::fs::metadata(&destination).is_ok_and(|meta| meta.len() > 0) {
            written = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(written, "the CSV export produced a file");
    let csv = std::fs::read_to_string(&destination).expect("csv");
    assert!(csv.lines().count() >= 4, "one header and three messages");

    // The Export sheet renders a frozen description and a run button. The
    // sheet is registered immediately but its content is laid out on a later
    // frame, so keep drawing until the run button has bounds.
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.open_export(ExportKind::Results, window, cx);
        });
    });
    let deadline = Instant::now() + DEADLINE;
    let mut on_screen = false;
    while Instant::now() < deadline {
        draw(cx);
        if cx.debug_bounds("export-run").is_some() {
            on_screen = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let status = cx.read(|cx| view.read(cx).status().to_owned());
    assert!(
        on_screen,
        "the export sheet is on screen (status: {status})"
    );
}

#[test]
fn a_missing_path_leaves_the_window_empty() {
    let _guard = serial();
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

#[test]
fn archive_information_opens_with_saved_statistics_actions() {
    let _guard = serial();
    let fixture = Fixture::new(2);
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
    assert!(wait_for_rows(&view, cx, 2), "the archive opened");

    cx.update(|window, cx| {
        view.update(cx, |view, cx| view.show_information(window, cx));
    });
    let deadline = Instant::now() + DEADLINE;
    while Instant::now() < deadline {
        cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.drain_once(cx);
            });
        });
        cx.run_until_parked();
        if cx.read(|cx| view.read(cx).has_information()) {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        cx.read(|cx| view.read(cx).has_information()),
        "statistics arrived; status={:?} error={:?}",
        cx.read(|cx| view.read(cx).status().to_string()),
        cx.read(|cx| view.read(cx).last_error().map(str::to_owned)),
    );
    assert!(
        wait_for_row(&view, cx, "details-close"),
        "the information sheet opened"
    );
    assert!(cx.debug_bounds("details-json").is_some());
    assert!(cx.debug_bounds("details-csv").is_some());
}

#[test]
fn merge_and_preferences_sheets_render() {
    let _guard = serial();
    let fixture = Fixture::new(1);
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
    assert!(wait_for_rows(&view, cx, 1), "the archive opened");

    cx.update(|window, cx| {
        view.update(cx, |view, cx| view.merge_mailboxes(window, cx));
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("merge-run").is_some(), "the merge sheet");
    assert!(cx.debug_bounds("merge-dedup").is_some());

    // A second sheet waits for the first; the preferences view itself can be
    // checked by opening it in a fresh window.
    let fixture = Fixture::new(0);
    let mut app = TestAppContext::single();
    install_theme(&mut app);
    let cache = fixture.cache();
    let settings = fixture.settings();
    let (view, cx) = app.add_window_view(move |window, cx| {
        let session = ArchiveSession::start(cache).expect("worker lanes");
        AppView::new(window, session, settings, None, cx)
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        view.update(cx, |view, cx| view.open_preferences(window, cx));
    });
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("pref-save").is_some(),
        "the preferences sheet"
    );
    assert!(cx.debug_bounds("pref-cache").is_some());
}

#[test]
fn the_action_menu_opens_without_an_archive() {
    let _guard = serial();
    let fixture = Fixture::new(0);
    let mut app = TestAppContext::single();
    install_theme(&mut app);
    let cache = fixture.cache();
    let settings = fixture.settings();
    let (view, cx) = app.add_window_view(move |window, cx| {
        let session = ArchiveSession::start(cache).expect("worker lanes");
        AppView::new(window, session, settings, None, cx)
    });
    cx.run_until_parked();
    draw(cx);

    let button = cx
        .debug_bounds("toolbar-action")
        .expect("the action control is in the toolbar");
    cx.simulate_click(button.center(), Modifiers::default());
    draw(cx);
    assert!(
        cx.debug_bounds("menu-panel-0").is_some(),
        "the action pop-down opened"
    );
    assert!(
        cx.debug_bounds("table-row-0").is_none(),
        "no menu strip replaces the window content"
    );
    cx.simulate_keystrokes("escape");
    draw(cx);
    assert!(
        cx.debug_bounds("menu-panel-0").is_none(),
        "Escape dismisses the action menu"
    );
    let _ = view;
}

#[test]
fn theme_commands_apply_immediately_and_persist() {
    let _guard = serial();
    let fixture = Fixture::new(3);
    let mut app = TestAppContext::single();
    install_theme(&mut app);
    let original = std::fs::read(&fixture.source).expect("source bytes");
    let source = fixture.source.clone();
    let cache = fixture.cache();
    let settings = fixture.settings();
    let settings_path = fixture.dir.path().join("settings.json");
    let (view, cx) = app.add_window_view(move |window, cx| {
        let session = ArchiveSession::start(cache).expect("worker lanes");
        AppView::new(window, session, settings, Some(source), cx)
    });
    cx.run_until_parked();
    cx.update(|window, _: &mut App| window.refresh());
    cx.run_until_parked();
    assert!(wait_for_rows(&view, cx, 3), "the archive opened");
    assert!(
        wait_for_row(&view, cx, "table-row-0"),
        "the first page is laid out"
    );

    // Select a message and load its preview; a family and appearance switch
    // must leave both the message and its place in the window alone.
    view.update(cx, |view, cx| view.select_row(0, cx));
    assert!(wait_for_preview(&view, cx), "the selected preview arrived");

    view.update(cx, |view, cx| {
        view.set_theme_family(ThemeFamily::Geist, cx);
        view.set_appearance(Some(Appearance::Dark), cx);
    });
    draw(cx);
    assert!(
        cx.read(|cx| {
            let reader = view.read(cx).reader().clone();
            reader.read(cx).preview().is_some()
        }),
        "the selected preview survived the switch"
    );
    assert_eq!(
        cx.read(|cx| cx.theme().id.family),
        ThemeFamily::Geist,
        "the family changed in this window without reopening it"
    );
    assert_eq!(
        cx.read(|cx| cx.theme().id.appearance),
        Appearance::Dark,
        "the appearance changed immediately"
    );
    let saved = Settings::load(&settings_path);
    assert_eq!(
        saved.value().theme,
        ThemePreference {
            family: ThemeFamily::Geist,
            appearance: Some(Appearance::Dark),
        }
    );

    // Narrow the results, select within them, and switch again while both a
    // search and a preview are live.
    view.update(cx, |view, cx| {
        view.run_search("subject:Message 1", SearchScope::All, cx)
    });
    assert!(wait_for_rows(&view, cx, 1), "the search narrowed the view");
    assert!(
        wait_for_row(&view, cx, "table-row-1"),
        "the narrowed page is laid out"
    );
    view.update(cx, |view, cx| view.select_row(0, cx));
    assert!(wait_for_preview(&view, cx), "the narrowed preview arrived");

    // A preferences sheet opened before the theme changed must not restore an
    // old draft when it saves its unrelated fields.
    cx.update(|window, cx| {
        view.update(cx, |view, cx| view.open_preferences(window, cx));
    });
    draw(cx);
    view.update(cx, |view, cx| {
        view.set_theme_family(ThemeFamily::Aqua, cx);
        view.set_appearance(Some(Appearance::Light), cx);
    });
    draw(cx);
    assert_eq!(
        cx.read(|cx| view.read(cx).message_count()),
        1,
        "the published search result survived the second switch"
    );
    assert!(
        cx.read(|cx| {
            let reader = view.read(cx).reader().clone();
            reader.read(cx).preview().is_some()
        }),
        "the selected preview survived the second switch"
    );
    let saved = Settings::load(&settings_path);
    assert_eq!(saved.value().theme.family, ThemeFamily::Aqua);
    assert_eq!(saved.value().theme.appearance, Some(Appearance::Light));
    assert_eq!(
        std::fs::read(&fixture.source).expect("source bytes"),
        original,
        "browsing, searching and switching themes left the source untouched"
    );
}

#[test]
fn typing_a_query_and_pressing_return_runs_it() {
    let _guard = serial();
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
    draw(cx);
    assert!(wait_for_rows(&view, cx, 3), "the archive opened");

    cx.update(|window, cx| {
        view.update(cx, |view, cx| view.focus_search(window, cx));
    });
    draw(cx);
    cx.simulate_input("subject:Message 1");
    draw(cx);
    cx.update(|window, cx| {
        window.dispatch_action(Box::new(silvestris::controls::text_field::Submit), cx);
    });
    let typed = cx.read(|cx| view.read(cx).search_text(cx));
    assert_eq!(typed, "subject:Message 1", "the field received the typing");
    assert!(wait_for_rows(&view, cx, 1), "Return submitted the field");
    let committed = cx.read(|cx| view.read(cx).committed_query().to_string());
    assert_eq!(committed, "subject:Message 1");

    assert!(wait_for_row(&view, cx, "search-clear"), "the Clear button");
    let clear = cx.debug_bounds("search-clear").expect("clear button");
    cx.simulate_click(clear.center(), Modifiers::default());
    assert!(
        wait_for_rows(&view, cx, 3),
        "Clear restored the baseline scope"
    );
}

#[test]
fn the_search_button_runs_after_the_field_loses_focus() {
    let _guard = serial();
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
    draw(cx);
    assert!(wait_for_rows(&view, cx, 3), "the archive opened");

    cx.update(|window, cx| {
        view.update(cx, |view, cx| view.focus_search(window, cx));
    });
    draw(cx);
    cx.simulate_input("subject:Message 1");
    draw(cx);
    cx.update(|window, cx| window.blur(cx));
    draw(cx);
    let run = cx.debug_bounds("search-run").expect("Search button");
    cx.simulate_click(run.center(), Modifiers::default());
    assert!(
        wait_for_rows(&view, cx, 1),
        "the button works without field focus"
    );
}

#[test]
fn clearing_while_a_search_is_pending_restores_the_baseline() {
    let _guard = serial();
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
    assert!(wait_for_rows(&view, cx, 3), "the archive opened");

    // Submit a body search and clear the field before the worker publishes.
    view.update(cx, |view, cx| {
        view.run_search("body:\"Body number 2\"", SearchScope::All, cx);
        view.clear_search(cx);
    });
    assert!(
        wait_for_rows(&view, cx, 3),
        "Clear restored the baseline scope"
    );
    let committed = cx.read(|cx| view.read(cx).committed_query().to_string());
    assert_eq!(committed, "", "the cleared query is the committed scope");
    let text = cx.read(|cx| view.read(cx).search_text(cx));
    assert_eq!(text, "", "the search field is empty");
    let error = cx.read(|cx| view.read(cx).search_error().map(str::to_owned));
    assert!(error.is_none(), "clear leaves no inline error: {error:?}");
}

/// `debug_bounds` wants a `&'static str`, but menu rows and controls are only
/// known by index at run time. Tests are short-lived, so leaking the handful of
/// selector strings they probe is bounded by the process.
fn selector(id: String) -> &'static str {
    Box::leak(id.into_boxed_str())
}

fn click(cx: &mut gpui::VisualTestContext, id: &'static str) {
    let bounds = cx
        .debug_bounds(id)
        .unwrap_or_else(|| panic!("{id} is on screen"));
    cx.simulate_click(bounds.center(), Modifiers::default());
    draw(cx);
}

/// Scroll the Preferences body so `id` lies inside it before a click. A
/// no-op when the control is already visible.
fn scroll_preferences_to(cx: &mut gpui::VisualTestContext, id: &'static str) {
    let scroller = cx
        .debug_bounds("pref-scroll")
        .expect("the Preferences body is laid out");
    let target = cx
        .debug_bounds(id)
        .unwrap_or_else(|| panic!("{id} is in the sheet"));
    let visible_top = scroller.origin.y;
    let visible_bottom = scroller.origin.y + scroller.size.height;
    if target.origin.y >= visible_top && target.origin.y + target.size.height <= visible_bottom {
        return;
    }
    let position = gpui::point(
        scroller.origin.x + gpui::px(4.),
        scroller.origin.y + gpui::px(4.),
    );
    // A negative vertical delta reveals content below the viewport.
    cx.simulate_event(gpui::ScrollEvent {
        position,
        delta: gpui::ScrollDelta::Pixels(gpui::point(
            gpui::px(0.),
            scroller.center().y - target.center().y,
        )),
        ..Default::default()
    });
    draw(cx);
}

/// Every Action menu row index that is currently laid out, in menu order.
fn menu_rows(cx: &mut gpui::VisualTestContext) -> Vec<usize> {
    (0..64)
        .filter(|index| {
            cx.debug_bounds(selector(format!("menu-item-0-{index}")))
                .is_some()
        })
        .collect()
}

/// The first row carrying a check mark: in the Action menu that is Show
/// Sidebar, the first toggle after the file and export entries.
fn first_marked_menu_row(cx: &mut gpui::VisualTestContext) -> usize {
    (0..64)
        .find(|index| {
            cx.debug_bounds(selector(format!("menu-mark-0-{index}")))
                .is_some()
        })
        .expect("the Action menu has a marked toggle row")
}

/// Sheets emerge with a short slide animation, and headless time only moves
/// when the test advances it. Settle a sheet before clicking its controls.
fn settle(cx: &mut gpui::VisualTestContext, executor: &gpui::BackgroundExecutor) {
    executor.advance_clock(Duration::from_millis(300));
    draw(cx);
}

fn open_preferences(
    view: &gpui::Entity<AppView>,
    cx: &mut gpui::VisualTestContext,
    executor: &gpui::BackgroundExecutor,
) {
    cx.update(|window, cx| {
        view.update(cx, |view, cx| view.open_preferences(window, cx));
    });
    settle(cx, executor);
}

#[test]
fn clicking_an_action_menu_row_runs_its_command() {
    let _guard = serial();
    let fixture = Fixture::new(2);
    let mut app = TestAppContext::single();
    install_theme(&mut app);
    let source = fixture.source.clone();
    let cache = fixture.cache();
    let settings = fixture.settings();
    let settings_path = fixture.dir.path().join("settings.json");
    let (view, cx) = app.add_window_view(move |window, cx| {
        let session = ArchiveSession::start(cache).expect("worker lanes");
        AppView::new(window, session, settings, Some(source), cx)
    });
    cx.run_until_parked();
    cx.update(|window, _: &mut App| window.refresh());
    cx.run_until_parked();
    assert!(wait_for_rows(&view, cx, 2), "the archive opened");
    assert!(
        wait_for_row(&view, cx, "table-row-0"),
        "the first page is laid out"
    );

    let before = Settings::load(&settings_path).value().sidebar.expanded;
    click(cx, "toolbar-action");
    assert!(
        cx.debug_bounds("menu-panel-0").is_some(),
        "the Action menu opened"
    );
    let row = first_marked_menu_row(cx);
    click(cx, selector(format!("menu-item-0-{row}")));

    let after = Settings::load(&settings_path).value().sidebar.expanded;
    assert_ne!(
        after, before,
        "clicking the Show Sidebar row toggled the setting (row {row})"
    );
    assert!(
        cx.debug_bounds("menu-panel-0").is_none(),
        "the chosen row dismissed the menu"
    );
}

#[test]
fn every_preferences_control_accepts_a_click() {
    let _guard = serial();
    let fixture = Fixture::new(1);
    let mut app = TestAppContext::single();
    install_theme(&mut app);
    let source = fixture.source.clone();
    let cache = fixture.cache();
    let settings = fixture.settings();
    let settings_path = fixture.dir.path().join("settings.json");
    let executor = app.executor();
    let (view, cx) = app.add_window_view(move |window, cx| {
        let session = ArchiveSession::start(cache).expect("worker lanes");
        AppView::new(window, session, settings, Some(source), cx)
    });
    cx.run_until_parked();
    cx.update(|window, _: &mut App| window.refresh());
    cx.run_until_parked();
    assert!(wait_for_rows(&view, cx, 1), "the archive opened");

    // The first sheet is opened the way a person opens it: the Action menu
    // ends with Preferences, About, Help (About is installed by the standard
    // menus), so Preferences is the third row from the end.
    click(cx, "toolbar-action");
    let rows = menu_rows(cx);
    let preferences = rows
        .get(rows.len().saturating_sub(3))
        .copied()
        .expect("the Action menu ends with Preferences, About and Help");
    click(cx, selector(format!("menu-item-0-{preferences}")));
    settle(cx, &executor);
    assert!(
        cx.debug_bounds("pref-save").is_some(),
        "the Preferences menu row opened the sheet (rows: {rows:?}, clicked: {preferences})"
    );

    // Every block below changes one control, saves, and reads the change back
    // from the settings document; a control that swallows the click leaves the
    // saved value at its default.
    click(cx, "pref-layout-bezel-1");
    click(cx, "pref-save");
    settle(cx, &executor);
    assert!(
        cx.debug_bounds("pref-save").is_none(),
        "Save closed the sheet"
    );
    assert_eq!(
        Settings::load(&settings_path).value().layout,
        LayoutMode::Vertical,
        "the layout radio accepted the click"
    );

    open_preferences(&view, cx, &executor);
    click(cx, "pref-sort-bezel-2");
    click(cx, "pref-save");
    settle(cx, &executor);
    assert_eq!(
        Settings::load(&settings_path).value().default_sort,
        SortPreference::Subject,
        "the sort radio accepted the click"
    );

    open_preferences(&view, cx, &executor);
    click(cx, "pref-direction-bezel-1");
    click(cx, "pref-save");
    settle(cx, &executor);
    assert_eq!(
        Settings::load(&settings_path).value().default_direction,
        DirectionPreference::Ascending,
        "the direction radio accepted the click"
    );

    open_preferences(&view, cx, &executor);
    scroll_preferences_to(cx, "pref-naming-bezel-1");
    click(cx, "pref-naming-bezel-1");
    click(cx, "pref-save");
    settle(cx, &executor);
    assert_eq!(
        Settings::load(&settings_path).value().export_naming,
        NamingPreference::Sequence,
        "the naming radio accepted the click"
    );

    open_preferences(&view, cx, &executor);
    scroll_preferences_to(cx, "pref-sidebar");
    click(cx, "pref-sidebar");
    click(cx, "pref-save");
    settle(cx, &executor);
    assert!(
        !Settings::load(&settings_path).value().sidebar.expanded,
        "the sidebar checkbox accepted the click"
    );

    // Opening the archive left one recent entry; Clear Recent must remove it.
    assert!(
        !Settings::load(&settings_path).value().recent.is_empty(),
        "the opened archive is a recent entry"
    );
    open_preferences(&view, cx, &executor);
    scroll_preferences_to(cx, "pref-recent-clear");
    click(cx, "pref-recent-clear");
    click(cx, "pref-save");
    settle(cx, &executor);
    assert!(
        Settings::load(&settings_path).value().recent.is_empty(),
        "Clear Recent accepted the click"
    );

    // Cancel closes the sheet without writing.
    open_preferences(&view, cx, &executor);
    click(cx, "pref-cancel");
    settle(cx, &executor);
    assert!(
        cx.debug_bounds("pref-save").is_none(),
        "Cancel closed the sheet"
    );

    // Change... opens the file panel as its own window. Keep it last: this
    // test context can observe the new window but cannot drive it.
    open_preferences(&view, cx, &executor);
    let windows_before = cx.read(|app| app.windows().len());
    click(cx, "pref-cache");
    settle(cx, &executor);
    assert_eq!(
        cx.read(|app| app.windows().len()),
        windows_before + 1,
        "the cache button opened the file panel window"
    );
}

#[test]
fn the_preferences_sheet_offers_scale_controls() {
    let _guard = serial();
    let fixture = Fixture::new(1);
    let mut app = TestAppContext::single();
    install_theme(&mut app);
    let source = fixture.source.clone();
    let cache = fixture.cache();
    let settings = fixture.settings();
    let settings_path = fixture.dir.path().join("settings.json");
    let executor = app.executor();
    let (view, cx) = app.add_window_view(move |window, cx| {
        let session = ArchiveSession::start(cache).expect("worker lanes");
        AppView::new(window, session, settings, Some(source), cx)
    });
    cx.run_until_parked();
    cx.update(|window, _: &mut App| window.refresh());
    cx.run_until_parked();
    assert!(wait_for_rows(&view, cx, 1), "the archive opened");

    open_preferences(&view, cx, &executor);
    for id in [
        "scale-interface-percent",
        "scale-text-percent",
        "setting-switch-scale-follow-interface",
        "scale-reset-all",
    ] {
        assert!(cx.debug_bounds(id).is_some(), "{id} is in the sheet");
    }

    scroll_preferences_to(cx, "scale-interface-percent");
    let field = cx
        .debug_bounds("scale-interface-percent")
        .expect("the interface field is laid out");
    // The stepper sits at the right end of the row; its upper half increases.
    cx.simulate_click(
        gpui::point(
            field.origin.x + field.size.width - gpui::px(6.),
            field.origin.y + gpui::px(4.),
        ),
        Modifiers::default(),
    );
    draw(cx);

    click(cx, "pref-save");
    settle(cx, &executor);
    let saved = Settings::load(&settings_path).value().scale;
    assert_eq!(
        saved.ui_percent().get(),
        105,
        "the interface stepper persisted a 5% step"
    );
}

#[test]
fn preferences_controls_stay_usable_at_one_hundred_fifty_percent() {
    let _guard = serial();
    let fixture = Fixture::new(1);
    let mut app = TestAppContext::single();
    install_theme(&mut app);
    let source = fixture.source.clone();
    let cache = fixture.cache();
    let settings = fixture.settings();
    let executor = app.executor();
    let (view, cx) = app.add_window_view(move |window, cx| {
        let session = ArchiveSession::start(cache).expect("worker lanes");
        AppView::new(window, session, settings, Some(source), cx)
    });
    cx.run_until_parked();
    cx.update(|window, _: &mut App| window.refresh());
    cx.run_until_parked();
    assert!(wait_for_rows(&view, cx, 1), "the archive opened");

    // Apply the scale the way the window does after loading settings.
    cx.update(|_, cx| {
        let preferences = ScalePreferences::default()
            .with_ui_percent(ScalePercent::try_from(150).expect("supported percentage"));
        assert!(scaling::set_preferences(preferences, cx));
    });

    open_preferences(&view, cx, &executor);
    for id in [
        "pref-layout-bezel-0",
        "pref-save",
        "pref-cache",
        "scale-interface-percent",
        "scale-text-percent",
        "setting-switch-scale-follow-interface",
        "scale-reset-all",
    ] {
        assert!(
            cx.debug_bounds(id).is_some(),
            "{id} still has bounds at 150%"
        );
    }

    // Controls inside the scaled body still accept a click once scrolled to.
    scroll_preferences_to(cx, "setting-switch-scale-follow-interface");
    click(cx, "setting-switch-scale-follow-interface");
    click(cx, "pref-cancel");
    settle(cx, &executor);
    assert!(
        cx.debug_bounds("pref-save").is_none(),
        "Cancel closed the sheet"
    );
    cx.update(|_, cx| {
        assert_eq!(
            scaling::preferences(cx).ui_percent().get(),
            100,
            "Cancel restores the scale the sheet opened with"
        );
    });
}

#[test]
fn the_toolbar_uses_textured_pictorial_buttons() {
    // The four toolbar controls are pictorial Silvestris toolbar items. Their
    // painted artwork and bezel are not readable from the element tree, so
    // what this test asserts is that all four are laid out as one same-height
    // control band and that the stateful ones respond to a real click.
    let _guard = serial();
    let fixture = Fixture::new(2);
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
    assert!(wait_for_rows(&view, cx, 2), "the archive opened");
    assert!(
        wait_for_row(&view, cx, "table-row-0"),
        "the first page is laid out"
    );

    let controls = [
        "toolbar-open",
        "toolbar-threaded",
        "toolbar-mark",
        "toolbar-bookmark",
    ];
    let mut heights = Vec::new();
    for id in controls {
        let bounds = cx
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("{id} is in the toolbar"));
        assert!(
            bounds.size.width > px(0.) && bounds.size.height > px(0.),
            "{id} has a real hitbox"
        );
        heights.push(bounds.size.height);
    }
    assert!(
        heights.windows(2).all(|pair| pair[0] == pair[1]),
        "the toolbar controls share one control height: {heights:?}"
    );

    let threaded = cx.read(|cx| view.read(cx).is_threaded());
    click(cx, "toolbar-threaded");
    assert_ne!(
        cx.read(|cx| view.read(cx).is_threaded()),
        threaded,
        "the Threaded button accepted the click"
    );
    assert!(wait_for_rows(&view, cx, 2), "threading keeps both rows");
    assert!(
        wait_for_row(&view, cx, "table-row-0"),
        "the threaded page is laid out"
    );

    view.update(cx, |view, cx| view.select_row(0, cx));
    draw(cx);
    assert_eq!(
        cx.read(|cx| view.read(cx).selected_count()),
        1,
        "one row is selected before Mark is pressed"
    );
    click(cx, "toolbar-mark");
    assert_eq!(
        cx.read(|cx| view.read(cx).mark_count()),
        1,
        "the Mark button accepted the click"
    );

    // Open presents the file panel as its own window, which this test context
    // cannot address; the observable response is the new window itself.
    let windows_before = cx.read(|app| app.windows().len());
    click(cx, "toolbar-open");
    let windows_after = cx.read(|app| app.windows().len());
    assert_eq!(
        windows_after,
        windows_before + 1,
        "the Open button opened the file panel window"
    );
}

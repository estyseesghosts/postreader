//! Window wiring: opening a real archive, the first page and the source list.

use std::path::PathBuf;
use std::time::Duration;
use std::time::Instant;

use gpui::App;
use gpui::TestAppContext;
use mbox_desktop::app::AppView;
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

#[test]
fn opening_an_archive_shows_the_first_page_of_the_table() {
    let fixture = Fixture::new(3);
    let mut app = TestAppContext::single();
    app.update(|cx| {
        silvestris::theme::install(
            silvestris::ThemePreference::explicit(silvestris::ThemeId::AQUA_LIGHT),
            cx,
        )
    });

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
fn a_missing_path_leaves_the_window_empty() {
    let fixture = Fixture::new(0);
    let missing = fixture.dir.path().join("absent.mbox");
    let mut app = TestAppContext::single();
    app.update(|cx| {
        silvestris::theme::install(
            silvestris::ThemePreference::explicit(silvestris::ThemeId::AQUA_LIGHT),
            cx,
        )
    });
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

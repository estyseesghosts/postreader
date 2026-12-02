//! End-to-end tests for the worker service: real lanes, real index, real
//! bounded channels.

use std::path::PathBuf;
use std::time::Duration;
use std::time::Instant;

use mbox_archive::ArchiveService;
use mbox_archive::ExportNaming;
use mbox_archive::ExportOptions;
use mbox_archive::ExportScope;
use mbox_archive::IndexOptions;
use mbox_archive::Lifecycle;
use mbox_archive::RequestTag;
use mbox_archive::ServiceEvent;
use mbox_archive::SessionState;
use mbox_archive::Submit;
use mbox_archive::ViewSpec;

struct Fixture {
    _dir: tempfile::TempDir,
    source: PathBuf,
    cache: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let source = dir.path().join("inbox.mbox");
        let mut data = String::new();
        for index in 0..6 {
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
        let cache = dir.path().join("cache");
        Self {
            _dir: dir,
            source,
            cache,
        }
    }

    /// One message with one text attachment, for the attachment commands.
    fn with_attachment() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let source = dir.path().join("attached.mbox");
        let data = "From sender@example.com Mon, 01 Jan 2024 09:00:00 +0000\n\
                    From: Sender <sender@example.com>\n\
                    Subject: With attachment\n\
                    Date: Mon, 01 Jan 2024 09:00:00 +0000\n\
                    Message-ID: <attached@example.com>\n\
                    MIME-Version: 1.0\n\
                    Content-Type: multipart/mixed; boundary=\"part\"\n\n\
                    --part\n\
                    Content-Type: text/plain\n\n\
                    Body with attachment.\n\
                    --part\n\
                    Content-Type: text/plain; name=\"notes.txt\"\n\
                    Content-Disposition: attachment; filename=\"notes.txt\"\n\n\
                    hello attachment\n\
                    --part--\n\n";
        std::fs::write(&source, data).expect("fixture");
        let cache = dir.path().join("cache");
        Self {
            _dir: dir,
            source,
            cache,
        }
    }
}

fn wait(service: &ArchiveService, mut accept: impl FnMut(&ServiceEvent) -> bool) -> ServiceEvent {
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        if let Some(event) = service.recv_timeout(Duration::from_millis(100)) {
            if accept(&event) {
                return event;
            }
        }
    }
    panic!("timed out waiting for a service event");
}

fn open_ready(
    fixture: &Fixture,
    service: &ArchiveService,
    state: &mut SessionState,
) -> mbox_archive::Generation {
    let generation = state.begin_open();
    assert_eq!(
        service.handle().open(
            generation,
            &fixture.source,
            &fixture.cache,
            IndexOptions::default()
        ),
        Submit::Accepted
    );
    let opened = wait(
        service,
        |event| matches!(event, ServiceEvent::Opened(info) if info.generation == generation),
    );
    assert!(state.apply(&opened));
    assert_eq!(
        *state.lifecycle(),
        Lifecycle::Ready(state.archive().unwrap().clone())
    );
    generation
}

fn build_default_view(
    service: &ArchiveService,
    generation: mbox_archive::Generation,
) -> RequestTag {
    let tag = service.handle().tag(generation);
    assert_eq!(
        service.handle().build_view(tag, ViewSpec::default()),
        Submit::Accepted
    );
    tag
}

#[test]
fn opening_paging_previewing_and_closing_work_end_to_end() {
    let fixture = Fixture::new();
    let service = ArchiveService::start().expect("service");
    let mut state = SessionState::new();
    let generation = open_ready(&fixture, &service, &mut state);
    assert_eq!(state.archive().expect("ready").message_count, 6);

    let view_tag = build_default_view(&service, generation);
    let view_event = wait(
        &service,
        |event| matches!(event, ServiceEvent::ViewBuilt { tag, .. } if *tag == view_tag),
    );
    let view = match view_event {
        ServiceEvent::ViewBuilt { view, .. } => view,
        other => panic!("unexpected event {other:?}"),
    };
    assert_eq!(view.total, 6);
    state.set_view(Some(view.id));

    let page_tag = service.handle().tag(generation);
    assert_eq!(
        service.handle().page(page_tag, view.id, 0, 3),
        Submit::Accepted
    );
    let page = wait(
        &service,
        |event| matches!(event, ServiceEvent::Page { tag, .. } if *tag == page_tag),
    );
    assert!(state.accepts(&page));
    match page {
        ServiceEvent::Page {
            rows,
            total,
            offset,
            ..
        } => {
            assert_eq!(offset, 0);
            assert_eq!(total, 6);
            assert_eq!(rows.len(), 3);
        }
        other => panic!("unexpected event {other:?}"),
    }

    state.set_selection(Some(2));
    let preview_tag = service.handle().tag(generation);
    assert_eq!(
        service.handle().preview(
            preview_tag,
            2,
            mbox_archive::preview::ReadOptions::default()
        ),
        Submit::Accepted
    );
    let preview = wait(
        &service,
        |event| matches!(event, ServiceEvent::Preview { tag, .. } if *tag == preview_tag),
    );
    assert!(state.accepts(&preview));
    match preview {
        ServiceEvent::Preview { preview, .. } => {
            assert_eq!(preview.subject, "Message 2");
            assert!(preview.text().contains("Body number 2."));
        }
        other => panic!("unexpected event {other:?}"),
    }

    let closing = state.begin_close().expect("generation");
    assert_eq!(service.handle().close(closing), Submit::Accepted);
    let closed = wait(
        &service,
        |event| matches!(event, ServiceEvent::Closed { generation } if *generation == closing),
    );
    assert!(state.apply(&closed));
    assert_eq!(*state.lifecycle(), Lifecycle::Empty);
    service.shutdown();
}

#[test]
fn rapidly_replacing_a_search_keeps_only_the_newest_view() {
    let fixture = Fixture::new();
    let service = ArchiveService::start().expect("service");
    let mut state = SessionState::new();
    let generation = open_ready(&fixture, &service, &mut state);

    let first = service.handle().tag(generation);
    assert_eq!(
        service.handle().build_view(
            first,
            ViewSpec {
                query: "body:\"Body number 1\"".into(),
                ..ViewSpec::default()
            }
        ),
        Submit::Accepted
    );
    state.begin_view(first);
    let second = service.handle().tag(generation);
    assert_eq!(
        service.handle().build_view(
            second,
            ViewSpec {
                query: "body:\"Body number 2\"".into(),
                ..ViewSpec::default()
            }
        ),
        Submit::Accepted
    );
    state.begin_view(second);

    let deadline = Instant::now() + Duration::from_secs(30);
    let mut newest = None;
    while Instant::now() < deadline {
        if let Some(event) = service.recv_timeout(Duration::from_millis(100)) {
            if let ServiceEvent::ViewBuilt { tag, .. } = &event {
                if *tag == first {
                    assert!(
                        !state.accepts(&event),
                        "a superseded build must not be applied"
                    );
                }
                if *tag == second {
                    assert!(state.accepts(&event));
                    newest = Some(event);
                    break;
                }
            }
        }
    }
    let Some(ServiceEvent::ViewBuilt { view, .. }) = newest else {
        panic!("the newest search was not published");
    };
    assert_eq!(view.total, 1);
    assert!(state.accepts(&ServiceEvent::ViewBuilt {
        tag: second,
        view: view.clone(),
    }));
    assert_eq!(
        view.spec.query, "body:\"Body number 2\"",
        "the newest request owns the published view"
    );
    service.shutdown();
}

#[test]
fn a_view_failure_is_tagged_as_a_view_failure() {
    let fixture = Fixture::new();
    let service = ArchiveService::start().expect("service");
    let mut state = SessionState::new();
    let generation = open_ready(&fixture, &service, &mut state);
    let tag = service.handle().tag(generation);
    assert_eq!(
        service.handle().build_view(
            tag,
            ViewSpec {
                query: "after:2024-13-45".into(),
                ..ViewSpec::default()
            }
        ),
        Submit::Accepted
    );
    state.begin_view(tag);
    let event = wait(
        &service,
        |event| matches!(event, ServiceEvent::ViewFailed { tag: current, .. } if *current == tag),
    );
    assert!(
        state.accepts(&event),
        "the matching view failure ends this search"
    );
    service.shutdown();
}

#[test]
fn an_export_runs_on_the_background_lane_and_reports_its_scope() {
    let fixture = Fixture::new();
    let service = ArchiveService::start().expect("service");
    let mut state = SessionState::new();
    let generation = open_ready(&fixture, &service, &mut state);

    let tag = service.handle().tag(generation);
    let destination = fixture._dir.path().join("export.csv");
    assert_eq!(
        service.handle().export(
            tag,
            ExportScope::All,
            ExportOptions {
                format: mbox_archive::ExportFormat::Csv,
                ..ExportOptions::default()
            },
            destination.clone(),
        ),
        Submit::Accepted
    );
    let event = wait(&service, |event| {
        matches!(
            event,
            ServiceEvent::Exported { tag: current, .. }
                | ServiceEvent::RequestFailed { tag: current, .. }
                if *current == tag
        )
    });
    match event {
        ServiceEvent::Exported { report, .. } => {
            assert_eq!(report.written, 6);
            assert_eq!(report.scope, "all 6 messages");
            assert!(destination.is_file());
        }
        other => panic!("export failed: {other:?}"),
    }
    service.shutdown();
}

#[test]
fn attachments_are_written_through_the_service() {
    let fixture = Fixture::with_attachment();
    let service = ArchiveService::start().expect("service");
    let mut state = SessionState::new();
    let generation = open_ready(&fixture, &service, &mut state);

    state.set_selection(Some(0));
    let preview_tag = service.handle().tag(generation);
    assert_eq!(
        service.handle().preview(
            preview_tag,
            0,
            mbox_archive::preview::ReadOptions::default()
        ),
        Submit::Accepted
    );
    let preview = match wait(
        &service,
        |event| matches!(event, ServiceEvent::Preview { tag, .. } if *tag == preview_tag),
    ) {
        ServiceEvent::Preview { preview, .. } => preview,
        other => panic!("unexpected event {other:?}"),
    };
    let part_index = preview
        .attachments
        .first()
        .expect("the fixture carries one attachment")
        .part_index;

    let destination = fixture._dir.path().join("notes.txt");
    let tag = service.handle().tag(generation);
    assert_eq!(
        service
            .handle()
            .extract_attachment(tag, 0, part_index, destination.clone()),
        Submit::Accepted
    );
    let saved = wait(
        &service,
        |event| matches!(event, ServiceEvent::AttachmentSaved { tag: current, .. } if *current == tag),
    );
    match saved {
        ServiceEvent::AttachmentSaved { path, .. } => assert_eq!(path, destination),
        other => panic!("unexpected event {other:?}"),
    }
    let written = std::fs::read_to_string(&destination).expect("attachment file");
    assert!(written.contains("hello attachment"));

    let folder = fixture._dir.path().join("parts");
    let tag = service.handle().tag(generation);
    assert_eq!(
        service.handle().export_attachments(
            tag,
            ExportScope::Selected(vec![0]),
            ExportNaming::DateSubject,
            folder.clone(),
        ),
        Submit::Accepted
    );
    let exported = wait(
        &service,
        |event| matches!(event, ServiceEvent::AttachmentsExported { tag: current, .. } if *current == tag),
    );
    match exported {
        ServiceEvent::AttachmentsExported { report, .. } => {
            assert_eq!(report.written, 1);
            assert_eq!(report.failed, 0);
            assert_eq!(report.destination, folder);
        }
        other => panic!("unexpected event {other:?}"),
    }
    assert!(folder.is_dir());

    let body = fixture._dir.path().join("full-body.txt");
    let tag = service.handle().tag(generation);
    assert_eq!(
        service.handle().save_full_body(tag, 0, body.clone()),
        Submit::Accepted
    );
    let saved = wait(
        &service,
        |event| matches!(event, ServiceEvent::BodySaved { tag: current, .. } if *current == tag),
    );
    match saved {
        ServiceEvent::BodySaved { path, .. } => assert_eq!(path, body),
        other => panic!("unexpected event {other:?}"),
    }
    let text = std::fs::read_to_string(&body).expect("body file");
    assert!(text.contains("Body with attachment."));
    assert!(!text.contains("hello attachment"));
    service.shutdown();
}

#[test]
fn an_explicit_identity_view_pages_through_the_service() {
    let fixture = Fixture::new();
    let service = ArchiveService::start().expect("service");
    let mut state = SessionState::new();
    let generation = open_ready(&fixture, &service, &mut state);

    let tag = service.handle().tag(generation);
    assert_eq!(
        service.handle().build_view(
            tag,
            ViewSpec {
                only: Some(vec![1, 3]),
                ..ViewSpec::default()
            },
        ),
        Submit::Accepted
    );
    let view = match wait(
        &service,
        |event| matches!(event, ServiceEvent::ViewBuilt { tag: current, .. } if *current == tag),
    ) {
        ServiceEvent::ViewBuilt { view, .. } => view,
        other => panic!("unexpected event {other:?}"),
    };
    assert_eq!(view.total, 2);
    state.set_view(Some(view.id));

    let page_tag = service.handle().tag(generation);
    assert_eq!(
        service.handle().page(page_tag, view.id, 0, 10),
        Submit::Accepted
    );
    let page = wait(
        &service,
        |event| matches!(event, ServiceEvent::Page { tag: current, .. } if *current == page_tag),
    );
    assert!(state.accepts(&page));
    match page {
        ServiceEvent::Page { rows, .. } => {
            let mut sequences: Vec<u64> = rows.iter().map(|row| row.sequence).collect();
            sequences.sort_unstable();
            assert_eq!(sequences, vec![1, 3]);
        }
        other => panic!("unexpected event {other:?}"),
    }
    service.shutdown();
}

#[test]
fn statistics_are_computed_off_the_ui_thread() {
    let fixture = Fixture::new();
    let service = ArchiveService::start().expect("service");
    let mut state = SessionState::new();
    let generation = open_ready(&fixture, &service, &mut state);

    let tag = service.handle().tag(generation);
    assert_eq!(service.handle().statistics(tag), Submit::Accepted);
    let event = wait(&service, |event| {
        matches!(
            event,
            ServiceEvent::Statistics { tag: current, .. }
                | ServiceEvent::RequestFailed { tag: current, .. }
                if *current == tag
        )
    });
    match event {
        ServiceEvent::Statistics { stats, .. } => {
            assert_eq!(stats.message_count, 6);
            assert_eq!(stats.unique_ids, 6);
            assert!(stats.oldest.is_some());
        }
        other => panic!("statistics failed: {other:?}"),
    }
    service.shutdown();
}

#[test]
fn cancelling_an_export_before_it_starts_leaves_no_output() {
    let fixture = Fixture::new();
    let service = ArchiveService::start().expect("service");
    let mut state = SessionState::new();
    let generation = open_ready(&fixture, &service, &mut state);

    let destination = fixture._dir.path().join("cancelled.mbox");
    service.handle().cancel_all();
    let tag = service.handle().tag(generation);
    assert_eq!(
        service.handle().export(
            tag,
            ExportScope::All,
            ExportOptions {
                format: mbox_archive::ExportFormat::Mbox,
                ..ExportOptions::default()
            },
            destination.clone(),
        ),
        Submit::Accepted
    );
    let event = wait(&service, |event| {
        matches!(
            event,
            ServiceEvent::Exported { tag: current, .. }
                | ServiceEvent::RequestFailed { tag: current, .. }
                if *current == tag
        )
    });
    match event {
        ServiceEvent::Exported { report, .. } => {
            assert!(report.cancelled);
            assert_eq!(report.written, 0);
        }
        ServiceEvent::RequestFailed { error, .. } => {
            assert!(error.is_cancelled(), "unexpected failure: {error}");
        }
        other => panic!("unexpected event {other:?}"),
    }
    assert!(!destination.exists());
    service.shutdown();
}

#[test]
fn a_close_releases_the_handle_and_a_new_open_gets_a_new_generation() {
    let fixture = Fixture::new();
    let service = ArchiveService::start().expect("service");
    let mut state = SessionState::new();
    let first = open_ready(&fixture, &service, &mut state);

    let closing = state.begin_close().expect("generation");
    assert_eq!(service.handle().close(closing), Submit::Accepted);
    let closed = wait(
        &service,
        |event| matches!(event, ServiceEvent::Closed { generation } if *generation == closing),
    );
    assert!(state.apply(&closed));

    let second = open_ready(&fixture, &service, &mut state);
    assert!(second > first);
    assert_eq!(
        state.archive().map(|info| info.generation),
        Some(second),
        "the reopened archive is current"
    );
    service.shutdown();
}

#[test]
fn an_unreadable_source_fails_the_open_and_reports_it() {
    let dir = tempfile::tempdir().expect("tempdir");
    let source = dir.path().join("notes.txt");
    std::fs::write(&source, "not a mailbox\n").expect("write");
    let service = ArchiveService::start().expect("service");
    let mut state = SessionState::new();
    let generation = state.begin_open();
    assert_eq!(
        service.handle().open(
            generation,
            &source,
            &dir.path().join("cache"),
            IndexOptions::default()
        ),
        Submit::Accepted
    );
    let failed = wait(
        &service,
        |event| matches!(event, ServiceEvent::OpenFailed { generation: current, .. } if *current == generation),
    );
    assert!(state.apply(&failed));
    assert!(matches!(state.lifecycle(), Lifecycle::Failed { .. }));
    service.shutdown();
}

#[test]
fn page_requests_for_an_old_view_are_refused_after_the_view_changes() {
    let fixture = Fixture::new();
    let service = ArchiveService::start().expect("service");
    let mut state = SessionState::new();
    let generation = open_ready(&fixture, &service, &mut state);
    let view_tag = build_default_view(&service, generation);
    let view = match wait(
        &service,
        |event| matches!(event, ServiceEvent::ViewBuilt { tag, .. } if *tag == view_tag),
    ) {
        ServiceEvent::ViewBuilt { view, .. } => view,
        other => panic!("unexpected event {other:?}"),
    };
    state.set_view(Some(view.id));

    let page = mbox_archive::Row {
        id: mbox_archive::MessageId::new(state.archive().expect("ready").archive, 0),
        sequence: 0,
        has_attachments: false,
        from_name: String::new(),
        from_address: String::new(),
        subject: String::new(),
        date: chrono::DateTime::<chrono::Utc>::UNIX_EPOCH,
        size: 0,
        to: Vec::new(),
        labels: Vec::new(),
        thread: None,
    };
    let tag = service.handle().tag(generation);
    let event = ServiceEvent::Page {
        tag,
        view: view.id,
        offset: 0,
        total: 6,
        rows: vec![page],
    };
    assert!(state.accepts(&event));
    state.set_view(Some(view.id + 1));
    assert!(!state.accepts(&event));
    service.shutdown();
}

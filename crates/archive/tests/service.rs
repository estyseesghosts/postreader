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
        Self::messages("inbox.mbox", 6)
    }

    fn messages(name: &str, count: usize) -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let source = dir.path().join(name);
        let mut data = String::new();
        for index in 0..count {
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

    /// Large enough that one body-scan batch takes long enough to queue
    /// requests behind it and to report progress before it finishes. The last
    /// message is above the body-scan budget, so a scan that is cancelled here
    /// is also a cancelled scan over an oversized archive.
    fn slow_scan() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let source = dir.path().join("slow.mbox");
        let filler = "x".repeat(64 * 1024);
        let mut data = String::with_capacity(301 * (filler.len() + 256));
        for index in 0..300 {
            data.push_str(&format!(
                "From sender{index}@example.com Mon, 01 Jan 2024 09:00:00 +0000\n\
                 From: Sender {index} <sender{index}@example.com>\n\
                 Subject: Message {index}\n\
                 Date: Mon, 01 Jan 2024 09:00:00 +0000\n\
                 Message-ID: <slow{index}@example.com>\n\
                 Content-Type: text/plain\n\n"
            ));
            if index == 150 {
                data.push_str("needle in the slow scan\n");
            }
            data.push_str(&filler);
            data.push_str("\n\n");
        }
        data.push_str(
            "From oversized@example.com Mon, 01 Jan 2024 09:01:00 +0000\n\
             From: Oversized <oversized@example.com>\n\
             Subject: Oversized\n\
             Date: Mon, 01 Jan 2024 09:01:00 +0000\n\
             Message-ID: <oversized@example.com>\n\
             Content-Type: text/plain\n\n",
        );
        data.push_str(&"x".repeat(17 * 1024 * 1024));
        data.push_str("\nneedle in the oversized message\n\n");
        std::fs::write(&source, data).expect("fixture");
        let cache = dir.path().join("cache");
        Self {
            _dir: dir,
            source,
            cache,
        }
    }

    /// One normal message and one message above the body-scan budget.
    fn with_oversized(oversized_bytes: usize) -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let source = dir.path().join("oversized.mbox");
        let mut data = String::from(
            "From small@example.com Mon, 01 Jan 2024 09:00:00 +0000\n\
             From: Small <small@example.com>\n\
             Subject: Small\n\
             Date: Mon, 01 Jan 2024 09:00:00 +0000\n\
             Message-ID: <small@example.com>\n\
             Content-Type: text/plain\n\n\
             needle in the small message\n\n",
        );
        data.push_str(
            "From big@example.com Mon, 01 Jan 2024 09:01:00 +0000\n\
             From: Big <big@example.com>\n\
             Subject: Oversized\n\
             Date: Mon, 01 Jan 2024 09:01:00 +0000\n\
             Message-ID: <big@example.com>\n\
             Content-Type: text/plain\n\n",
        );
        data.push_str(&"x".repeat(oversized_bytes));
        data.push_str("\nneedle in the oversized message\n\n");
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

fn query_spec(query: &str) -> ViewSpec {
    ViewSpec {
        query: query.to_string(),
        ..ViewSpec::default()
    }
}

fn wait_for_view(service: &ArchiveService, tag: RequestTag) -> ServiceEvent {
    wait(service, |event| match event {
        ServiceEvent::ViewBuilt { tag: current, .. }
        | ServiceEvent::ViewFailed { tag: current, .. } => *current == tag,
        _ => false,
    })
}

#[test]
fn three_rapid_queries_publish_only_the_last() {
    let fixture = Fixture::new();
    let service = ArchiveService::start().expect("service");
    let mut state = SessionState::new();
    let generation = open_ready(&fixture, &service, &mut state);

    let queries = [
        "body:\"Body number 1\"",
        "body:\"Body number 2\"",
        "body:\"Body number 3\"",
    ];
    let mut last = None;
    for query in queries {
        let tag = service.handle().tag(generation);
        assert_eq!(
            service.handle().build_view(tag, query_spec(query)),
            Submit::Accepted
        );
        state.begin_view(tag);
        last = Some(tag);
    }
    let last = last.expect("three accepted tags");

    let deadline = Instant::now() + Duration::from_secs(30);
    let mut published = None;
    while Instant::now() < deadline {
        let Some(event) = service.recv_timeout(Duration::from_millis(100)) else {
            continue;
        };
        if let ServiceEvent::ViewBuilt { tag, .. } = &event {
            if *tag == last {
                assert!(state.accepts(&event), "the newest query must be applied");
                published = Some(event);
                break;
            }
            assert!(
                !state.accepts(&event),
                "a superseded build must not be applied"
            );
        }
    }
    let Some(ServiceEvent::ViewBuilt { view, .. }) = published else {
        panic!("the newest search was not published");
    };
    assert_eq!(view.spec.query, queries[2]);
    assert_eq!(view.total, 1);
    service.shutdown();
}

#[test]
fn a_full_index_queue_reports_busy_and_publishes_only_the_last_accepted_view() {
    let fixture = Fixture::slow_scan();
    let service = ArchiveService::start().expect("service");
    let mut state = SessionState::new();
    let generation = open_ready(&fixture, &service, &mut state);

    let baseline_tag = build_default_view(&service, generation);
    let baseline = match wait_for_view(&service, baseline_tag) {
        ServiceEvent::ViewBuilt { view, .. } => view,
        other => panic!("unexpected event {other:?}"),
    };
    assert_eq!(baseline.total, 301);
    state.set_view(Some(baseline.id));

    // Occupy the index lane with the slow scan, then fill its bounded queue.
    let scan_tag = service.handle().tag(generation);
    assert_eq!(
        service
            .handle()
            .build_view(scan_tag, query_spec("body:\"needle\"")),
        Submit::Accepted
    );
    state.begin_view(scan_tag);

    let mut accepted = 0usize;
    let mut busy = 0usize;
    let mut busy_tags: Vec<RequestTag> = Vec::new();
    let mut last = None;
    for index in 0..256 {
        let tag = service.handle().tag(generation);
        let spec = query_spec(&format!("subject:\"Message {index}\""));
        match service.handle().build_view(tag, spec) {
            Submit::Accepted => {
                accepted += 1;
                state.begin_view(tag);
                last = Some(tag);
            }
            Submit::Busy => {
                busy += 1;
                busy_tags.push(tag);
            }
            other => panic!("unexpected submit result {other:?}"),
        }
    }
    assert!(
        accepted > 1,
        "requests beyond the running scan were queued, not dropped"
    );
    assert!(busy > 0, "a full bounded queue must report Busy");
    let last = last.expect("at least one accepted storm request");
    assert_eq!(
        state.view(),
        Some(baseline.id),
        "the previous view stays current until the replacement publishes"
    );

    let deadline = Instant::now() + Duration::from_secs(30);
    let mut published = false;
    while Instant::now() < deadline {
        let Some(event) = service.recv_timeout(Duration::from_millis(100)) else {
            continue;
        };
        if let ServiceEvent::ViewBuilt { tag, .. } | ServiceEvent::ViewFailed { tag, .. } = &event {
            assert!(
                !busy_tags.contains(tag),
                "a request rejected with Busy must never publish"
            );
            if *tag == last {
                assert!(state.accepts(&event));
                published = true;
                break;
            }
            assert!(
                !state.accepts(&event),
                "an older or cancelled view must not be applied"
            );
        }
    }
    assert!(published, "the last accepted view was not published");
    service.shutdown();
}

#[test]
fn clearing_a_search_over_an_oversized_archive_cancels_the_scan() {
    let fixture = Fixture::slow_scan();
    let service = ArchiveService::start().expect("service");
    let mut state = SessionState::new();
    let generation = open_ready(&fixture, &service, &mut state);

    let baseline_tag = build_default_view(&service, generation);
    let baseline = match wait_for_view(&service, baseline_tag) {
        ServiceEvent::ViewBuilt { view, .. } => view,
        other => panic!("unexpected event {other:?}"),
    };
    state.set_view(Some(baseline.id));

    let scan_tag = service.handle().tag(generation);
    assert_eq!(
        service
            .handle()
            .build_view(scan_tag, query_spec("body:\"needle\"")),
        Submit::Accepted
    );
    state.begin_view(scan_tag);

    let progress = wait(
        &service,
        |event| matches!(event, ServiceEvent::Progress { tag, .. } if *tag == scan_tag),
    );
    assert!(state.accepts(&progress), "progress belongs to the scan");

    // Clearing the field submits the baseline scope again, which supersedes
    // and cancels the running body scan.
    let clear_tag = service.handle().tag(generation);
    assert_eq!(
        service.handle().build_view(clear_tag, ViewSpec::default()),
        Submit::Accepted
    );
    state.begin_view(clear_tag);
    assert!(!state.is_current_view_request(scan_tag));

    let deadline = Instant::now() + Duration::from_secs(30);
    let mut cleared = false;
    while Instant::now() < deadline {
        let Some(event) = service.recv_timeout(Duration::from_millis(100)) else {
            continue;
        };
        if let ServiceEvent::ViewBuilt { tag, .. } | ServiceEvent::ViewFailed { tag, .. } = &event {
            if *tag == scan_tag {
                assert!(
                    !state.accepts(&event),
                    "the cleared scan must not replace the restored scope"
                );
            }
            if *tag == clear_tag {
                assert!(state.accepts(&event));
                if let ServiceEvent::ViewBuilt { view, .. } = &event {
                    assert_eq!(view.total, 301);
                }
                cleared = true;
                break;
            }
        }
    }
    assert!(cleared, "the cleared scope was not restored");
    service.shutdown();
}

#[test]
fn reopening_archive_a_after_b_does_not_accept_b_results() {
    let first = Fixture::messages("first.mbox", 6);
    let second = Fixture::messages("second.mbox", 3);
    let service = ArchiveService::start().expect("service");
    let mut state = SessionState::new();

    let generation_a = open_ready(&first, &service, &mut state);
    let tag_a = build_default_view(&service, generation_a);
    state.begin_view(tag_a);
    let view_a = match wait_for_view(&service, tag_a) {
        ServiceEvent::ViewBuilt { view, .. } => view,
        other => panic!("unexpected event {other:?}"),
    };
    assert_eq!(view_a.total, 6);

    let generation_b = open_ready(&second, &service, &mut state);
    let tag_b = build_default_view(&service, generation_b);
    state.begin_view(tag_b);
    let view_b = match wait_for_view(&service, tag_b) {
        ServiceEvent::ViewBuilt { view, .. } => view,
        other => panic!("unexpected event {other:?}"),
    };
    assert_eq!(view_b.total, 3);

    let generation_again = open_ready(&first, &service, &mut state);
    assert!(generation_again > generation_b);
    assert!(generation_b > generation_a);
    let tag_again = build_default_view(&service, generation_again);
    state.begin_view(tag_again);
    let view_again = match wait_for_view(&service, tag_again) {
        ServiceEvent::ViewBuilt { view, .. } => view,
        other => panic!("unexpected event {other:?}"),
    };
    assert_eq!(view_again.total, 6);

    let stale = ServiceEvent::ViewBuilt {
        tag: RequestTag {
            generation: generation_b,
            revision: 1,
        },
        view: view_b,
    };
    assert!(
        !state.accepts(&stale),
        "a view from the replaced archive must not be applied"
    );
    service.shutdown();
}

#[test]
fn an_oversized_body_is_incomplete_not_a_silent_negative() {
    let fixture = Fixture::with_oversized(17 * 1024 * 1024);
    let service = ArchiveService::start().expect("service");
    let mut state = SessionState::new();
    let generation = open_ready(&fixture, &service, &mut state);

    let tag = service.handle().tag(generation);
    assert_eq!(
        service
            .handle()
            .build_view(tag, query_spec("body:\"needle\"")),
        Submit::Accepted
    );
    state.begin_view(tag);
    let view = match wait_for_view(&service, tag) {
        ServiceEvent::ViewBuilt { view, .. } => view,
        other => panic!("unexpected event {other:?}"),
    };
    assert_eq!(view.total, 1, "the small message still matches");
    assert!(
        view.truncated,
        "the skipped oversized message makes the result incomplete"
    );
    service.shutdown();
}

#[test]
fn a_completed_identical_view_is_reused() {
    let fixture = Fixture::new();
    let service = ArchiveService::start().expect("service");
    let mut state = SessionState::new();
    let generation = open_ready(&fixture, &service, &mut state);

    let first_tag = service.handle().tag(generation);
    assert_eq!(
        service
            .handle()
            .build_view(first_tag, query_spec("subject:\"Message 1\"")),
        Submit::Accepted
    );
    state.begin_view(first_tag);
    let first = match wait_for_view(&service, first_tag) {
        ServiceEvent::ViewBuilt { view, .. } => view,
        other => panic!("unexpected event {other:?}"),
    };
    assert_eq!(first.total, 1);

    let second_tag = service.handle().tag(generation);
    assert_eq!(
        service
            .handle()
            .build_view(second_tag, query_spec("subject:\"Message 1\"")),
        Submit::Accepted
    );
    state.begin_view(second_tag);
    let second = match wait_for_view(&service, second_tag) {
        ServiceEvent::ViewBuilt { view, .. } => view,
        other => panic!("unexpected event {other:?}"),
    };
    assert_eq!(
        second.id, first.id,
        "an identical completed metadata view is reused"
    );
    assert_eq!(second.total, 1);

    let body_tag = service.handle().tag(generation);
    assert_eq!(
        service
            .handle()
            .build_view(body_tag, query_spec("body:\"Body number 2\"")),
        Submit::Accepted
    );
    state.begin_view(body_tag);
    let body = match wait_for_view(&service, body_tag) {
        ServiceEvent::ViewBuilt { view, .. } => view,
        other => panic!("unexpected event {other:?}"),
    };
    assert_eq!(body.total, 1);

    let body_again_tag = service.handle().tag(generation);
    assert_eq!(
        service
            .handle()
            .build_view(body_again_tag, query_spec("body:\"Body number 2\"")),
        Submit::Accepted
    );
    state.begin_view(body_again_tag);
    let body_again = match wait_for_view(&service, body_again_tag) {
        ServiceEvent::ViewBuilt { view, .. } => view,
        other => panic!("unexpected event {other:?}"),
    };
    assert_eq!(
        body_again.id, body.id,
        "an identical completed body view is reused"
    );
    service.shutdown();
}

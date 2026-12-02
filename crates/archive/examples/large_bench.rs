//! Large-archive timing harness for the headless archive crate.
//!
//! It generates a synthetic MBOX, then times a cold index build, the first
//! page, metadata and body searches, preview reads, a rapid A-to-B view
//! replacement through the real worker service, and a forced cache rebuild.
//!
//! Run it through `scripts/measure-large-archive.ps1`, which removes the
//! temporary directory and samples the process's peak working set. The
//! benchmark writes only inside `--dir` (default: a fresh temp directory) and
//! never touches a user archive.

use std::fmt::Write as _;
use std::io::Write as _;
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;
use std::time::Instant;

use mbox_archive::preview::read_preview;
use mbox_archive::preview::ReadOptions;
use mbox_archive::ArchiveId;
use mbox_archive::ArchiveIndex;
use mbox_archive::ArchiveService;
use mbox_archive::CancelToken;
use mbox_archive::Direction;
use mbox_archive::Generation;
use mbox_archive::IndexOptions;
use mbox_archive::NoProgress;
use mbox_archive::ServiceEvent;
use mbox_archive::SortKey;
use mbox_archive::ViewInfo;
use mbox_archive::ViewSpec;

/// How often each marker term appears, for expected result counts.
const CONTRACT_EVERY: usize = 97;
const ALPHA_EVERY: usize = 131;
const BETA_EVERY: usize = 139;
const INVOICE_EVERY: usize = 50;
const HTML_EVERY: usize = 211;

struct Options {
    messages: usize,
    dir: PathBuf,
}

impl Options {
    fn parse() -> Self {
        let mut messages = 100_000;
        let mut dir = std::env::temp_dir().join("mbox-large-bench");
        let mut args = std::env::args().skip(1);
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--messages" => {
                    if let Some(value) = args.next() {
                        messages = value.parse().unwrap_or(messages);
                    }
                }
                "--dir" => {
                    if let Some(value) = args.next() {
                        dir = PathBuf::from(value);
                    }
                }
                other => {
                    eprintln!("ignoring unknown argument: {other}");
                }
            }
        }
        Self { messages, dir }
    }
}

fn main() {
    let options = Options::parse();
    std::fs::create_dir_all(&options.dir).expect("benchmark directory");
    let source = options.dir.join("archive.mbox");
    let cache = options.dir.join("cache");
    let _ = std::fs::remove_file(&source);
    let _ = std::fs::remove_dir_all(&cache);

    let started = Instant::now();
    let counts = generate(&source, options.messages);
    println!(
        "generated messages={} bytes={} ms={}",
        counts.messages,
        std::fs::metadata(&source).map_or(0, |meta| meta.len()),
        started.elapsed().as_millis()
    );
    println!(
        "expected contract={} alpha={} beta={} invoice={}",
        counts.contract, counts.alpha, counts.beta, counts.invoice
    );

    let id = ArchiveId::new(1);
    let started = Instant::now();
    let archive = ArchiveIndex::open(
        &source,
        &cache,
        id,
        IndexOptions::default(),
        &mut NoProgress,
        &CancelToken::new(),
    )
    .expect("cold index build");
    println!("phase=cold_open ms={}", started.elapsed().as_millis());
    assert_eq!(archive.message_count(), counts.messages as u64);

    let spec = |query: &str| ViewSpec {
        query: query.to_string(),
        sort: SortKey::Date,
        direction: Direction::Descending,
        ..ViewSpec::default()
    };

    let started = Instant::now();
    let metadata = archive
        .build_view(
            &spec("subject:invoice"),
            &mut NoProgress,
            &CancelToken::new(),
        )
        .expect("metadata view");
    let first_page = archive.rows(metadata.id, 0, 100).expect("first page");
    println!(
        "phase=metadata_search ms={} total={} first_page_rows={}",
        started.elapsed().as_millis(),
        metadata.total,
        first_page.len()
    );
    assert_eq!(metadata.total, counts.invoice as u64);

    let started = Instant::now();
    let body = archive
        .build_view(
            &spec("body:\"contract signed\""),
            &mut NoProgress,
            &CancelToken::new(),
        )
        .expect("cold body view");
    println!(
        "phase=body_search_cold ms={} total={} truncated={}",
        started.elapsed().as_millis(),
        body.total,
        body.truncated
    );
    assert_eq!(body.total, counts.contract as u64);
    assert!(!body.truncated, "the synthetic bodies fit the scan budget");

    let started = Instant::now();
    let preview = read_preview(&archive, 0, ReadOptions::default()).expect("preview");
    println!(
        "phase=preview_first ms={} chars={}",
        started.elapsed().as_millis(),
        preview.text().chars().count()
    );

    let middle = archive.message_count() / 2;
    let started = Instant::now();
    let preview = read_preview(&archive, middle, ReadOptions::default()).expect("preview");
    println!(
        "phase=preview_middle ms={} chars={}",
        started.elapsed().as_millis(),
        preview.text().chars().count()
    );

    // Exercise the real worker lanes: submit A immediately followed by B and
    // wait for B. The index lane must cancel A and publish only B.
    let service = ArchiveService::start().expect("worker lanes");
    let generation = Generation::new(1);
    let _ = service
        .handle()
        .open(generation, &source, &cache, IndexOptions::default());
    wait_for_open(&service);

    let query_a = "body:\"incident alpha\"";
    let query_b = "body:\"incident beta\"";
    let tag_a = service.handle().tag(generation);
    let tag_b = service.handle().tag(generation);
    let started = Instant::now();
    let _ = service.handle().build_view(tag_a, spec(query_a));
    let _ = service.handle().build_view(tag_b, spec(query_b));
    let final_view = wait_for_view(&service, tag_b.revision);
    println!(
        "phase=rapid_replace ms={} final_total={}",
        started.elapsed().as_millis(),
        final_view.total
    );
    assert_eq!(
        final_view.total, counts.beta as u64,
        "the published view is B, not the superseded A"
    );
    service.shutdown();

    let started = Instant::now();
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
    .expect("forced cache rebuild");
    println!("phase=cache_rebuild ms={}", started.elapsed().as_millis());
    assert_eq!(rebuilt.message_count(), counts.messages as u64);

    println!("done");
}

struct Counts {
    messages: usize,
    contract: usize,
    alpha: usize,
    beta: usize,
    invoice: usize,
}

fn generate(path: &Path, messages: usize) -> Counts {
    let file = std::fs::File::create(path).expect("create archive");
    let mut writer = std::io::BufWriter::new(file);
    let mut counts = Counts {
        messages,
        contract: 0,
        alpha: 0,
        beta: 0,
        invoice: 0,
    };
    let mut body = String::with_capacity(2048);
    for index in 0..messages {
        let invoice = index % INVOICE_EVERY == 0;
        if invoice {
            counts.invoice += 1;
        }
        let contract = index % CONTRACT_EVERY == 0;
        let alpha = index % ALPHA_EVERY == 0;
        let beta = index % BETA_EVERY == 0;
        if contract {
            counts.contract += 1;
        }
        if alpha {
            counts.alpha += 1;
        }
        if beta {
            counts.beta += 1;
        }

        let day = 1 + (index / 1440) % 28;
        let hour = (index / 60) % 24;
        let minute = index % 60;
        let subject = if invoice {
            format!("Invoice {index}")
        } else {
            format!("Message {index}")
        };
        write!(
            body,
            "From sender{index}@example.test Mon, 01 Jan 2024 09:00:00 +0000\n\
             From: Sender {index} <sender{index}@example.test>\n\
             To: Reader <reader@example.test>\n\
             Subject: {subject}\n\
             Date: Mon, {day:02} Jan 2024 {hour:02}:{minute:02}:00 +0000\n\
             Message-ID: <{index}@example.test>\n"
        )
        .expect("format headers");

        let html = index % HTML_EVERY == 0;
        if html {
            body.push_str("Content-Type: text/html; charset=utf-8\n\n<html><body><p>");
        } else {
            body.push_str("Content-Type: text/plain; charset=utf-8\n\n");
        }
        body.push_str("A routine status note for the archive reader benchmark.\n");
        if contract {
            body.push_str("The contract signed last week is attached in the record.\n");
        }
        if alpha {
            body.push_str("The incident alpha review is scheduled.\n");
        }
        if beta {
            body.push_str("The incident beta review is scheduled.\n");
        }
        for line in 0..12 {
            writeln!(
                body,
                "Line {line}: routine detail kept to give the body a realistic size."
            )
            .expect("format body");
        }
        if html {
            body.push_str("</p></body></html>\n\n");
        } else {
            body.push('\n');
        }
        writer.write_all(body.as_bytes()).expect("write message");
        body.clear();
    }
    writer.flush().expect("flush archive");
    counts
}

fn wait_for_open(service: &ArchiveService) -> u64 {
    let deadline = Instant::now() + Duration::from_secs(120);
    while Instant::now() < deadline {
        match service.recv_timeout(Duration::from_millis(100)) {
            Some(ServiceEvent::Opened(info)) => return info.message_count,
            Some(ServiceEvent::OpenFailed { error, .. }) => panic!("open failed: {error}"),
            Some(_) => {}
            None => {}
        }
    }
    panic!("the service did not open the archive");
}

fn wait_for_view(service: &ArchiveService, revision: u64) -> ViewInfo {
    let deadline = Instant::now() + Duration::from_secs(600);
    while Instant::now() < deadline {
        match service.recv_timeout(Duration::from_millis(100)) {
            Some(ServiceEvent::ViewBuilt { tag, view }) if tag.revision == revision => {
                return view;
            }
            Some(ServiceEvent::ViewFailed { tag, error }) if tag.revision == revision => {
                panic!("view {revision} failed: {error}");
            }
            Some(_) => {}
            None => {}
        }
    }
    panic!("the service did not publish view {revision}");
}

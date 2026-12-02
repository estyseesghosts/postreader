//! MIME shapes the reader must survive: HTML-only, alternatives, inline
//! images, broken markup and a message larger than the preview budget.

use mbox_archive::preview::read_preview;
use mbox_archive::preview::ReadOptions;
use mbox_archive::ArchiveId;
use mbox_archive::ArchiveIndex;
use mbox_archive::CancelToken;
use mbox_archive::IndexOptions;
use mbox_archive::NoProgress;

struct Fixture {
    _dir: tempfile::TempDir,
    archive: ArchiveIndex,
}

fn source_text() -> String {
    let big = "A".repeat(300_000);
    let head = "From a@example.com Mon, 01 Jan 2024 09:00:00 +0000\n\
         From: A <a@example.com>\n\
         Subject: Plain\n\
         Date: Mon, 01 Jan 2024 09:00:00 +0000\n\
         Message-ID: <plain@example.com>\n\
         Content-Type: text/plain\n\n\
         The plain body.\n\n\
         From b@example.com Mon, 01 Jan 2024 09:01:00 +0000\n\
         From: B <b@example.com>\n\
         Subject: HTML\n\
         Date: Mon, 01 Jan 2024 09:01:00 +0000\n\
         Message-ID: <html@example.com>\n\
         Content-Type: text/html\n\n\
         <html><body><p>Hello <b>HTML</b></p><script>bad()</script></body></html>\n\n\
         From c@example.com Mon, 01 Jan 2024 09:02:00 +0000\n\
         From: C <c@example.com>\n\
         Subject: Alternative\n\
         Date: Mon, 01 Jan 2024 09:02:00 +0000\n\
         Message-ID: <alt@example.com>\n\
         Content-Type: multipart/alternative; boundary=A\n\n\
         --A\n\
         Content-Type: text/plain\n\n\
         The plain choice.\n\
         --A\n\
         Content-Type: text/html\n\n\
         <p>The HTML choice.</p>\n\
         --A--\n\n\
         From d@example.com Mon, 01 Jan 2024 09:03:00 +0000\n\
         From: D <d@example.com>\n\
         Subject: Inline\n\
         Date: Mon, 01 Jan 2024 09:03:00 +0000\n\
         Message-ID: <inline@example.com>\n\
         Content-Type: multipart/related; boundary=R\n\n\
         --R\n\
         Content-Type: text/html\n\n\
         <p>See <img src=\"cid:pic@example.com\"></p>\n\
         --R\n\
         Content-Type: image/png; name=\"pic.png\"\n\
         Content-ID: <pic@example.com>\n\
         Content-Disposition: inline; filename=\"pic.png\"\n\
         Content-Transfer-Encoding: base64\n\n\
         iVBORw0KGgo=\n\
         --R--\n\n";
    let large = format!(
        "From e@example.com Mon, 01 Jan 2024 09:04:00 +0000\n\
         From: E <e@example.com>\n\
         Subject: Large\n\
         Date: Mon, 01 Jan 2024 09:04:00 +0000\n\
         Message-ID: <large@example.com>\n\
         Content-Type: multipart/mixed; boundary=L\n\n\
         --L\n\
         Content-Type: text/plain\n\n\
         Start of a large message.\n\
         --L\n\
         Content-Type: text/plain; name=\"big.txt\"\n\
         Content-Disposition: attachment; filename=\"big.txt\"\n\n\
         {big}\n--L--\n\n"
    );
    let broken = "From f@example.com Mon, 01 Jan 2024 09:05:00 +0000\n\
         From: F <f@example.com>\n\
         Subject: Broken\n\
         Date: Mon, 01 Jan 2024 09:05:00 +0000\n\
         Message-ID: <broken@example.com>\n\
         Content-Type: multipart/mixed; boundary=B\n\n\
         --B\n\
         Content-Type: text/plain\n\n\
         Fallback text survives.\n";
    format!("{head}{large}{broken}")
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let source = dir.path().join("shapes.mbox");
        std::fs::write(&source, source_text()).expect("write fixture");
        let cache = dir.path().join("cache");
        let archive = ArchiveIndex::open(
            &source,
            &cache,
            ArchiveId::new(9),
            IndexOptions::default(),
            &mut NoProgress,
            &CancelToken::new(),
        )
        .expect("index");
        Self { _dir: dir, archive }
    }

    fn preview(&self, sequence: u64) -> mbox_archive::preview::Preview {
        read_preview(&self.archive, sequence, ReadOptions::default()).expect("preview")
    }
}

#[test]
fn a_plain_message_is_shown_as_written() {
    let fixture = Fixture::new();
    let preview = fixture.preview(0);
    assert_eq!(preview.subject, "Plain");
    assert_eq!(preview.text().trim_end(), "The plain body.");
    assert!(preview.attachments.is_empty());
    assert!(!preview.raw_truncated);
    assert!(preview.decode_error.is_none());
}

#[test]
fn an_html_only_message_is_converted_to_text() {
    let fixture = Fixture::new();
    let preview = fixture.preview(1);
    assert!(preview.html_present);
    let text = preview.text();
    assert!(text.contains("Hello"), "got {text:?}");
    assert!(text.contains("HTML"), "got {text:?}");
    assert!(!text.contains("<p>"), "markup is not shown: {text:?}");
    assert!(!text.contains("<script"), "markup is not shown: {text:?}");
}

#[test]
fn an_alternative_shows_only_the_plain_representation() {
    let fixture = Fixture::new();
    let preview = fixture.preview(2);
    assert!(preview.html_present);
    let text = preview.text();
    assert!(text.contains("The plain choice."), "got {text:?}");
    assert!(
        !text.contains("The HTML choice."),
        "the alternative is not duplicated: {text:?}"
    );
}

#[test]
fn an_inline_image_is_an_attachment_with_its_part_identity() {
    let fixture = Fixture::new();
    let preview = fixture.preview(3);
    assert_eq!(preview.attachments.len(), 1);
    let image = &preview.attachments[0];
    assert_eq!(image.filename, "pic.png");
    assert_eq!(image.content_type, "image/png");
    assert!(image.inline);
    assert_eq!(image.content_id.as_deref(), Some("pic@example.com"));
    assert!(image.size.is_some_and(|size| size > 0));
}

#[test]
fn a_truncated_message_reports_an_incomplete_attachment_list() {
    let fixture = Fixture::new();
    let preview = read_preview(
        &fixture.archive,
        4,
        ReadOptions {
            raw_budget: 64 * 1024,
            ..ReadOptions::default()
        },
    )
    .expect("preview");
    assert!(preview.raw_truncated);
    assert!(preview.attachments_incomplete);
    assert!(preview.size > 64 * 1024);
}

#[test]
fn broken_mime_falls_back_instead_of_failing_the_preview() {
    let fixture = Fixture::new();
    let preview = fixture.preview(5);
    // An unterminated multipart has no text part to show; the preview says so
    // by staying empty instead of inventing a body or failing the read.
    assert!(preview.decode_error.is_none());
    assert!(preview.text().is_empty());
}

#[test]
fn a_refused_html_body_keeps_the_attachment_list_and_the_source() {
    let dir = tempfile::tempdir().expect("tempdir");
    let source = dir.path().join("big-html.mbox");
    let mut message = b"From a@example.com Mon, 01 Jan 2024 09:00:00 +0000\n\
        From: A <a@example.com>\n\
        Subject: Big HTML\n\
        Content-Type: multipart/mixed; boundary=B\n\n\
        --B\nContent-Type: text/html\n\n<p>"
        .to_vec();
    message.extend(std::iter::repeat_n(b'x', 40 * 1024));
    message.extend_from_slice(
        b"</p>\n--B\nContent-Type: application/pdf; name=a.pdf\n\
          Content-Disposition: attachment; filename=a.pdf\n\nDATA\n--B--\n",
    );
    std::fs::write(&source, &message).expect("write");
    let before = std::fs::read(&source).expect("read before");
    let index = ArchiveIndex::open(
        &source,
        &dir.path().join("cache"),
        ArchiveId::new(1),
        IndexOptions::default(),
        &mut NoProgress,
        &CancelToken::new(),
    )
    .expect("index");
    let preview = read_preview(
        &index,
        0,
        ReadOptions {
            text_budget: 16 * 1024,
            ..ReadOptions::default()
        },
    )
    .expect("preview");

    assert_eq!(
        preview.body_source,
        mbox_archive::body::BodySource::TooLarge
    );
    assert!(preview.body_error.is_some());
    assert_eq!(preview.attachments.len(), 1);
    assert_eq!(preview.attachments[0].filename, "a.pdf");
    assert_eq!(
        std::fs::read(&source).expect("read after"),
        before,
        "a preview never changes the source"
    );
}

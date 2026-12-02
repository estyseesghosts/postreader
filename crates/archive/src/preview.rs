//! Bounded message previews and raw range reads.
//!
//! A preview never reads a whole multi-gigabyte message: the raw bytes are
//! capped, the decoded text is capped again, and both truncations are reported
//! separately. Raw source display pages over the file with checked ranges, so
//! the reader can show any part of a message without allocating all of it.

use std::fs::File;
use std::io::Read;
use std::io::Seek;
use std::io::SeekFrom;
use std::path::Path;

use mboxshell::model::address::EmailAddress;
use mboxshell::parser::header::decode_encoded_words;
use mboxshell::parser::header::parse_date;
use mboxshell::parser::mime;

use crate::access::IndexRead;
use crate::body;
use crate::body::BodySource;
use crate::error::ArchiveError;
use crate::error::Result;
use crate::identity::MessageId;

/// Raw bytes read for one preview.
pub const RAW_PREVIEW_BUDGET: u64 = 8 * 1024 * 1024;

/// Decoded text retained for one preview.
pub const TEXT_PREVIEW_BUDGET: u64 = 4 * 1024 * 1024;

/// Header bytes read for the header presentation.
pub const HEADER_BUDGET: u64 = 1024 * 1024;

/// Most bytes one raw page request may return.
pub const RAW_PAGE_MAX: u32 = 256 * 1024;

/// Budgets for one preview read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadOptions {
    /// Raw input bytes the MIME parser may see.
    pub raw_budget: u64,
    /// Decoded display text retained.
    pub text_budget: u64,
    /// Header bytes retained for the full-header view.
    pub header_budget: u64,
}

impl Default for ReadOptions {
    fn default() -> Self {
        Self {
            raw_budget: RAW_PREVIEW_BUDGET,
            text_budget: TEXT_PREVIEW_BUDGET,
            header_budget: HEADER_BUDGET,
        }
    }
}

impl ReadOptions {
    /// Clamp every budget to a workable range: zero would make the reader
    /// useless and an unchecked value would defeat the point of a budget.
    pub fn sanitized(self) -> Self {
        Self {
            raw_budget: self.raw_budget.clamp(64 * 1024, 64 * 1024 * 1024),
            text_budget: self.text_budget.clamp(16 * 1024, 32 * 1024 * 1024),
            header_budget: self.header_budget.clamp(16 * 1024, 8 * 1024 * 1024),
        }
    }
}

/// One address as it appeared in a header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddressView {
    /// Display name, possibly empty.
    pub name: String,
    /// Bare address.
    pub address: String,
}

impl AddressView {
    /// `Name <address>` or just the address.
    pub fn display(&self) -> String {
        if self.name.trim().is_empty() {
            self.address.clone()
        } else {
            format!("{} <{}>", self.name, self.address)
        }
    }
}

/// One header field, unfolded and decoded for display.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeaderField {
    /// Header name as written.
    pub name: String,
    /// Decoded value with folds collapsed to single spaces.
    pub value: String,
}

/// One attachment, as the index and a bounded MIME parse see it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentView {
    /// Name shown to the user; unnamed parts get a stable fallback.
    pub filename: String,
    /// MIME type.
    pub content_type: String,
    /// Decoded size when the part was decoded.
    pub size: Option<u64>,
    /// Whether the part is inline content rather than a file.
    pub inline: bool,
    /// Identity of the part within its message, used for extraction.
    pub part_index: usize,
    /// `Content-ID`, for inline images.
    pub content_id: Option<String>,
}

/// A bounded message preview.
#[derive(Debug, Clone)]
pub struct Preview {
    /// Stable identity of the message.
    pub id: MessageId,
    /// Decoded subject.
    pub subject: String,
    /// Every sender address present, across all `From` headers.
    pub from: Vec<AddressView>,
    /// Every `To` address present.
    pub to: Vec<AddressView>,
    /// Every `Cc` address present.
    pub cc: Vec<AddressView>,
    /// Every `Bcc` address present. Never inferred.
    pub bcc: Vec<AddressView>,
    /// Every `Reply-To` address present.
    pub reply_to: Vec<AddressView>,
    /// Parsed date.
    pub date: Option<chrono::DateTime<chrono::Utc>>,
    /// The `Date` header exactly as written.
    pub date_raw: Option<String>,
    /// Message-ID value.
    pub message_id: String,
    /// Labels from the index.
    pub labels: Vec<String>,
    /// Message size in bytes.
    pub size: u64,
    /// Unfolded headers in source order.
    pub headers: Vec<HeaderField>,
    /// Whether the header block itself was cut off by the budget.
    pub headers_truncated: bool,
    /// Plain text, or text derived from HTML when there is no plain part.
    pub body_text: Option<String>,
    /// Which decoded part produced [`Preview::body_text`].
    pub body_source: BodySource,
    /// Why a body could not be presented, when it could not.
    pub body_error: Option<String>,
    /// Whether the decoded text was cut to the budget.
    pub body_truncated: bool,
    /// Whether the message can be rendered as HTML: it carries an HTML part,
    /// or the plain body can be converted into a sanitized page for export.
    pub html_present: bool,
    /// Attachment list from the bounded parse.
    pub attachments: Vec<AttachmentView>,
    /// Whether the attachment list may be missing later parts because the
    /// raw input was truncated.
    pub attachments_incomplete: bool,
    /// Whether the raw input was truncated.
    pub raw_truncated: bool,
    /// Decode failure, when the bounded MIME parse could not run.
    pub decode_error: Option<String>,
}

impl Preview {
    /// Text for the plain view, before any further display wrapping.
    pub fn text(&self) -> &str {
        self.body_text.as_deref().unwrap_or("")
    }
}

/// A page of raw source bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawPage {
    /// Offset of the first byte within the message.
    pub offset: u64,
    /// Bytes read.
    pub bytes: Vec<u8>,
    /// Whether the page reaches the end of the message.
    pub complete: bool,
}

/// Read a bounded preview of one message.
///
/// Every read is validated against the fingerprint's source length with
/// checked arithmetic before it reaches the file.
pub fn read_preview(
    index: &impl IndexRead,
    sequence: u64,
    options: ReadOptions,
) -> Result<Preview> {
    let options = options.sanitized();
    let entry = index.entry(sequence)?;
    let source = index.source();
    let source_len = index.fingerprint().length;
    check_range(source_len, entry.offset, entry.length)?;

    let header_bytes_wanted = entry.length.min(options.header_budget);
    let (header_bytes, headers_truncated) = read_range(source, entry.offset, header_bytes_wanted)?;
    let header_end = header_block_len(&header_bytes);
    let header_text = decode_header_bytes(&header_bytes[..header_end.min(header_bytes.len())]);
    let headers = split_headers(&header_text);

    let raw_wanted = entry.length.min(options.raw_budget);
    let raw_truncated = raw_wanted < entry.length;
    let (raw, _) = read_range(source, entry.offset, raw_wanted)?;

    let AddressFields {
        from,
        to,
        cc,
        bcc,
        reply_to,
    } = address_fields(&headers);
    let date_raw = first_header(&headers, "date");
    let date = date_raw.as_deref().and_then(parse_date);

    let mut body_text = None;
    let mut body_truncated = false;
    let mut html_present = false;
    let mut attachments = Vec::new();
    let mut decode_error = None;

    let (body_source, body_error) = if let Some(message) = body::parse(&raw) {
        let readable = body::readable_body(&message, options.text_budget);
        body_truncated = readable.truncated;
        if readable.source != BodySource::Empty && readable.source != BodySource::Unavailable {
            body_text = Some(readable.text);
        }
        (readable.source, readable.error)
    } else {
        (
            BodySource::Unavailable,
            Some("The message could not be decoded for reading.".to_string()),
        )
    };

    match mime::parse_message_body(&raw) {
        Ok(body) => {
            html_present = body.html.is_some();
            attachments = body
                .attachments
                .iter()
                .map(|attachment| AttachmentView {
                    filename: attachment.filename.clone(),
                    content_type: attachment.content_type.clone(),
                    size: Some(attachment.size),
                    inline: attachment.is_inline,
                    part_index: attachment.part_index,
                    content_id: attachment.content_id.clone(),
                })
                .collect();
        }
        Err(error) => {
            decode_error = Some(error.to_string());
        }
    }

    let attachments_incomplete =
        raw_truncated && (entry.content_type.starts_with("multipart/") || !attachments.is_empty());

    Ok(Preview {
        id: index.message_id(sequence),
        subject: entry.subject,
        from,
        to,
        cc,
        bcc,
        reply_to,
        date,
        date_raw,
        message_id: entry.message_id,
        labels: entry.labels,
        size: entry.length,
        headers,
        headers_truncated,
        body_text,
        body_source,
        body_error,
        body_truncated,
        html_present,
        attachments,
        attachments_incomplete,
        raw_truncated,
        decode_error,
    })
}

/// Read one bounded page of the raw message source.
pub fn read_raw_page(
    index: &impl IndexRead,
    sequence: u64,
    offset: u64,
    limit: u32,
) -> Result<RawPage> {
    let entry = index.entry(sequence)?;
    let source_len = index.fingerprint().length;
    check_range(source_len, entry.offset, entry.length)?;
    if offset >= entry.length {
        return Ok(RawPage {
            offset,
            bytes: Vec::new(),
            complete: true,
        });
    }
    let remaining = entry.length - offset;
    let limit = u64::from(limit.min(RAW_PAGE_MAX)).max(1).min(remaining);
    let (bytes, _) = read_range(
        index.source(),
        entry
            .offset
            .checked_add(offset)
            .ok_or_else(|| ArchiveError::Unsupported("raw source offset overflow".to_string()))?,
        limit,
    )?;
    let complete = limit == remaining;
    Ok(RawPage {
        offset,
        bytes,
        complete,
    })
}

/// Read the raw header block of one message, bounded by `limit`.
pub fn read_raw_headers(index: &impl IndexRead, sequence: u64, limit: u32) -> Result<Vec<u8>> {
    let entry = index.entry(sequence)?;
    check_range(index.fingerprint().length, entry.offset, entry.length)?;
    let wanted = entry.length.min(u64::from(limit.min(RAW_PAGE_MAX)));
    let (bytes, _) = read_range(index.source(), entry.offset, wanted)?;
    Ok(bytes)
}

/// Number of messages whose body cannot be decoded within the search budget.
pub fn preview_is_partial(preview: &Preview) -> bool {
    preview.raw_truncated
        || preview.body_truncated
        || preview.decode_error.is_some()
        || preview.body_error.is_some()
        || matches!(
            preview.body_source,
            BodySource::TooLarge | BodySource::Unavailable
        )
}

fn check_range(source_len: u64, offset: u64, length: u64) -> Result<()> {
    let end = offset
        .checked_add(length)
        .ok_or_else(|| ArchiveError::Unsupported("message range overflows".to_string()))?;
    if end > source_len {
        return Err(ArchiveError::Unsupported(
            "the index points beyond the end of the source archive".to_string(),
        ));
    }
    Ok(())
}

/// Seek and read exactly `length` bytes.
fn read_range(path: &Path, offset: u64, length: u64) -> Result<(Vec<u8>, bool)> {
    let mut file = File::open(path).map_err(|e| ArchiveError::io(path, e))?;
    file.seek(SeekFrom::Start(offset))
        .map_err(|e| ArchiveError::io(path, e))?;
    let length = usize::try_from(length).map_err(|_| {
        ArchiveError::Unsupported("message range exceeds addressable memory".to_string())
    })?;
    let mut bytes = vec![0u8; length];
    file.read_exact(&mut bytes)
        .map_err(|e| ArchiveError::io(path, e))?;
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        bytes.drain(..3);
    }
    Ok((bytes, false))
}

/// Byte length of the header block, including the blank line when present.
fn header_block_len(bytes: &[u8]) -> usize {
    match (
        find_subslice(bytes, b"\n\n"),
        find_subslice(bytes, b"\r\n\r\n"),
    ) {
        (Some(lf), Some(crlf)) => lf.min(crlf),
        (Some(lf), None) => lf,
        (None, Some(crlf)) => crlf,
        (None, None) => bytes.len(),
    }
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// Decode header bytes as UTF-8, falling back to Windows-1252, matching the
/// backend parser's tolerance.
fn decode_header_bytes(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_string(),
        Err(_) => {
            let (decoded, _, _) = encoding_rs::WINDOWS_1252.decode(bytes);
            decoded.into_owned()
        }
    }
}

/// Unfold headers into ordered name/value pairs, decoding encoded words.
fn split_headers(text: &str) -> Vec<HeaderField> {
    let mut fields: Vec<HeaderField> = Vec::new();
    for line in text.lines() {
        if line.starts_with(' ') || line.starts_with('\t') {
            if let Some(last) = fields.last_mut() {
                last.value.push(' ');
                last.value.push_str(line.trim());
            }
            continue;
        }
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let name = name.trim();
        if name.is_empty() {
            continue;
        }
        fields.push(HeaderField {
            name: name.to_string(),
            value: value.trim().to_string(),
        });
    }
    for field in &mut fields {
        field.value = decode_encoded_words(&field.value).trim().to_string();
    }
    fields
}

fn first_header(fields: &[HeaderField], name: &str) -> Option<String> {
    fields
        .iter()
        .find(|field| field.name.eq_ignore_ascii_case(name))
        .map(|field| field.value.clone())
}

/// Collect all addresses from every occurrence of a header, in source order.
fn addresses(fields: &[HeaderField], name: &str) -> Vec<AddressView> {
    let mut result = Vec::new();
    for field in fields {
        if !field.name.eq_ignore_ascii_case(name) {
            continue;
        }
        for address in EmailAddress::parse_list(&field.value) {
            if address.address.is_empty() && address.display_name.is_empty() {
                continue;
            }
            result.push(AddressView {
                name: address.display_name,
                address: address.address,
            });
        }
    }
    result
}

/// Address columns of one message.
struct AddressFields {
    from: Vec<AddressView>,
    to: Vec<AddressView>,
    cc: Vec<AddressView>,
    bcc: Vec<AddressView>,
    reply_to: Vec<AddressView>,
}

fn address_fields(fields: &[HeaderField]) -> AddressFields {
    AddressFields {
        from: addresses(fields, "from"),
        to: addresses(fields, "to"),
        cc: addresses(fields, "cc"),
        bcc: addresses(fields, "bcc"),
        reply_to: addresses(fields, "reply-to"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::ArchiveIndex;
    use crate::progress::NoProgress;
    use crate::CancelToken;

    fn fixture(dir: &Path) -> (std::path::PathBuf, std::path::PathBuf) {
        let source = dir.join("mail.mbox");
        let message = "From a@b Thu Jan 01 00:00:00 2024\n\
            From: Alice <alice@example.com>\n\
            From: Second Sender <second@example.com>\n\
            To: Bob <bob@example.com>, carol@example.com\n\
            Cc: dave@example.com\n\
            Bcc: hidden@example.com\n\
            Reply-To: reply@example.com\n\
            Subject: =?UTF-8?B?SGVsbG8gV29ybGQ=?=\n\
            Date: Mon, 01 Jan 2024 10:00:00 +0000\n\
            Message-ID: <one@example.com>\n\
            X-Gmail-Labels: Inbox,Work\n\
            Content-Type: multipart/mixed; boundary=B\n\n\
            --B\nContent-Type: text/plain\n\nBody text\n\
            --B\nContent-Type: text/plain; name=note.txt\n\
            Content-Disposition: attachment; filename=note.txt\n\nhi\n\
            --B--\n\n";
        std::fs::write(&source, message).expect("write");
        (source, dir.join("cache"))
    }

    fn open(source: &Path, cache: &Path) -> ArchiveIndex {
        ArchiveIndex::open(
            source,
            cache,
            crate::identity::ArchiveId::new(1),
            crate::builder::IndexOptions::default(),
            &mut NoProgress,
            &CancelToken::new(),
        )
        .expect("index")
    }

    #[test]
    fn preview_reports_every_sender_recipient_and_header() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (source, cache) = fixture(dir.path());
        let index = open(&source, &cache);
        let preview = read_preview(&index, 0, ReadOptions::default()).expect("preview");

        assert_eq!(preview.from.len(), 2, "both From headers are preserved");
        assert_eq!(preview.from[0].address, "alice@example.com");
        assert_eq!(preview.from[1].address, "second@example.com");
        assert_eq!(preview.to.len(), 2);
        assert_eq!(preview.bcc.len(), 1);
        assert_eq!(preview.reply_to[0].address, "reply@example.com");
        assert_eq!(preview.subject, "Hello World");
        assert_eq!(preview.attachments.len(), 1);
        assert_eq!(preview.attachments[0].filename, "note.txt");
        assert!(!preview.raw_truncated);
        assert!(preview.headers.iter().any(|field| field.name == "Bcc"));
    }

    #[test]
    fn raw_pages_cover_the_whole_message_without_allocating_it() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (source, cache) = fixture(dir.path());
        let index = open(&source, &cache);
        let entry = index.entry(0).expect("entry");

        let mut offset = 0;
        let mut bytes = Vec::new();
        loop {
            let page = read_raw_page(&index, 0, offset, 32).expect("page");
            assert!(page.bytes.len() <= 32);
            bytes.extend_from_slice(&page.bytes);
            offset += page.bytes.len() as u64;
            if page.complete {
                break;
            }
        }
        assert_eq!(bytes.len() as u64, entry.length);
        assert!(String::from_utf8_lossy(&bytes).contains("Body text"));
    }

    #[test]
    fn an_oversized_preview_says_what_was_cut() {
        let dir = tempfile::tempdir().expect("tempdir");
        let source = dir.path().join("big.mbox");
        let mut data = b"From a@b Thu Jan 01 00:00:00 2024\nSubject: big\n\n".to_vec();
        data.extend(std::iter::repeat_n(b'x', 64 * 1024));
        std::fs::write(&source, &data).expect("write");
        let index = open(&source, &dir.path().join("cache"));

        let preview = read_preview(
            &index,
            0,
            ReadOptions {
                raw_budget: 64 * 1024,
                text_budget: 16 * 1024,
                header_budget: 1024,
            },
        )
        .expect("preview");
        assert!(preview.body_truncated);
        assert!(preview.text().len() <= 16 * 1024);
    }

    #[test]
    fn truncation_marks_an_attachment_list_incomplete() {
        let dir = tempfile::tempdir().expect("tempdir");
        let source = dir.path().join("m.mbox");
        let mut data = b"From a@b Thu Jan 01 00:00:00 2024\n\
            Subject: many\n\
            Content-Type: multipart/mixed; boundary=B\n\n--B\n\
            Content-Type: text/plain\n\nhello\n--B\n"
            .to_vec();
        data.extend(std::iter::repeat_n(b'x', 700 * 1024));
        data.extend_from_slice(
            b"\n--B\nContent-Type: application/pdf; name=a.pdf\n\
              Content-Disposition: attachment; filename=a.pdf\n\nDATA\n--B--\n",
        );
        std::fs::write(&source, &data).expect("write");
        let index = open(&source, &dir.path().join("cache"));

        let preview = read_preview(
            &index,
            0,
            ReadOptions {
                raw_budget: 64 * 1024,
                ..ReadOptions::default()
            },
        )
        .expect("preview");
        assert!(preview.raw_truncated);
        assert!(preview.attachments_incomplete);
    }
}

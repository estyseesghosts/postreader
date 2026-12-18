//! Readable message bodies from decoded MIME parts.
//!
//! The reader must not show raw RFC 822 source as if it were prose, and an
//! HTML-only message must still read as text. This module owns that choice:
//! a usable `text/plain` part wins, otherwise a decoded `text/html` part is
//! converted with a real HTML parser. It never touches an archive path, never
//! fetches a resource and never executes markup.
//!
//! Every limit here is explicit. Conversion input is bounded by the caller's
//! byte budget, the retained string is cut on a UTF-8 boundary, and a body that
//! cannot be presented is reported instead of replaced with the MIME envelope.

use mail_parser::Message;
use mail_parser::MessageParser;
use mail_parser::MimeHeaders;
use mail_parser::PartType;

/// Wrapping width handed to the HTML converter.
const BODY_WIDTH: usize = 100;

/// How much decoded HTML may be fed to the converter before it is refused.
const CONVERSION_INPUT_FACTOR: usize = 2;

/// Where the displayed text came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum BodySource {
    /// A decoded `text/plain` part.
    Plain,
    /// A decoded `text/html` part converted to text.
    Html,
    /// The message has no readable body.
    Empty,
    /// The HTML part is larger than the bounded conversion policy allows.
    TooLarge,
    /// The MIME parser could not decode the message.
    Unavailable,
}

/// One readable body and the provenance of its text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadableBody {
    /// Display text with LF line endings.
    pub text: String,
    /// Which part produced it.
    pub source: BodySource,
    /// Whether the text was cut to the byte budget.
    pub truncated: bool,
    /// What prevented presentation, when something did.
    pub error: Option<String>,
}

impl ReadableBody {
    fn empty(source: BodySource, error: Option<String>) -> Self {
        Self {
            text: String::new(),
            source,
            truncated: false,
            error,
        }
    }
}

/// Parse a raw MBOX message. The leading `From ` separator is not part of
/// RFC 822 and is skipped, matching the rest of the archive layer.
#[must_use]
pub fn parse(raw: &[u8]) -> Option<Message<'_>> {
    MessageParser::default().parse(skip_from_line(raw))
}

/// Pick the body a reader should show, within `budget` bytes.
#[must_use]
pub fn readable_body(message: &Message<'_>, budget: u64) -> ReadableBody {
    let budget = usize::try_from(budget).unwrap_or(usize::MAX);
    for part in message.text_bodies() {
        if let PartType::Text(text) = &part.body {
            if !text.trim().is_empty() {
                return finish(text.as_ref(), BodySource::Plain, budget);
            }
        }
    }
    for part in message.html_bodies() {
        if let PartType::Html(html) = &part.body {
            if html.trim().is_empty() {
                continue;
            }
            let limit = budget.saturating_mul(CONVERSION_INPUT_FACTOR);
            if html.len() > limit {
                return ReadableBody::empty(
                    BodySource::TooLarge,
                    Some(
                        "The HTML body is too large to convert within the preview \
                         budget. Use Raw Source or Save Full Body."
                            .to_string(),
                    ),
                );
            }
            match html2text::config::plain().string_from_read(html.as_bytes(), BODY_WIDTH) {
                Ok(converted) => return finish(&converted, BodySource::Html, budget),
                Err(error) => {
                    return ReadableBody::empty(
                        BodySource::Unavailable,
                        Some(format!("The HTML body could not be converted: {error}")),
                    )
                }
            }
        }
    }
    ReadableBody::empty(BodySource::Empty, None)
}

/// Attachment file names from the same decoded message, for a body search's
/// `filename:` terms.
#[must_use]
pub fn attachment_filenames(message: &Message<'_>) -> Vec<String> {
    message
        .attachments()
        .filter_map(|part| part.attachment_name().map(str::to_owned))
        .filter(|name| !name.is_empty())
        .collect()
}

fn finish(text: &str, source: BodySource, budget: usize) -> ReadableBody {
    let normalized = normalize_newlines(text);
    let (text, truncated) = truncate_bytes(normalized, budget);
    ReadableBody {
        text,
        source,
        truncated,
        error: None,
    }
}

/// Normalize CRLF and bare CR to LF without touching any other whitespace.
#[must_use]
pub fn normalize_newlines(text: &str) -> String {
    if !text.contains('\r') {
        return text.to_string();
    }
    let mut normalized = String::with_capacity(text.len());
    let mut characters = text.chars().peekable();
    while let Some(character) = characters.next() {
        if character == '\r' {
            if characters.peek() == Some(&'\n') {
                characters.next();
            }
            normalized.push('\n');
        } else {
            normalized.push(character);
        }
    }
    normalized
}

/// Cut a string to at most `budget` bytes on a character boundary.
#[must_use]
pub fn truncate_bytes(text: String, budget: usize) -> (String, bool) {
    if text.len() <= budget {
        return (text, false);
    }
    let mut end = budget;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    (text[..end].to_string(), true)
}

fn skip_from_line(data: &[u8]) -> &[u8] {
    let data = data.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(data);
    if !data.starts_with(b"From ") {
        return data;
    }
    match data.iter().position(|byte| *byte == b'\n') {
        Some(position) => &data[position + 1..],
        None => data,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(raw: &[u8]) -> ReadableBody {
        let message = parse(raw).expect("parses");
        readable_body(&message, 4 * 1024 * 1024)
    }

    #[test]
    fn plain_text_is_kept_exactly_even_with_angle_brackets() {
        let raw =
            b"Subject: plain\nContent-Type: text/plain; charset=utf-8\n\nHello <example> & world\n";
        let body = body(raw);
        assert_eq!(body.source, BodySource::Plain);
        assert_eq!(body.text, "Hello <example> & world\n");
    }

    #[test]
    fn html_only_is_converted_with_paragraphs_and_headings() {
        let raw = b"Subject: html\nContent-Type: text/html; charset=utf-8\n\n\
            <html><body><h1>Title</h1><p>Hello <b>world</b>.</p>\
            <ul><li>One</li><li>Two</li></ul>\
            <script>bad()</script><style>p{}</style></body></html>\n";
        let body = body(raw);
        assert_eq!(body.source, BodySource::Html);
        assert!(body.text.contains("Title"));
        assert!(body.text.contains("Hello world."));
        assert!(body.text.contains("One"));
        assert!(body.text.contains("Two"));
        assert!(!body.text.contains("<p>"));
        assert!(!body.text.contains("bad()"));
    }

    #[test]
    fn a_plain_alternative_wins_over_html() {
        let raw = b"Subject: alt\nContent-Type: multipart/alternative; boundary=B\n\n\
            --B\nContent-Type: text/plain\n\nplain version\n\
            --B\nContent-Type: text/html\n\n<p>html version</p>\n--B--\n";
        let body = body(raw);
        assert_eq!(body.source, BodySource::Plain);
        assert!(body.text.contains("plain version"));
        assert!(!body.text.contains("html version"));
    }

    #[test]
    fn quoted_printable_and_windows_1252_are_decoded() {
        let quoted = b"Subject: qp\nContent-Type: text/plain; charset=utf-8\n\
            Content-Transfer-Encoding: quoted-printable\n\nCaf=C3=A9 joined\n";
        assert_eq!(body(quoted).text, "Café joined\n");

        let mut windows = b"Subject: cp\nContent-Type: text/plain; charset=windows-1252\n\
            Content-Transfer-Encoding: 8bit\n\nCaf"
            .to_vec();
        windows.push(0xE9);
        windows.push(b'\n');
        assert_eq!(body(&windows).text, "Café\n");
    }

    #[test]
    fn base64_is_decoded_not_shown_as_payload() {
        let raw = b"Subject: b64\nContent-Type: text/plain; charset=utf-8\n\
            Content-Transfer-Encoding: base64\n\nSGVsbG8gYmFzZTY0IQ==\n";
        let body = body(raw);
        assert_eq!(body.text, "Hello base64!");
        assert!(!body.text.contains("SGVsbG8"));
    }

    #[test]
    fn line_endings_are_normalized_and_blank_lines_survive() {
        let raw = b"Subject: crlf\r\nContent-Type: text/plain\r\n\r\nfirst\r\n\r\nsecond\r\n";
        let body = body(raw);
        assert_eq!(body.text, "first\n\nsecond\n");
    }

    #[test]
    fn truncation_stops_on_a_utf8_boundary() {
        let raw = "Subject: long\nContent-Type: text/plain; charset=utf-8\n\n\
                   hééllo wörld"
            .as_bytes();
        let message = parse(raw).expect("parses");
        let body = readable_body(&message, 4);
        assert!(body.truncated);
        assert!(body.text.len() <= 4);
        assert!(body.text.is_char_boundary(body.text.len()));
        assert_eq!(body.text, "hé");
    }

    #[test]
    fn an_oversized_html_part_is_refused_instead_of_expanding() {
        let mut raw = b"Subject: big\nContent-Type: text/html\n\n<p>".to_vec();
        raw.extend(std::iter::repeat_n(b'x', 64));
        raw.extend_from_slice(b"</p>");
        let message = parse(&raw).expect("parses");
        let body = readable_body(&message, 8);
        assert_eq!(body.source, BodySource::TooLarge);
        assert!(body.text.is_empty());
        assert!(body.error.is_some());
    }

    #[test]
    fn a_forwarded_message_does_not_replace_the_outside_text() {
        let raw = b"Subject: fwd\nContent-Type: multipart/mixed; boundary=B\n\n\
            --B\nContent-Type: text/plain\n\nSee the forwarded note.\n\
            --B\nContent-Type: message/rfc822\n\n\
            Subject: inner\nContent-Type: text/plain\n\nInner body.\n\
            --B--\n";
        let body = body(raw);
        assert_eq!(body.source, BodySource::Plain);
        assert_eq!(body.text.trim_end(), "See the forwarded note.");
        assert!(!body.text.contains("Inner body."));
    }

    #[test]
    fn an_inline_cid_image_is_not_loaded_or_printed_as_a_resource() {
        let raw = b"Subject: related\nContent-Type: multipart/related; boundary=R\n\n\
            --R\nContent-Type: text/html\n\n<p>See <img src=\"cid:pic@example.com\"> the chart.</p>\n\
            --R\nContent-Type: image/png; name=\"pic.png\"\n\
            Content-ID: <pic@example.com>\n\
            Content-Disposition: inline; filename=\"pic.png\"\n\
            Content-Transfer-Encoding: base64\n\niVBORw0KGgo=\n--R--\n";
        let body = body(raw);
        assert_eq!(body.source, BodySource::Html);
        assert!(body.text.contains("See"));
        assert!(body.text.contains("the chart."));
        assert!(!body.text.contains("cid:"));
        assert!(!body.text.contains("iVBORw0KGgo"));
        let message = parse(raw).expect("parses");
        assert_eq!(attachment_filenames(&message), vec!["pic.png".to_string()]);
    }

    #[test]
    fn a_link_text_and_its_target_are_kept_as_a_restrained_footnote() {
        let raw = b"Subject: link\nContent-Type: text/html\n\n\
            <p>Read <a href=\"https://example.test/contract\">the note</a>.</p>\n";
        let body = body(raw);
        assert!(body.text.contains("Read [the note][1]."));
        assert!(body.text.contains("[1]: https://example.test/contract"));
    }

    #[test]
    fn a_malformed_message_is_reported_not_guessed() {
        let raw = b"not a message at all";
        let Some(message) = parse(raw) else {
            return;
        };
        let body = readable_body(&message, 4096);
        assert!(body.text.is_empty() || body.source != BodySource::Plain);
    }
}

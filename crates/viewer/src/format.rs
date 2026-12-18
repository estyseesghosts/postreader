//! Display formatting for table rows and the reader.

use chrono::DateTime;
use chrono::Utc;
use mbox_archive::Row;

/// Default date format, matching mboxShell's `general.date_format` default.
pub const DEFAULT_DATE_FORMAT: &str = "%Y-%m-%d %H:%M";

/// Format a date with a validated `strftime` pattern, falling back to the
/// default when the pattern cannot be rendered.
pub fn date_label(date: DateTime<Utc>, format: &str) -> String {
    use chrono::format::Item;
    use chrono::format::StrftimeItems;

    let invalid = StrftimeItems::new(format).any(|item| matches!(item, Item::Error));
    let format = if format.is_empty() || invalid {
        DEFAULT_DATE_FORMAT
    } else {
        format
    };
    date.format(format).to_string()
}

/// Human-readable byte count using binary units, as the status bar shows it.
pub fn size_label(bytes: u64) -> String {
    const UNITS: [&str; 6] = ["B", "KiB", "MiB", "GiB", "TiB", "PiB"];
    let mut value = bytes as f64;
    let mut unit = 0usize;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// The attachment indicator cell for `row`.
pub fn attachment_label(row: &Row) -> &'static str {
    if row.has_attachments {
        "\u{1F4CE}"
    } else {
        ""
    }
}

/// Sender column text: display name when present, address otherwise.
pub fn from_label(row: &Row) -> String {
    row.from_display()
}

/// Subject column text with control characters removed and runs of whitespace
/// collapsed, so a single-line table cell cannot be moved by the message text.
pub fn subject_label(row: &Row) -> String {
    single_line(&row.subject)
}

/// Join recipients for the optional To column.
pub fn to_label(row: &Row) -> String {
    row.to.join(", ")
}

/// Join labels for the optional label column.
pub fn labels_label(row: &Row) -> String {
    row.labels.join(", ")
}

/// Make one line of untrusted text safe for a single-line cell.
pub fn single_line(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last_space = false;
    for character in text.chars() {
        if is_bidi_control(character) {
            // Dropped, not replaced: they have no width and legitimate
            // right-to-left text is full of them.
            continue;
        }
        if character.is_control() || character.is_whitespace() {
            if !last_space {
                out.push(' ');
                last_space = true;
            }
            continue;
        }
        out.push(character);
        last_space = false;
    }
    out.trim().to_string()
}

/// Unicode bidirectional formatting characters, dropped from cells.
fn is_bidi_control(character: char) -> bool {
    matches!(
        character,
        '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn size_labels_use_binary_units() {
        assert_eq!(size_label(0), "0 B");
        assert_eq!(size_label(1023), "1023 B");
        assert_eq!(size_label(1024), "1.0 KiB");
        assert_eq!(size_label(1024 * 1024 * 3 / 2), "1.5 MiB");
    }

    #[test]
    fn single_line_removes_controls_and_collapses_space() {
        assert_eq!(single_line("a\r\nb\u{1b}[31m  c"), "a b [31m c");
        assert_eq!(single_line("invoice\u{202E}fdp.exe"), "invoicefdp.exe");
    }

    #[test]
    fn an_invalid_date_pattern_falls_back() {
        let date = Utc.with_ymd_and_hms(2024, 1, 2, 3, 4, 5).unwrap();
        assert_eq!(date_label(date, "%Q"), "2024-01-02 03:04");
        assert_eq!(date_label(date, "%Y"), "2024");
    }
}

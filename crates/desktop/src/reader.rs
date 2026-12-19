//! The message reader: metadata, body, headers, raw source and attachments.
//!
//! The reader never decodes anything itself. It receives a bounded
//! [`Preview`] from the archive session and keeps three documents (plain
//! text, full headers, raw source) so switching views does not rebuild a
//! formatted string each frame. Every document is a Silvestris
//! [`SelectableText`], which lays out only the visible lines.

use std::ops::Range;

use gpui::div;
use gpui::prelude::FluentBuilder;
use gpui::AnyElement;
use gpui::App;
use gpui::AppContext;
use gpui::ClipboardItem;
use gpui::Context;
use gpui::Entity;
use gpui::EventEmitter;
use gpui::FocusHandle;
use gpui::HighlightStyle;
use gpui::InteractiveElement;
use gpui::IntoElement;
use gpui::KeyDownEvent;
use gpui::ParentElement;
use gpui::Pixels;
use gpui::Render;
use gpui::SharedString;
use gpui::Styled;
use gpui::Subscription;
use gpui::Window;
use mbox_archive::preview::AddressView;
use mbox_archive::preview::AttachmentView;
use mbox_archive::preview::Preview;
use mbox_archive::preview::RawPage;
use mbox_archive::Row;
use mbox_viewer::format;
use silvestris::controls::Button;
use silvestris::controls::ControlSize;
use silvestris::controls::FindBar;
use silvestris::controls::FindBarEvent;
use silvestris::controls::FindMatches;
use silvestris::controls::LineWrap;
use silvestris::controls::Segment;
use silvestris::controls::SegmentedControl;
use silvestris::controls::SelectableText;
use silvestris::scaling;
use silvestris::ActiveTheme;

/// Bytes requested per raw-source page.
pub const RAW_PAGE: u32 = 128 * 1024;

/// Raw source kept in the reader before it asks the user for another page.
pub const RAW_LIMIT: usize = 2 * 1024 * 1024;

/// Most matches kept for in-message find; the count says when it is capped.
const MAX_MATCHES: usize = 5_000;

/// Which representation of the message is shown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum ReaderMode {
    /// Decoded plain text, or text derived from HTML.
    #[default]
    Plain,
    /// The unfolded source headers.
    Headers,
    /// The message source, paged.
    Raw,
}

impl ReaderMode {
    fn id(self) -> &'static str {
        match self {
            Self::Plain => "plain",
            Self::Headers => "headers",
            Self::Raw => "raw",
        }
    }
}

/// What the reader asks the window to do.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ReaderEvent {
    /// Ask for an attachment folder for one part.
    SaveAttachment {
        /// Message sequence.
        sequence: u64,
        /// MIME part identity.
        part_index: usize,
    },
    /// Ask for an attachment folder for every part of the message.
    SaveAllAttachments {
        /// Message sequence.
        sequence: u64,
    },
    /// Read the next raw-source page.
    RawPage {
        /// Message sequence.
        sequence: u64,
        /// Offset to read from.
        offset: u64,
    },
    /// Ask for a file to save the full decoded body into.
    SaveFullBody {
        /// Message sequence.
        sequence: u64,
    },
    /// Ask for a folder to export the message's sanitized HTML into.
    ExportHtml {
        /// Message sequence.
        sequence: u64,
    },
    /// Escape: return focus to the message list.
    Dismiss,
}

/// The reader pane.
pub struct ReaderView {
    body: Entity<SelectableText>,
    headers: Entity<SelectableText>,
    raw: Entity<SelectableText>,
    find: Entity<FindBar>,
    find_open: bool,
    matches: Vec<Range<usize>>,
    current: usize,
    capped: bool,
    preview: Option<Preview>,
    summary: Option<Row>,
    sequence: Option<u64>,
    loading: bool,
    error: Option<String>,
    mode: ReaderMode,
    wrap: LineWrap,
    details: bool,
    attachment: usize,
    raw_bytes: Vec<u8>,
    raw_complete: bool,
    raw_requested: bool,
    date_format: SharedString,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ReaderEvent> for ReaderView {}

impl ReaderView {
    /// Build the three documents and the find bar.
    pub fn new(window: &mut Window, date_format: SharedString, cx: &mut Context<Self>) -> Self {
        let body = cx.new(|cx| SelectableText::new("reader-body", "Message", "", cx));
        let headers = cx.new(|cx| SelectableText::new("reader-headers", "Headers", "", cx));
        let raw = cx.new(|cx| SelectableText::new("reader-raw", "Raw Source", "", cx));
        let find = cx.new(|cx| FindBar::new(window, cx));
        let mut subscriptions = Vec::new();
        subscriptions.push(cx.subscribe(&find, |reader, _, event: &FindBarEvent, cx| {
            reader.find_event(event, cx);
        }));
        Self {
            body,
            headers,
            raw,
            find,
            find_open: false,
            matches: Vec::new(),
            current: 0,
            capped: false,
            preview: None,
            summary: None,
            sequence: None,
            loading: false,
            error: None,
            mode: ReaderMode::Plain,
            wrap: LineWrap::Word,
            details: false,
            attachment: 0,
            raw_bytes: Vec::new(),
            raw_complete: false,
            raw_requested: false,
            date_format,
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        }
    }

    /// The message the reader is showing.
    #[must_use]
    pub fn sequence(&self) -> Option<u64> {
        self.sequence
    }

    /// The representation currently shown.
    #[must_use]
    pub fn mode(&self) -> ReaderMode {
        self.mode
    }

    /// Whether the reader is still waiting for its preview.
    #[must_use]
    pub fn is_loading(&self) -> bool {
        self.loading
    }

    /// The preview, once loaded.
    #[must_use]
    pub fn preview(&self) -> Option<&Preview> {
        self.preview.as_ref()
    }

    /// Start showing `sequence`, with the row's metadata visible immediately.
    pub fn begin(&mut self, sequence: u64, row: Option<&Row>, cx: &mut Context<Self>) {
        if self.sequence == Some(sequence) && self.preview.is_some() {
            return;
        }
        let same_message = self.sequence == Some(sequence);
        self.sequence = Some(sequence);
        self.summary = row.cloned();
        self.error = None;
        self.loading = true;
        self.matches.clear();
        self.current = 0;
        self.capped = false;
        self.find_open = false;
        self.attachment = 0;
        self.raw_requested = false;
        if !same_message {
            self.preview = None;
            self.raw_bytes.clear();
            self.raw_complete = false;
            self.mode = ReaderMode::Plain;
        }
        self.body.update(cx, |body, cx| body.set_text("", cx));
        if !same_message {
            self.headers
                .update(cx, |headers, cx| headers.set_text("", cx));
            self.raw.update(cx, |raw, cx| raw.set_text("", cx));
        }
        self.find.update(cx, |find, cx| {
            find.set_matches(FindMatches::Idle, cx);
        });
        cx.notify();
    }

    /// Apply a decoded preview when it still belongs to the shown message.
    pub fn show(&mut self, sequence: u64, preview: Preview, cx: &mut Context<Self>) {
        if self.sequence != Some(sequence) {
            return;
        }
        self.loading = false;
        self.error = None;
        self.body
            .update(cx, |body, cx| body.set_text(preview.text().to_owned(), cx));
        let headers = header_text(&preview);
        self.headers
            .update(cx, |view, cx| view.set_text(headers, cx));
        self.preview = Some(preview);
        self.attachment = 0;
        self.apply_wrap(cx);
        self.recompute_matches(cx);
        if self.mode == ReaderMode::Raw {
            self.ensure_raw(cx);
        }
        cx.notify();
    }

    /// Report a preview that could not be read.
    pub fn fail(&mut self, sequence: u64, message: String, cx: &mut Context<Self>) {
        if self.sequence != Some(sequence) {
            return;
        }
        self.loading = false;
        self.error = Some(message);
        cx.notify();
    }

    /// Append one raw-source page.
    pub fn append_raw(&mut self, sequence: u64, page: RawPage, cx: &mut Context<Self>) {
        if self.sequence != Some(sequence) {
            return;
        }
        if page.offset == 0 {
            self.raw_bytes.clear();
        }
        let room = RAW_LIMIT.saturating_sub(self.raw_bytes.len());
        let keep = page.bytes.len().min(room);
        self.raw_bytes.extend_from_slice(&page.bytes[..keep]);
        self.raw_complete = page.complete;
        self.raw_requested = false;
        self.render_raw(cx);
        cx.notify();
    }

    /// Reapply theme-derived highlight colours after a live theme switch.
    pub fn theme_changed(&mut self, cx: &mut Context<Self>) {
        if !self.matches.is_empty() {
            self.apply_highlights(cx);
        }
        cx.notify();
    }

    /// Switch the representation.
    pub fn set_mode(&mut self, mode: ReaderMode, cx: &mut Context<Self>) {
        if self.mode == mode {
            return;
        }
        self.mode = mode;
        if mode == ReaderMode::Raw {
            self.ensure_raw(cx);
        }
        self.recompute_matches(cx);
        cx.notify();
    }

    /// Toggle whitespace-preserving wrapping.
    pub fn toggle_wrap(&mut self, cx: &mut Context<Self>) {
        self.wrap = if self.wrap == LineWrap::Word {
            LineWrap::None
        } else {
            LineWrap::Word
        };
        self.apply_wrap(cx);
        cx.notify();
    }

    /// Show or hide the detail section.
    pub fn toggle_details(&mut self, cx: &mut Context<Self>) {
        self.details = !self.details;
        cx.notify();
    }

    /// Open the in-message find bar.
    pub fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find_open = true;
        let find = self.find.clone();
        find.update(cx, |find, cx| find.focus_find(window, cx));
        cx.notify();
    }

    /// The currently selected attachment.
    #[must_use]
    pub fn selected_attachment(&self) -> Option<&AttachmentView> {
        let preview = self.preview.as_ref()?;
        preview.attachments.get(self.attachment)
    }

    /// Ask for the next raw page, when the reader needs one.
    pub fn next_raw_request(&mut self) -> Option<(u64, u64)> {
        if self.mode != ReaderMode::Raw || self.raw_requested || self.raw_complete {
            return None;
        }
        let sequence = self.sequence?;
        if self.raw_bytes.len() >= RAW_LIMIT {
            return None;
        }
        let offset = self.raw_bytes.len() as u64;
        self.raw_requested = true;
        Some((sequence, offset))
    }

    /// Empty the reader, for a closed archive.
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.sequence = None;
        self.preview = None;
        self.summary = None;
        self.loading = false;
        self.error = None;
        self.matches.clear();
        self.current = 0;
        self.capped = false;
        self.find_open = false;
        self.raw_bytes.clear();
        self.raw_complete = false;
        self.raw_requested = false;
        self.attachment = 0;
        for document in [&self.body, &self.headers, &self.raw] {
            document.update(cx, |document, cx| document.set_text("", cx));
        }
        self.find
            .update(cx, |find, cx| find.set_matches(FindMatches::Idle, cx));
        cx.notify();
    }

    /// Report that the next raw page could not be read, so a later request can
    /// try again instead of waiting forever.
    pub fn fail_raw(&mut self, cx: &mut Context<Self>) {
        self.raw_requested = false;
        cx.notify();
    }

    fn ensure_raw(&mut self, cx: &mut Context<Self>) {
        if self.raw_bytes.is_empty() && !self.raw_complete && self.preview.is_some() {
            if let Some(sequence) = self.sequence {
                self.raw_requested = true;
                cx.emit(ReaderEvent::RawPage {
                    sequence,
                    offset: 0,
                });
            }
        }
    }

    fn render_raw(&mut self, cx: &mut Context<Self>) {
        let text = String::from_utf8_lossy(&self.raw_bytes).into_owned();
        self.raw.update(cx, |raw, cx| raw.set_text(text, cx));
    }

    fn apply_wrap(&mut self, cx: &mut Context<Self>) {
        let wrap = self.wrap;
        for document in [&self.body, &self.headers, &self.raw] {
            document.update(cx, |document, cx| document.set_wrap(wrap, cx));
        }
    }

    fn document(&self) -> &Entity<SelectableText> {
        match self.mode {
            ReaderMode::Plain => &self.body,
            ReaderMode::Headers => &self.headers,
            ReaderMode::Raw => &self.raw,
        }
    }

    fn find_event(&mut self, event: &FindBarEvent, cx: &mut Context<Self>) {
        match event {
            FindBarEvent::QueryChanged(_) => {
                self.current = 0;
                self.recompute_matches(cx);
            }
            FindBarEvent::Next => {
                if !self.matches.is_empty() {
                    self.current = (self.current + 1) % self.matches.len();
                    self.select_current(cx);
                }
            }
            FindBarEvent::Previous => {
                if !self.matches.is_empty() {
                    self.current = if self.current == 0 {
                        self.matches.len() - 1
                    } else {
                        self.current - 1
                    };
                    self.select_current(cx);
                }
            }
            FindBarEvent::Done => {
                self.find_open = false;
                self.clear_highlights(cx);
                cx.emit(ReaderEvent::Dismiss);
                cx.notify();
            }
            FindBarEvent::Replace { .. } | FindBarEvent::ReplaceAll { .. } => {}
            _ => {}
        }
    }

    fn query(&self, cx: &Context<Self>) -> String {
        self.find.read(cx).query(cx).to_string()
    }

    fn recompute_matches(&mut self, cx: &mut Context<Self>) {
        let query = self.query(cx);
        self.matches.clear();
        self.capped = false;
        if query.is_empty() {
            self.clear_highlights(cx);
            self.find.update(cx, |find, cx| {
                find.set_matches(FindMatches::Idle, cx);
            });
            cx.notify();
            return;
        }
        let text = self.document().read(cx).text().to_owned();
        let (needle, haystack) = if text.is_ascii() && query.is_ascii() {
            (query.to_ascii_lowercase(), text.to_ascii_lowercase())
        } else {
            (query, text)
        };
        if !needle.is_empty() {
            for (offset, _) in haystack.match_indices(&needle) {
                self.matches.push(offset..offset + needle.len());
                if self.matches.len() >= MAX_MATCHES {
                    self.capped = true;
                    break;
                }
            }
        }
        if self.current >= self.matches.len() {
            self.current = 0;
        }
        let total = self.matches.len();
        self.find.update(cx, |find, cx| {
            find.set_matches(
                if total == 0 {
                    FindMatches::NotFound
                } else {
                    FindMatches::Found {
                        total,
                        current: Some(self.current),
                    }
                },
                cx,
            );
        });
        self.apply_highlights(cx);
        if total > 0 {
            self.select_current(cx);
        }
        cx.notify();
    }

    fn apply_highlights(&self, cx: &mut Context<Self>) {
        let theme = cx.theme().clone();
        let style = HighlightStyle {
            background_color: Some(silvestris::convert::hsla(theme.controls.field.selection)),
            ..HighlightStyle::default()
        };
        let spans: Vec<(Range<usize>, HighlightStyle)> = self
            .matches
            .iter()
            .cloned()
            .map(|range| (range, style))
            .collect();
        let document = self.document().clone();
        document.update(cx, |document, cx| {
            document.set_highlights(spans, cx);
        });
    }

    fn clear_highlights(&self, cx: &mut Context<Self>) {
        let document = self.document().clone();
        document.update(cx, |document, cx| {
            document.set_highlights(Vec::new(), cx);
        });
    }

    fn select_current(&self, cx: &mut Context<Self>) {
        if let Some(range) = self.matches.get(self.current).cloned() {
            let document = self.document().clone();
            document.update(cx, |document, cx| document.select_range(range, cx));
        }
    }

    fn dismiss(&mut self, cx: &mut Context<Self>) {
        self.find_open = false;
        self.clear_highlights(cx);
        cx.emit(ReaderEvent::Dismiss);
        cx.notify();
    }

    fn metadata(&self) -> Option<&Preview> {
        self.preview.as_ref()
    }

    fn summary_subject(&self) -> SharedString {
        if let Some(preview) = &self.preview {
            return SharedString::from(preview.subject.clone());
        }
        if let Some(row) = &self.summary {
            return SharedString::from(format::subject_label(row));
        }
        SharedString::from("No message selected")
    }

    fn address_lines(&self) -> Vec<(String, String)> {
        let Some(preview) = &self.preview else {
            if let Some(row) = &self.summary {
                return vec![("From".into(), format::from_label(row))];
            }
            return Vec::new();
        };
        let mut lines = Vec::new();
        for (label, addresses) in [
            ("From", &preview.from),
            ("To", &preview.to),
            ("Cc", &preview.cc),
            ("Bcc", &preview.bcc),
            ("Reply-To", &preview.reply_to),
        ] {
            if !addresses.is_empty() {
                lines.push((label.to_string(), addresses_text(addresses)));
            }
        }
        lines
    }

    fn header_actions(&self, cx: &mut Context<Self>) -> AnyElement {
        let scale = scaling::effective(cx);
        let theme = cx.theme().clone();
        let mut row = div().flex().items_center().gap(scale.ui_px(6.));
        let segmented = SegmentedControl::new(
            "reader-mode",
            "Message view",
            vec![
                Segment::new("plain", "Plain Text"),
                Segment::new("headers", "Full Headers"),
                Segment::new("raw", "Raw Source"),
            ],
        )
        .size(ControlSize::Small)
        .selected(self.mode.id())
        .on_select(cx.listener(|reader, id: &SharedString, _, cx| {
            let mode = match id.as_ref() {
                "headers" => ReaderMode::Headers,
                "raw" => ReaderMode::Raw,
                _ => ReaderMode::Plain,
            };
            reader.set_mode(mode, cx);
        }));
        row = row.child(segmented).child(
            Button::new("reader-find", "Find")
                .size(ControlSize::Small)
                .on_click(cx.listener(|reader, _, window, cx| reader.open_find(window, cx))),
        );
        row = row.child(
            Button::new(
                "reader-wrap",
                if self.wrap == LineWrap::Word {
                    "No Wrap"
                } else {
                    "Wrap"
                },
            )
            .size(ControlSize::Small)
            .on_click(cx.listener(|reader, _, _, cx| reader.toggle_wrap(cx))),
        );
        row = row.child(
            Button::new(
                "reader-details",
                if self.details {
                    "Hide Details"
                } else {
                    "Details"
                },
            )
            .size(ControlSize::Small)
            .on_click(cx.listener(|reader, _, _, cx| reader.toggle_details(cx))),
        );
        let html_present = self
            .preview
            .as_ref()
            .is_some_and(|preview| preview.html_present);
        if html_present {
            row = row.child(
                Button::new("reader-html", "Export HTML\u{2026}")
                    .size(ControlSize::Small)
                    .on_click(cx.listener(|reader, _, _, cx| {
                        if let Some(sequence) = reader.sequence {
                            cx.emit(ReaderEvent::ExportHtml { sequence });
                        }
                    })),
            );
        }
        let body_truncated = self
            .preview
            .as_ref()
            .is_some_and(|preview| preview.body_truncated);
        if body_truncated {
            row = row.child(
                Button::new("reader-save-body", "Save Full Body\u{2026}")
                    .size(ControlSize::Small)
                    .on_click(cx.listener(|reader, _, _, cx| {
                        if let Some(sequence) = reader.sequence {
                            cx.emit(ReaderEvent::SaveFullBody { sequence });
                        }
                    })),
            );
        }
        row.text_color(silvestris::convert::hsla(theme.colors.text))
            .into_any_element()
    }

    fn details_section(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let mut lines: Vec<(String, String)> = Vec::new();
        if let Some(preview) = &self.preview {
            if !preview.labels.is_empty() {
                lines.push(("Labels".into(), preview.labels.join(", ")));
            }
            lines.push(("Size".into(), format::size_label(preview.size)));
            if let Some(raw) = &preview.date_raw {
                lines.push(("Date header".into(), raw.clone()));
            }
            if !preview.message_id.is_empty() {
                lines.push(("Message-ID".into(), preview.message_id.clone()));
            }
            lines.push((
                "Headers".into(),
                format!("{} fields", preview.headers.len()),
            ));
        }
        let scale = scaling::effective(cx);
        let mut column = div()
            .flex()
            .flex_col()
            .gap(scale.ui_px(3.))
            .p(scale.ui_px(10.));
        for (label, value) in lines {
            column = column.child(
                div()
                    .flex()
                    .gap(scale.ui_px(8.))
                    .child(
                        div()
                            .w(scale.ui_px(90.))
                            .flex_none()
                            .text_color(silvestris::convert::hsla(theme.colors.text_secondary))
                            .child(label),
                    )
                    .child(div().flex_1().child(value)),
            );
        }
        let copy_headers = Button::new("reader-copy-headers", "Copy Full Headers")
            .size(ControlSize::Small)
            .on_click(cx.listener(|reader, _, _, cx| {
                if let Some(preview) = &reader.preview {
                    cx.write_to_clipboard(ClipboardItem::new_string(header_text(preview)));
                }
            }));
        let copy_addresses = Button::new("reader-copy-addresses", "Copy Addresses")
            .size(ControlSize::Small)
            .on_click(cx.listener(|reader, _, _, cx| {
                let text = reader
                    .address_lines()
                    .into_iter()
                    .map(|(label, value)| format!("{label}: {value}"))
                    .collect::<Vec<_>>()
                    .join("\n");
                if !text.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
            }));
        div()
            .flex_none()
            .border_b_1()
            .border_color(silvestris::convert::hsla(theme.colors.separator))
            .child(column)
            .child(
                div()
                    .flex()
                    .gap(scale.ui_px(6.))
                    .px(scale.ui_px(10.))
                    .pb(scale.ui_px(8.))
                    .child(copy_headers)
                    .child(copy_addresses),
            )
            .into_any_element()
    }

    fn attachment_section(&self, cx: &mut Context<Self>) -> AnyElement {
        let scale = scaling::effective(cx);
        let theme = cx.theme().clone();
        let Some(preview) = &self.preview else {
            return div().into_any_element();
        };
        if preview.attachments.is_empty() && !preview.attachments_incomplete {
            return div().into_any_element();
        }
        let text = silvestris::convert::hsla(theme.colors.text);
        let secondary = silvestris::convert::hsla(theme.colors.text_secondary);
        let mut rows = div().flex().flex_col();
        for (index, attachment) in preview.attachments.iter().enumerate() {
            let selected = index == self.attachment;
            let size = attachment
                .size
                .map(format::size_label)
                .unwrap_or_else(|| "size unknown".into());
            let mut row = div()
                .flex()
                .items_center()
                .gap(scale.ui_px(8.))
                .h(scale.ui_px(theme.metrics.table_row_height))
                .px(scale.ui_px(8.))
                .text_size(scale.font_px(theme.type_.size_view))
                .text_color(text)
                .when(selected, |row| {
                    row.bg(silvestris::convert::hsla(theme.controls.field.selection))
                })
                .hover(|row| row.bg(silvestris::convert::hsla(theme.colors.row_alternate)))
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(move |reader, _, _, cx| {
                        reader.attachment = index;
                        cx.notify();
                    }),
                )
                .child(div().flex_1().truncate().child(attachment.filename.clone()))
                .child(
                    div()
                        .flex_none()
                        .text_color(secondary)
                        .child(attachment.content_type.clone()),
                )
                .child(div().flex_none().text_color(secondary).child(size));
            if attachment.inline {
                row = row.child(div().flex_none().text_color(secondary).child("inline"));
            }
            rows = rows.child(row);
        }
        let selected = self.selected_attachment().cloned();
        let save = selected.as_ref().map(|attachment| {
            let part_index = attachment.part_index;
            Button::new("reader-save-attachment", "Save Attachment\u{2026}")
                .size(ControlSize::Small)
                .on_click(cx.listener(move |reader, _, _, cx| {
                    if let Some(sequence) = reader.sequence {
                        cx.emit(ReaderEvent::SaveAttachment {
                            sequence,
                            part_index,
                        });
                    }
                }))
        });
        let save_all = Button::new("reader-save-all", "Save All Attachments\u{2026}")
            .size(ControlSize::Small)
            .on_click(cx.listener(|reader, _, _, cx| {
                if let Some(sequence) = reader.sequence {
                    cx.emit(ReaderEvent::SaveAllAttachments { sequence });
                }
            }));
        let copy_name = selected.as_ref().map(|attachment| {
            let name = attachment.filename.clone();
            Button::new("reader-copy-attachment", "Copy Name")
                .size(ControlSize::Small)
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(name.clone()));
                }))
        });
        let mut warning = div().flex().flex_col();
        if preview.attachments_incomplete {
            warning = warning.child(
                div()
                    .px(scale.ui_px(8.))
                    .pb(scale.ui_px(4.))
                    .text_size(scale.font_px(theme.type_.size_small))
                    .text_color(silvestris::convert::hsla(theme.colors.text_secondary))
                    .child("The message was truncated; the attachment list may be incomplete."),
            );
        }
        div()
            .flex_none()
            .border_t_1()
            .border_color(silvestris::convert::hsla(theme.colors.separator))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(scale.ui_px(6.))
                    .px(scale.ui_px(8.))
                    .py(scale.ui_px(4.))
                    .child(
                        div()
                            .flex_1()
                            .text_size(scale.font_px(theme.type_.size_small))
                            .text_color(secondary)
                            .child(format!(
                                "{} attachment{}",
                                preview.attachments.len(),
                                if preview.attachments.len() == 1 {
                                    ""
                                } else {
                                    "s"
                                }
                            )),
                    )
                    .children(save)
                    .child(save_all)
                    .children(copy_name),
            )
            .child(warning)
            .child(div().max_h(scale.ui_px(140.)).overflow_hidden().child(rows))
            .into_any_element()
    }

    fn warnings(&self, cx: &Context<Self>) -> AnyElement {
        let scale = scaling::effective(cx);
        let theme = cx.theme().clone();
        let Some(preview) = &self.preview else {
            return div().into_any_element();
        };
        let mut warnings = Vec::new();
        if preview.body_truncated {
            warnings.push("The message body was truncated at the preview budget.");
        }
        if preview.headers_truncated {
            warnings.push("The header block was truncated.");
        }
        if preview.raw_truncated {
            warnings.push("The message is larger than the raw preview budget.");
        }
        if let Some(error) = &preview.body_error {
            warnings.push(error.as_str());
        }
        if let Some(error) = &preview.decode_error {
            warnings.push(error.as_str());
        }
        if self.mode == ReaderMode::Raw && !self.raw_complete && self.raw_bytes.len() >= RAW_LIMIT {
            warnings.push("Showing the first 2 MiB of the source; the message is larger.");
        }
        if warnings.is_empty() {
            return div().into_any_element();
        }
        let mut strip = div()
            .flex()
            .flex_col()
            .px(scale.ui_px(12.))
            .py(scale.ui_px(4.));
        for warning in warnings {
            strip = strip.child(
                div()
                    .text_size(scale.font_px(theme.type_.size_small))
                    .text_color(silvestris::convert::hsla(theme.colors.text_secondary))
                    .child(warning.to_string()),
            );
        }
        strip.into_any_element()
    }
}

impl Render for ReaderView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let scale = scaling::effective(cx);
        let theme = cx.theme().clone();
        let subject = self.summary_subject();
        let address_lines = self.address_lines();
        let mut header = div()
            .flex()
            .flex_col()
            .gap(scale.ui_px(3.))
            .px(scale.ui_px(12.))
            .pt(scale.ui_px(10.))
            .pb(scale.ui_px(6.));
        header = header.child(
            div()
                .text_size(scale.font_px(15.))
                .text_color(silvestris::convert::hsla(theme.colors.text))
                .child(subject),
        );
        for (label, value) in address_lines {
            header = header.child(
                div()
                    .flex()
                    .gap(scale.ui_px(8.))
                    .text_size(scale.font_px(theme.type_.size_view))
                    .child(
                        div()
                            .w(scale.ui_px(60.))
                            .flex_none()
                            .text_color(silvestris::convert::hsla(theme.colors.text_secondary))
                            .child(label),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_color(silvestris::convert::hsla(theme.colors.text))
                            .child(value),
                    ),
            );
        }
        if let Some(preview) = self.metadata() {
            if let Some(date) = preview.date {
                header = header.child(
                    div()
                        .flex()
                        .gap(scale.ui_px(8.))
                        .text_size(scale.font_px(theme.type_.size_view))
                        .child(
                            div()
                                .w(scale.ui_px(60.))
                                .flex_none()
                                .text_color(silvestris::convert::hsla(theme.colors.text_secondary))
                                .child("Date"),
                        )
                        .child(
                            div()
                                .flex_1()
                                .text_color(silvestris::convert::hsla(theme.colors.text))
                                .child(format::date_label(date, &self.date_format)),
                        ),
                );
            }
        }
        let actions = self.header_actions(cx);
        let details = self.details.then(|| self.details_section(cx));
        let find_open = self.find_open;
        let find = self.find.clone();
        let cap_notice = (self.capped).then(|| {
            div()
                .px(scale.ui_px(8.))
                .text_size(scale.font_px(theme.type_.size_small))
                .text_color(silvestris::convert::hsla(theme.colors.text_secondary))
                .child(format!("Showing the first {MAX_MATCHES} matches"))
        });
        let loading = self.loading;
        let error = self.error.clone();
        let document = self.document().clone();
        let warnings = self.warnings(cx);
        let attachments = self.attachment_section(cx);
        let focused = self.focus.contains_focused(window, cx);
        let reader_focus = self.focus.clone();
        let content = div()
            .size_full()
            .flex()
            .flex_col()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|reader, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" && !reader.find_open {
                    reader.dismiss(cx);
                }
            }))
            .bg(silvestris::convert::hsla(theme.colors.content))
            .child(
                header
                    .child(div().pt(scale.ui_px(6.)).child(actions))
                    .when_some(details, |header, details| header.child(details)),
            )
            .when(find_open, |pane| {
                pane.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(scale.ui_px(6.))
                        .px(scale.ui_px(8.))
                        .pb(scale.ui_px(4.))
                        .child(div().flex_1().child(find))
                        .when_some(cap_notice, |row, notice| row.child(notice)),
                )
            })
            .child(warnings)
            .child(
                div()
                    .id("reader-document")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .when(focused && reader_focus.is_focused(window), |area| {
                        area.child(div())
                    })
                    .child(document),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(scale.font_px(theme.type_.size_small))
                    .text_color(silvestris::convert::hsla(theme.colors.text_secondary))
                    .child(if loading {
                        "Loading the message\u{2026}".to_string()
                    } else {
                        error.unwrap_or_default()
                    })
                    .into_any_element(),
            )
            .child(attachments)
            .into_any_element();
        scaling::content_root(window, cx).child(content)
    }
}

/// `Name <address>` joined for a header line.
fn addresses_text(addresses: &[AddressView]) -> String {
    addresses
        .iter()
        .map(AddressView::display)
        .collect::<Vec<_>>()
        .join(", ")
}

/// The unfolded headers as one document, in source order.
fn header_text(preview: &Preview) -> String {
    let mut text = String::new();
    for header in &preview.headers {
        text.push_str(&header.name);
        text.push_str(": ");
        text.push_str(&header.value);
        text.push('\n');
    }
    text
}

/// The reader's own key bindings need a context name.
pub const CONTEXT: &str = "MboxReaderPane";

/// Baseline width the reader asks its parent for, before application scale.
pub const PREFERRED_WIDTH: f32 = 420.0;

/// The reader's preferred width at the current interface scale.
pub fn preferred_width(cx: &App) -> Pixels {
    scaling::effective(cx).ui_px(PREFERRED_WIDTH)
}

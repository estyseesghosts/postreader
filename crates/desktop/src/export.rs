//! The Export sheet: format, options, destination and a frozen scope.
//!
//! The dialog never formats a message. It collects an [`ExportOptions`] and a
//! destination, then emits one [`ExportEvent::Run`]; the window starts the
//! job on the archive's background lane, where progress and cancellation
//! already live.

use std::path::PathBuf;
use std::rc::Rc;

use gpui::div;
use gpui::prelude::FluentBuilder;
use gpui::AnyElement;
use gpui::AppContext;
use gpui::Context;
use gpui::Entity;
use gpui::EventEmitter;
use gpui::IntoElement;
use gpui::ParentElement;
use gpui::Render;
use gpui::Styled;
use gpui::Window;
use mbox_archive::ExportFormat;
use mbox_archive::ExportNaming;
use mbox_archive::ExportOptions;
use mbox_archive::ExportScope;
use mbox_archive::HtmlExportOptions;
use silvestris::controls::Button;
use silvestris::controls::CheckState;
use silvestris::controls::Checkbox;
use silvestris::controls::ControlSize;
use silvestris::controls::RadioGroup;
use silvestris::controls::RadioOption;
use silvestris::controls::TextField;
use silvestris::file_panel::OpenPanel;
use silvestris::file_panel::SavePanel;
use silvestris::file_panel::StdFsProvider;
use silvestris::modal::ModalResult;
use silvestris::modal::ModalSession;
use silvestris::scaling;
use silvestris::sheet;
use silvestris::ActiveTheme;

/// What the dialog asks the window to do.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum ExportEvent {
    /// Start this export and close the sheet.
    Run {
        /// The frozen scope.
        scope: ExportScope,
        /// The chosen options.
        options: ExportOptions,
        /// The confirmed destination.
        destination: PathBuf,
    },
}

/// The formats in the order the radio group shows them.
const FORMATS: [(ExportFormat, &str); 6] = [
    (ExportFormat::Eml, "EML (one message per file)"),
    (ExportFormat::Csv, "CSV (one spreadsheet)"),
    (ExportFormat::Text, "Text (one file per message)"),
    (ExportFormat::Html, "HTML (sanitized page per message)"),
    (ExportFormat::Mbox, "MBOX (one mailbox file)"),
    (ExportFormat::Maildir, "Maildir (one mailbox directory)"),
];

/// A frozen scope and its description, shown above the options.
pub struct ExportDialog {
    scope: ExportScope,
    description: String,
    format_index: usize,
    naming_index: usize,
    quoted_printable: bool,
    csv_separator: String,
    html_inline: bool,
    html_remote: bool,
    html_raw: bool,
    destination: Option<PathBuf>,
    error: Option<String>,
    session: Entity<ModalSession>,
    separator: Entity<TextField>,
}

impl EventEmitter<ExportEvent> for ExportDialog {}

impl ExportDialog {
    /// Build the dialog for one frozen scope.
    pub fn new(
        window: &mut Window,
        scope: ExportScope,
        description: String,
        naming: ExportNaming,
        csv_separator: char,
        session: Entity<ModalSession>,
        cx: &mut Context<Self>,
    ) -> Self {
        let naming_index = match naming {
            ExportNaming::DateSubject => 0,
            ExportNaming::Sequence { .. } => 1,
            // The radio group only has those two entries. An unknown
            // naming scheme falls back to the default, which is the first.
            _ => 0,
        };
        let separator = cx.new(|cx| {
            let mut field = TextField::new(window, cx);
            field.set_size(ControlSize::Small, cx);
            field.set_label("CSV separator", cx);
            field.set_text(csv_separator.to_string(), cx);
            field
        });
        Self {
            scope,
            description,
            format_index: 0,
            naming_index,
            quoted_printable: false,
            csv_separator: csv_separator.to_string(),
            html_inline: true,
            html_remote: false,
            html_raw: false,
            destination: None,
            error: None,
            session,
            separator,
        }
    }

    fn format(&self) -> ExportFormat {
        FORMATS[self.format_index].0
    }

    fn suggested_name(&self) -> &'static str {
        match self.format() {
            ExportFormat::Csv => "messages.csv",
            ExportFormat::Mbox => "archive.mbox",
            ExportFormat::Eml => "messages",
            ExportFormat::Text => "messages",
            ExportFormat::Html => "messages",
            ExportFormat::Maildir => "Maildir",
            // An unknown format writes a directory of files, so reuse the
            // directory-style name instead of claiming a file extension.
            _ => "messages",
        }
    }

    fn choose_destination(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let provider = Rc::new(StdFsProvider::new());
        if self.format().writes_file() {
            let allowed: Vec<&str> = match self.format() {
                ExportFormat::Csv => vec!["csv"],
                ExportFormat::Mbox => vec!["mbox", "mbx"],
                _ => Vec::new(),
            };
            SavePanel::new(provider)
                .name(self.suggested_name())
                .confirmation_label("Export")
                .allowed_types(allowed)
                .on_finish({
                    let dialog = cx.entity();
                    move |outcome, cx| {
                        let Some(path) = outcome.first_path().cloned() else {
                            return;
                        };
                        dialog.update(cx, |dialog, cx| {
                            dialog.destination = Some(path);
                            dialog.error = None;
                            cx.notify();
                        });
                    }
                })
                .run_modal(window, cx);
        } else {
            OpenPanel::new(provider)
                .title("Export To")
                .allows_multiple(false)
                .can_choose_files(false)
                .can_choose_directories(true)
                .on_finish({
                    let dialog = cx.entity();
                    move |outcome, cx| {
                        let Some(path) = outcome.paths.first().cloned() else {
                            return;
                        };
                        dialog.update(cx, |dialog, cx| {
                            dialog.destination = Some(path);
                            dialog.error = None;
                            cx.notify();
                        });
                    }
                })
                .run_modal(window, cx);
        }
    }

    fn options(&self) -> ExportOptions {
        ExportOptions {
            format: self.format(),
            naming: if self.naming_index == 0 {
                ExportNaming::DateSubject
            } else {
                ExportNaming::Sequence { start: 1, width: 0 }
            },
            quoted_printable: self.quoted_printable,
            csv_separator: self
                .csv_separator
                .chars()
                .next()
                .filter(|separator| !separator.is_control())
                .unwrap_or(','),
            html: HtmlExportOptions {
                raw: self.html_raw,
                allow_remote_images: self.html_remote,
                inline_images: self.html_inline,
            },
            replace_existing: true,
        }
    }

    fn run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(destination) = self.destination.clone() else {
            self.error = Some("Choose a destination first.".into());
            cx.notify();
            return;
        };
        if destination.as_os_str().is_empty() {
            self.error = Some("Choose a destination first.".into());
            cx.notify();
            return;
        }
        if self.format().writes_file() && destination.is_dir() {
            self.error = Some("This format writes one file; choose a file name.".into());
            cx.notify();
            return;
        }
        cx.emit(ExportEvent::Run {
            scope: self.scope.clone(),
            options: self.options(),
            destination,
        });
        sheet::dismiss(self.session.clone(), ModalResult::Accepted, window, cx);
    }

    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        sheet::dismiss(self.session.clone(), ModalResult::Cancelled, window, cx);
    }

    fn format_options(&self, cx: &mut Context<Self>) -> AnyElement {
        let scale = scaling::effective(cx);
        let mut box_column = div()
            .flex()
            .flex_col()
            .gap(scale.ui_px(4.))
            .pt(scale.ui_px(4.));
        match self.format() {
            ExportFormat::Eml => {
                box_column = box_column.child(
                    Checkbox::new("export-qp", "Encode text parts as quoted-printable")
                        .size(ControlSize::Small)
                        .checked(self.quoted_printable)
                        .on_change(cx.listener(|dialog, state: &CheckState, _, cx| {
                            dialog.quoted_printable = *state == CheckState::On;
                            cx.notify();
                        })),
                );
            }
            ExportFormat::Csv => {
                box_column = box_column.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(scale.ui_px(8.))
                        .child(div().w(scale.ui_px(200.)).child(self.separator.clone()))
                        .child(
                            div()
                                .text_size(scale.font_px(11.))
                                .child("One character; comma by default."),
                        ),
                );
            }
            ExportFormat::Html => {
                box_column = box_column
                    .child(
                        Checkbox::new("export-html-inline", "Embed inline images as data URIs")
                            .size(ControlSize::Small)
                            .checked(self.html_inline)
                            .on_change(cx.listener(|dialog, state: &CheckState, _, cx| {
                                dialog.html_inline = *state == CheckState::On;
                                cx.notify();
                            })),
                    )
                    .child(
                        Checkbox::new(
                            "export-html-remote",
                            "Allow remote images (contact with the sender)",
                        )
                        .size(ControlSize::Small)
                        .checked(self.html_remote)
                        .on_change(cx.listener(
                            |dialog, state: &CheckState, _, cx| {
                                dialog.html_remote = *state == CheckState::On;
                                cx.notify();
                            },
                        )),
                    )
                    .child(
                        Checkbox::new(
                            "export-html-raw",
                            "Keep raw markup (scripts may run when opened)",
                        )
                        .size(ControlSize::Small)
                        .checked(self.html_raw)
                        .on_change(cx.listener(
                            |dialog, state: &CheckState, _, cx| {
                                dialog.html_raw = *state == CheckState::On;
                                cx.notify();
                            },
                        )),
                    );
            }
            ExportFormat::Text | ExportFormat::Mbox | ExportFormat::Maildir => {}
            // A format this build does not know has no options to show.
            _ => {}
        }
        box_column.into_any_element()
    }
}

impl Render for ExportDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let scale = scaling::effective(cx);
        let theme = cx.theme().clone();
        if let Some(separator) = self.separator.read(cx).text().chars().next() {
            self.csv_separator = separator.to_string();
        }
        let formats = RadioGroup::new(
            "export-format",
            "Format",
            FORMATS
                .iter()
                .map(|(_, label)| RadioOption::new(*label))
                .collect(),
        )
        .size(ControlSize::Small)
        .selected(Some(self.format_index))
        .on_select(cx.listener(|dialog, index: &usize, _, cx| {
            if dialog.format_index != *index {
                dialog.format_index = *index;
                dialog.destination = None;
                dialog.error = None;
                cx.notify();
            }
        }));
        let naming = RadioGroup::new(
            "export-naming",
            "Names",
            vec![
                RadioOption::new("Date and subject"),
                RadioOption::new("Sequence number"),
            ],
        )
        .size(ControlSize::Small)
        .selected(Some(self.naming_index))
        .on_select(cx.listener(|dialog, index: &usize, _, cx| {
            dialog.naming_index = *index;
            cx.notify();
        }));
        let options = self.format_options(cx);
        let destination = self
            .destination
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| "No destination chosen".into());
        let error = self.error.clone();
        let choose = Button::new("export-choose", "Choose\u{2026}")
            .size(ControlSize::Small)
            .on_click(cx.listener(|dialog, _, window, cx| dialog.choose_destination(window, cx)));
        let cancel = Button::new("export-cancel", "Cancel")
            .size(ControlSize::Small)
            .on_click(cx.listener(|dialog, _, window, cx| dialog.cancel(window, cx)));
        let run = Button::new("export-run", "Export")
            .size(ControlSize::Small)
            .on_click(cx.listener(|dialog, _, window, cx| dialog.run(window, cx)));
        let content = div()
            .flex()
            .flex_col()
            .gap(scale.ui_px(10.))
            .p(scale.ui_px(16.))
            .w_full()
            .text_color(silvestris::convert::hsla(theme.colors.text))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(scale.ui_px(2.))
                    .child(div().text_size(scale.font_px(13.)).child(self.description.clone()))
                    .child(
                        div()
                            .text_size(scale.font_px(11.))
                            .text_color(silvestris::convert::hsla(theme.colors.text_secondary))
                            .child(
                                "The scope is frozen when this sheet opens; it does not follow the list.",
                            ),
                    ),
            )
            .child(formats)
            .child(naming)
            .child(options)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(scale.ui_px(8.))
                    .child(
                        div()
                            .flex_1()
                            .truncate()
                            .text_size(scale.font_px(11.))
                            .text_color(silvestris::convert::hsla(theme.colors.text_secondary))
                            .child(destination),
                    )
                    .child(choose),
            )
            .when_some(error, |column, error| {
                column.child(
                    div()
                        .text_size(scale.font_px(11.))
                        .text_color(silvestris::convert::hsla(theme.colors.error))
                        .child(error),
                )
            })
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(scale.ui_px(8.))
                    .child(cancel)
                    .child(run),
            );
        scaling::content_root(window, cx).child(content)
    }
}

//! The Merge Mailboxes sheet.
//!
//! The dialog only collects inputs, their order, an output and the two merge
//! options; the archive's background lane does the work.

use std::path::PathBuf;
use std::rc::Rc;

use gpui::div;
use gpui::prelude::FluentBuilder;
use gpui::Context;
use gpui::Entity;
use gpui::EventEmitter;
use gpui::InteractiveElement;
use gpui::IntoElement;
use gpui::ParentElement;
use gpui::Render;
use gpui::SharedString;
use gpui::StatefulInteractiveElement;
use gpui::Styled;
use gpui::Window;
use mbox_archive::MergeOptions;
use silvestris::controls::Button;
use silvestris::controls::CheckState;
use silvestris::controls::Checkbox;
use silvestris::controls::ControlSize;
use silvestris::file_panel::OpenPanel;
use silvestris::file_panel::SavePanel;
use silvestris::file_panel::StdFsProvider;
use silvestris::modal::ModalResult;
use silvestris::modal::ModalSession;
use silvestris::scaling;
use silvestris::sheet;
use silvestris::ActiveTheme;

/// What the sheet asks the window to do.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum MergeEvent {
    /// Start this merge and close the sheet.
    Run {
        /// Inputs in merge order.
        inputs: Vec<PathBuf>,
        /// The output mailbox.
        output: PathBuf,
        /// Deduplication and provenance.
        options: MergeOptions,
    },
}

/// A merge in progress in the dialog.
pub struct MergeDialog {
    inputs: Vec<PathBuf>,
    output: Option<PathBuf>,
    dedup: bool,
    source_header: bool,
    error: Option<String>,
    session: Entity<ModalSession>,
}

impl EventEmitter<MergeEvent> for MergeDialog {}

impl MergeDialog {
    /// Build the dialog. It starts with the archive currently open, if any.
    pub fn new(initial: Option<PathBuf>, session: Entity<ModalSession>) -> Self {
        Self {
            inputs: initial.into_iter().collect(),
            output: None,
            dedup: true,
            source_header: false,
            error: None,
            session,
        }
    }

    fn add_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let provider = Rc::new(StdFsProvider::new());
        let dialog = cx.entity();
        OpenPanel::new(provider)
            .title("Add Mailboxes")
            .allows_multiple(true)
            .can_choose_files(true)
            .can_choose_directories(false)
            .file_type_filter("Mailboxes", ["mbox", "mbx"])
            .allows_other_types(true)
            .on_finish(move |outcome, cx| {
                let paths = outcome.paths.clone();
                if paths.is_empty() {
                    return;
                }
                dialog.update(cx, |dialog, cx| {
                    for path in paths {
                        if !dialog.inputs.contains(&path) {
                            dialog.inputs.push(path);
                        }
                    }
                    dialog.error = None;
                    cx.notify();
                });
            })
            .run_modal(window, cx);
    }

    fn choose_output(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let provider = Rc::new(StdFsProvider::new());
        let dialog = cx.entity();
        SavePanel::new(provider)
            .name("merged.mbox")
            .confirmation_label("Merge")
            .allowed_types(vec!["mbox", "mbx"])
            .on_finish(move |outcome, cx| {
                let Some(path) = outcome.first_path().cloned() else {
                    return;
                };
                dialog.update(cx, |dialog, cx| {
                    dialog.output = Some(path);
                    dialog.error = None;
                    cx.notify();
                });
            })
            .run_modal(window, cx);
    }

    /// Move the input at `index` one place towards the front of the list.
    fn move_input_up(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(target) = index.checked_sub(1) {
            self.swap_inputs(index, target, cx);
        }
    }

    /// Move the input at `index` one place towards the back of the list.
    fn move_input_down(&mut self, index: usize, cx: &mut Context<Self>) {
        if index + 1 < self.inputs.len() {
            self.swap_inputs(index, index + 1, cx);
        }
    }

    fn swap_inputs(&mut self, index: usize, target: usize, cx: &mut Context<Self>) {
        self.inputs.swap(index, target);
        cx.notify();
    }

    fn remove_input(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.inputs.len() {
            self.inputs.remove(index);
            cx.notify();
        }
    }

    fn run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.inputs.is_empty() {
            self.error = Some("Add at least one mailbox.".into());
            cx.notify();
            return;
        }
        let Some(output) = self.output.clone() else {
            self.error = Some("Choose the output mailbox first.".into());
            cx.notify();
            return;
        };
        if output.is_dir() {
            self.error = Some("The output names an existing directory.".into());
            cx.notify();
            return;
        }
        if self.inputs.iter().any(|input| input == &output) {
            self.error = Some("The output cannot be one of the inputs.".into());
            cx.notify();
            return;
        }
        cx.emit(MergeEvent::Run {
            inputs: self.inputs.clone(),
            output,
            options: MergeOptions {
                dedup: self.dedup,
                source_header: self.source_header,
            },
        });
        sheet::dismiss(self.session.clone(), ModalResult::Accepted, window, cx);
    }

    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        sheet::dismiss(self.session.clone(), ModalResult::Cancelled, window, cx);
    }
}

impl Render for MergeDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let scale = scaling::effective(cx);
        let theme = cx.theme().clone();
        let mut list = div()
            .id("merge-list")
            .flex()
            .flex_col()
            .gap(scale.ui_px(4.))
            .max_h(scale.ui_px(220.))
            .overflow_y_scroll();
        for (index, path) in self.inputs.iter().enumerate() {
            let up = Button::new(SharedString::from(format!("merge-up-{index}")), "\u{2191}")
                .size(ControlSize::Small)
                .on_click(cx.listener(move |dialog, _, _, cx| {
                    dialog.move_input_up(index, cx);
                }));
            let down = Button::new(
                SharedString::from(format!("merge-down-{index}")),
                "\u{2193}",
            )
            .size(ControlSize::Small)
            .on_click(cx.listener(move |dialog, _, _, cx| {
                dialog.move_input_down(index, cx);
            }));
            let remove = Button::new(
                SharedString::from(format!("merge-remove-{index}")),
                "Remove",
            )
            .size(ControlSize::Small)
            .on_click(cx.listener(move |dialog, _, _, cx| {
                dialog.remove_input(index, cx);
            }));
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .gap(scale.ui_px(6.))
                    .child(
                        div()
                            .text_size(scale.font_px(10.))
                            .w(scale.ui_px(20.))
                            .child(format!("{}", index + 1)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .truncate()
                            .text_size(scale.font_px(11.))
                            .child(path.display().to_string()),
                    )
                    .child(up)
                    .child(down)
                    .child(remove),
            );
        }
        if self.inputs.is_empty() {
            list = list.child(
                div()
                    .text_size(scale.font_px(11.))
                    .text_color(silvestris::convert::hsla(theme.colors.text_secondary))
                    .child("No mailboxes added yet."),
            );
        }
        let add = Button::new("merge-add", "Add Mailboxes\u{2026}")
            .size(ControlSize::Small)
            .on_click(cx.listener(|dialog, _, window, cx| dialog.add_inputs(window, cx)));
        let output = self
            .output
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| "No output chosen".into());
        let choose = Button::new("merge-output", "Choose Output\u{2026}")
            .size(ControlSize::Small)
            .on_click(cx.listener(|dialog, _, window, cx| dialog.choose_output(window, cx)));
        let dedup = Checkbox::new(
            "merge-dedup",
            "Remove duplicates (same Message-ID and content)",
        )
        .size(ControlSize::Small)
        .checked(self.dedup)
        .on_change(cx.listener(|dialog, state: &CheckState, _, cx| {
            dialog.dedup = *state == CheckState::On;
            cx.notify();
        }));
        let source = Checkbox::new("merge-source", "Add X-Mbox-Source to every message")
            .size(ControlSize::Small)
            .checked(self.source_header)
            .on_change(cx.listener(|dialog, state: &CheckState, _, cx| {
                dialog.source_header = *state == CheckState::On;
                cx.notify();
            }));
        let error = self.error.clone();
        let cancel = Button::new("merge-cancel", "Cancel")
            .size(ControlSize::Small)
            .on_click(cx.listener(|dialog, _, window, cx| dialog.cancel(window, cx)));
        let run = Button::new("merge-run", "Merge")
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
                    .text_size(scale.font_px(13.))
                    .child("Merge the mailboxes below, in this order, into one new mailbox."),
            )
            .child(
                div()
                    .text_size(scale.font_px(11.))
                    .text_color(silvestris::convert::hsla(theme.colors.text_secondary))
                    .child(
                        "The inputs are read-only and are checked again as they are copied. \
                         The output appears only when the whole merge succeeds.",
                    ),
            )
            .child(list)
            .child(div().flex().items_center().gap(scale.ui_px(8.)).child(add))
            .child(dedup)
            .child(source)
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
                            .child(output),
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

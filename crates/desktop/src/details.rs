//! A scrollable details sheet used for archive information and Help.
//!
//! The sheet renders text only; saving statistics and closing are actions the
//! window handles, so this view owns no filesystem code.

use gpui::div;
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
use silvestris::controls::Button;
use silvestris::controls::ControlSize;
use silvestris::modal::ModalResult;
use silvestris::modal::ModalSession;
use silvestris::scaling;
use silvestris::sheet;
use silvestris::ActiveTheme;

/// What the sheet asks the window to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum DetailsEvent {
    /// Write the statistics as JSON.
    SaveJson,
    /// Write the statistics as CSV.
    SaveCsv,
}

/// One heading and its lines.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DetailsSection {
    /// Optional heading above the lines.
    pub heading: Option<SharedString>,
    /// The lines themselves.
    pub lines: Vec<SharedString>,
}

impl DetailsSection {
    /// A section with a heading.
    #[must_use]
    pub fn new(heading: impl Into<SharedString>, lines: Vec<SharedString>) -> Self {
        Self {
            heading: Some(heading.into()),
            lines,
        }
    }

    /// A section without a heading.
    #[must_use]
    pub fn plain(lines: Vec<SharedString>) -> Self {
        Self {
            heading: None,
            lines,
        }
    }
}

/// A details sheet with optional statistics-saving actions.
pub struct DetailsSheet {
    intro: SharedString,
    sections: Vec<DetailsSection>,
    can_save: bool,
    session: Entity<ModalSession>,
}

impl EventEmitter<DetailsEvent> for DetailsSheet {}

impl DetailsSheet {
    /// Build a sheet without the statistics-saving buttons.
    pub fn new(
        intro: impl Into<SharedString>,
        sections: Vec<DetailsSection>,
        session: Entity<ModalSession>,
    ) -> Self {
        Self {
            intro: intro.into(),
            sections,
            can_save: false,
            session,
        }
    }

    /// Build a sheet whose actions write the statistics as JSON or CSV.
    pub fn savable(
        intro: impl Into<SharedString>,
        sections: Vec<DetailsSection>,
        session: Entity<ModalSession>,
    ) -> Self {
        Self {
            intro: intro.into(),
            sections,
            can_save: true,
            session,
        }
    }

    fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        sheet::dismiss(self.session.clone(), ModalResult::Accepted, window, cx);
    }
}

impl Render for DetailsSheet {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let scale = scaling::effective(cx);
        let theme = cx.theme().clone();
        let mut body = div()
            .flex()
            .flex_col()
            .gap(scale.ui_px(10.))
            .p(scale.ui_px(16.))
            .w_full()
            .text_color(silvestris::convert::hsla(theme.colors.text))
            .child(
                div()
                    .text_size(scale.font_px(12.))
                    .text_color(silvestris::convert::hsla(theme.colors.text_secondary))
                    .child(self.intro.clone()),
            );
        let mut list = div()
            .id("details-scroll")
            .flex()
            .flex_col()
            .gap(scale.ui_px(12.))
            .max_h(scale.ui_px(440.))
            .overflow_y_scroll();
        for section in &self.sections {
            let mut block = div().flex().flex_col().gap(scale.ui_px(2.));
            if let Some(heading) = &section.heading {
                block = block.child(
                    div()
                        .text_size(scale.font_px(11.))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(heading.clone()),
                );
            }
            for line in &section.lines {
                block = block.child(
                    div()
                        .text_size(scale.font_px(11.))
                        .text_color(silvestris::convert::hsla(theme.colors.text_secondary))
                        .child(line.clone()),
                );
            }
            list = list.child(block);
        }
        body = body.child(list);

        let mut actions = div()
            .flex()
            .justify_end()
            .gap(scale.ui_px(8.))
            .pt(scale.ui_px(4.));
        if self.can_save {
            actions = actions
                .child(
                    Button::new("details-json", "Save JSON\u{2026}")
                        .size(ControlSize::Small)
                        .on_click(cx.listener(|_, _, _, cx| {
                            cx.emit(DetailsEvent::SaveJson);
                        })),
                )
                .child(
                    Button::new("details-csv", "Save CSV\u{2026}")
                        .size(ControlSize::Small)
                        .on_click(cx.listener(|_, _, _, cx| {
                            cx.emit(DetailsEvent::SaveCsv);
                        })),
                );
        }
        actions = actions.child(
            Button::new("details-close", "Close")
                .size(ControlSize::Small)
                .on_click(cx.listener(|sheet, _, window, cx| sheet.dismiss(window, cx))),
        );
        scaling::content_root(window, cx).child(body.child(actions))
    }
}

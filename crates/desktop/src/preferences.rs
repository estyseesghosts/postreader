//! The Preferences sheet: display, defaults and local storage.
//!
//! The sheet edits a draft of [`AppSettings`]; nothing is written until Save.
//! The window applies the draft, persists it and reflects the choices that can
//! change without reopening an archive.

use std::path::Path;
use std::rc::Rc;

use gpui::div;
use gpui::prelude::FluentBuilder;
use gpui::AppContext;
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
use mbox_viewer::format;
use silvestris::controls::Button;
use silvestris::controls::CheckState;
use silvestris::controls::Checkbox;
use silvestris::controls::ControlSize;
use silvestris::controls::RadioGroup;
use silvestris::controls::RadioOption;
use silvestris::controls::TextField;
use silvestris::controls::TextFieldEvent;
use silvestris::core::scale_preferences::ScalePreferences;
use silvestris::file_panel::OpenPanel;
use silvestris::file_panel::StdFsProvider;
use silvestris::modal::ModalResult;
use silvestris::modal::ModalSession;
use silvestris::preferences::ScaleSection;
use silvestris::scaling;
use silvestris::sheet;
use silvestris::ActiveTheme;

use crate::settings::AppSettings;
use crate::settings::DirectionPreference;
use crate::settings::LayoutMode;
use crate::settings::NamingPreference;
use crate::settings::SortPreference;
use crate::settings::PREVIEW_BUDGET_RANGE;

/// What the sheet asks the window to do.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum PreferencesEvent {
    /// Apply and persist this document.
    Save(Box<AppSettings>),
}

/// The draft settings controls.
pub struct PreferencesSheet {
    draft: AppSettings,
    cache_root: String,
    session: Entity<ModalSession>,
    date_format: Entity<TextField>,
    budget: Entity<TextField>,
    separator: Entity<TextField>,
    scale: Entity<ScaleSection>,
    initial_scale: ScalePreferences,
    error: Option<String>,
    _subscriptions: Vec<gpui::Subscription>,
}

impl EventEmitter<PreferencesEvent> for PreferencesSheet {}

impl PreferencesSheet {
    /// Build the sheet from the current settings and cache root.
    pub fn new(
        settings: &AppSettings,
        cache_root: &Path,
        session: Entity<ModalSession>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let date_format = cx.new(|cx| {
            let mut field = TextField::new(window, cx);
            field.set_size(ControlSize::Small, cx);
            field.set_label("Date format", cx);
            field.set_text(settings.date_format.clone(), cx);
            field
        });
        let budget = cx.new(|cx| {
            let mut field = TextField::new(window, cx);
            field.set_size(ControlSize::Small, cx);
            field.set_label("Body budget (MiB)", cx);
            field.set_text(settings.preview_budget_mb.to_string(), cx);
            field
        });
        let separator = cx.new(|cx| {
            let mut field = TextField::new(window, cx);
            field.set_size(ControlSize::Small, cx);
            field.set_label("CSV separator", cx);
            field.set_text(settings.csv_separator.clone(), cx);
            field
        });
        let initial_scale = settings.scale;
        let scale_sheet = cx.entity().downgrade();
        let scale = cx.new(|cx| {
            ScaleSection::new(window, cx).on_change(move |preferences, cx| {
                scaling::set_preferences(preferences, cx);
                if let Some(sheet) = scale_sheet.upgrade() {
                    sheet.update(cx, |sheet, cx| {
                        sheet.draft.scale = preferences;
                        cx.notify();
                    });
                }
            })
        });
        let mut sheet = Self {
            draft: settings.clone(),
            cache_root: cache_root.display().to_string(),
            session,
            date_format,
            budget,
            separator,
            scale,
            initial_scale,
            error: None,
            _subscriptions: Vec::new(),
        };
        for field in [&sheet.date_format, &sheet.budget, &sheet.separator] {
            let subscription = cx.subscribe(field, |sheet, _, _: &TextFieldEvent, cx| {
                sheet.error = None;
                cx.notify();
            });
            sheet._subscriptions.push(subscription);
        }
        sheet
    }

    fn layout_index(&self) -> usize {
        match self.draft.layout {
            LayoutMode::Horizontal => 0,
            LayoutMode::Vertical => 1,
            LayoutMode::List => 2,
        }
    }

    fn sort_index(&self) -> usize {
        match self.draft.default_sort {
            SortPreference::Date => 0,
            SortPreference::From => 1,
            SortPreference::Subject => 2,
            SortPreference::Size => 3,
        }
    }

    fn direction_index(&self) -> usize {
        match self.draft.default_direction {
            DirectionPreference::Descending => 0,
            DirectionPreference::Ascending => 1,
        }
    }

    fn naming_index(&self) -> usize {
        match self.draft.export_naming {
            NamingPreference::DateSubject => 0,
            NamingPreference::Sequence => 1,
        }
    }

    fn choose_cache(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let provider = Rc::new(StdFsProvider::new());
        let sheet = cx.entity();
        OpenPanel::new(provider)
            .title("Cache Folder")
            .allows_multiple(false)
            .can_choose_files(false)
            .can_choose_directories(true)
            .on_finish(move |outcome, cx| {
                let Some(path) = outcome.paths.first().cloned() else {
                    return;
                };
                sheet.update(cx, |sheet, cx| {
                    sheet.draft.cache_dir = Some(path.display().to_string());
                    cx.notify();
                });
            })
            .run_modal(window, cx);
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let date_format = self.date_format.read(cx).text().to_string();
        if !valid_date_format(&date_format) {
            self.error = Some("The date format has an unknown % directive.".into());
            cx.notify();
            return;
        }
        let Ok(budget) = self.budget.read(cx).text().trim().parse::<u32>() else {
            self.error = Some("The body budget must be a whole number of MiB.".into());
            cx.notify();
            return;
        };
        let budget = budget.clamp(*PREVIEW_BUDGET_RANGE.start(), *PREVIEW_BUDGET_RANGE.end());
        let separator = self.separator.read(cx).text().to_string();
        let mut characters = separator.chars();
        let Some(separator_char) = characters.next() else {
            self.error = Some("The CSV separator needs one character.".into());
            cx.notify();
            return;
        };
        if characters.next().is_some() || matches!(separator_char, '"' | '\r' | '\n') {
            self.error = Some("The CSV separator must be one non-quote character.".into());
            cx.notify();
            return;
        }
        self.draft.date_format = date_format;
        self.draft.preview_budget_mb = budget;
        self.draft.csv_separator = separator_char.to_string();
        if self.draft.cache_dir.as_deref().is_some_and(str::is_empty) {
            self.draft.cache_dir = None;
        }
        cx.emit(PreferencesEvent::Save(Box::new(self.draft.clone())));
        sheet::dismiss(self.session.clone(), ModalResult::Accepted, window, cx);
    }

    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The scale section previews live; cancelling puts the window back
        // on the value it opened with instead of leaving an unsaved scale.
        scaling::set_preferences(self.initial_scale, cx);
        sheet::dismiss(self.session.clone(), ModalResult::Cancelled, window, cx);
    }
}

fn valid_date_format(pattern: &str) -> bool {
    use chrono::format::Item;
    use chrono::format::StrftimeItems;

    !pattern.is_empty() && !StrftimeItems::new(pattern).any(|item| matches!(item, Item::Error))
}

impl Render for PreferencesSheet {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let scale = scaling::effective(cx);
        let theme = cx.theme().clone();
        let layout = RadioGroup::new(
            "pref-layout",
            "Layout",
            vec![
                RadioOption::new("List above reader"),
                RadioOption::new("List beside reader"),
                RadioOption::new("List only"),
            ],
        )
        .size(ControlSize::Small)
        .selected(Some(self.layout_index()))
        .on_select(cx.listener(|sheet, index: &usize, _, cx| {
            sheet.draft.layout = match index {
                1 => LayoutMode::Vertical,
                2 => LayoutMode::List,
                _ => LayoutMode::Horizontal,
            };
            cx.notify();
        }));
        let sort = RadioGroup::new(
            "pref-sort",
            "Sort new archives by",
            vec![
                RadioOption::new("Date"),
                RadioOption::new("From"),
                RadioOption::new("Subject"),
                RadioOption::new("Size"),
            ],
        )
        .size(ControlSize::Small)
        .selected(Some(self.sort_index()))
        .on_select(cx.listener(|sheet, index: &usize, _, cx| {
            sheet.draft.default_sort = match index {
                1 => SortPreference::From,
                2 => SortPreference::Subject,
                3 => SortPreference::Size,
                _ => SortPreference::Date,
            };
            cx.notify();
        }));
        let direction = RadioGroup::new(
            "pref-direction",
            "Direction",
            vec![
                RadioOption::new("Descending"),
                RadioOption::new("Ascending"),
            ],
        )
        .size(ControlSize::Small)
        .selected(Some(self.direction_index()))
        .on_select(cx.listener(|sheet, index: &usize, _, cx| {
            sheet.draft.default_direction = if *index == 1 {
                DirectionPreference::Ascending
            } else {
                DirectionPreference::Descending
            };
            cx.notify();
        }));
        let naming = RadioGroup::new(
            "pref-naming",
            "Export names",
            vec![
                RadioOption::new("Date and subject"),
                RadioOption::new("Sequence number"),
            ],
        )
        .size(ControlSize::Small)
        .selected(Some(self.naming_index()))
        .on_select(cx.listener(|sheet, index: &usize, _, cx| {
            sheet.draft.export_naming = if *index == 1 {
                NamingPreference::Sequence
            } else {
                NamingPreference::DateSubject
            };
            cx.notify();
        }));
        let sidebar = Checkbox::new("pref-sidebar", "Show the source list")
            .size(ControlSize::Small)
            .checked(self.draft.sidebar.expanded)
            .on_change(cx.listener(|sheet, state: &CheckState, _, cx| {
                sheet.draft.sidebar.expanded = *state == CheckState::On;
                cx.notify();
            }));
        let date_text = self.date_format.read(cx).text().to_string();
        let preview_line = if date_text.is_empty() {
            "Enter a format".to_string()
        } else {
            format::date_label(chrono::Utc::now(), &date_text)
        };
        let cache = self
            .draft
            .cache_dir
            .clone()
            .unwrap_or_else(|| self.cache_root.clone());
        let choose_cache = Button::new("pref-cache", "Change\u{2026}")
            .size(ControlSize::Small)
            .on_click(cx.listener(|sheet, _, window, cx| sheet.choose_cache(window, cx)));
        let mut recent = div()
            .id("pref-recent")
            .flex()
            .flex_col()
            .gap(scale.ui_px(3.))
            .max_h(scale.ui_px(120.))
            .overflow_y_scroll();
        for (index, path) in self.draft.recent.iter().enumerate() {
            let remove = Button::new(SharedString::from(format!("pref-recent-{index}")), "Remove")
                .size(ControlSize::Small)
                .on_click(cx.listener(move |sheet, _, _, cx| {
                    if index < sheet.draft.recent.len() {
                        sheet.draft.recent.remove(index);
                        cx.notify();
                    }
                }));
            recent = recent.child(
                div()
                    .flex()
                    .items_center()
                    .gap(scale.ui_px(6.))
                    .child(
                        div()
                            .flex_1()
                            .truncate()
                            .text_size(scale.font_px(10.))
                            .child(path.clone()),
                    )
                    .child(remove),
            );
        }
        if self.draft.recent.is_empty() {
            recent = recent.child(
                div()
                    .text_size(scale.font_px(10.))
                    .text_color(silvestris::convert::hsla(theme.colors.text_secondary))
                    .child("No recent archives."),
            );
        }
        let clear_recent = Button::new("pref-recent-clear", "Clear Recent")
            .size(ControlSize::Small)
            .on_click(cx.listener(|sheet, _, _, cx| {
                sheet.draft.recent.clear();
                cx.notify();
            }));
        let error = self.error.clone();
        let cancel = Button::new("pref-cancel", "Cancel")
            .size(ControlSize::Small)
            .on_click(cx.listener(|sheet, _, window, cx| sheet.cancel(window, cx)));
        let save = Button::new("pref-save", "Save")
            .size(ControlSize::Small)
            .on_click(cx.listener(|sheet, _, window, cx| sheet.save(window, cx)));
        let content = div()
            .id("pref-scroll")
            .debug_selector(|| "pref-scroll".into())
            .flex()
            .flex_col()
            .gap(scale.ui_px(8.))
            .p(scale.ui_px(16.))
            .w_full()
            .max_h(scale.ui_px(560.))
            .overflow_y_scroll()
            .text_color(silvestris::convert::hsla(theme.colors.text))
            .child(layout)
            .child(sidebar)
            .child(self.scale.clone())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(scale.ui_px(8.))
                    .child(div().w(scale.ui_px(150.)).child(self.date_format.clone()))
                    .child(
                        div()
                            .text_size(scale.font_px(10.))
                            .text_color(silvestris::convert::hsla(theme.colors.text_secondary))
                            .child(format!("Preview: {preview_line}")),
                    ),
            )
            .child(
                div()
                    .text_size(scale.font_px(10.))
                    .text_color(silvestris::convert::hsla(theme.colors.text_secondary))
                    .child("The date format applies to windows opened after saving."),
            )
            .child(sort)
            .child(direction)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(scale.ui_px(8.))
                    .child(div().w(scale.ui_px(150.)).child(self.budget.clone()))
                    .child(
                        div()
                            .text_size(scale.font_px(10.))
                            .text_color(silvestris::convert::hsla(theme.colors.text_secondary))
                            .child("Decoded body retained per message; 1 to 32 MiB."),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(scale.ui_px(8.))
                    .child(
                        div()
                            .flex_1()
                            .truncate()
                            .text_size(scale.font_px(10.))
                            .child(format!("Cache: {cache}")),
                    )
                    .child(choose_cache),
            )
            .child(
                div()
                    .text_size(scale.font_px(10.))
                    .text_color(silvestris::convert::hsla(theme.colors.text_secondary))
                    .child("A new cache folder takes effect after mbox is restarted."),
            )
            .child(naming)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(scale.ui_px(8.))
                    .child(div().w(scale.ui_px(150.)).child(self.separator.clone()))
                    .child(
                        div()
                            .text_size(scale.font_px(10.))
                            .text_color(silvestris::convert::hsla(theme.colors.text_secondary))
                            .child("One character; comma by default."),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().text_size(scale.font_px(11.)).child("Recent archives"))
                    .child(clear_recent),
            )
            .child(recent);
        // The body scrolls; the error and the actions stay pinned below it so
        // Save and Cancel remain reachable however long the body grows.
        let footer = div()
            .flex()
            .flex_col()
            .gap(scale.ui_px(8.))
            .px(scale.ui_px(16.))
            .pb(scale.ui_px(16.))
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
                    .child(save),
            );
        scaling::content_root(window, cx)
            .child(div().flex().flex_col().child(content).child(footer))
    }
}

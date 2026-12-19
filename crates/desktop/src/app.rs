//! The reader window: archive lifecycle, navigation and the message table.
//!
//! The window never touches a mailbox or a database. [`ArchiveSession`] owns
//! the worker lanes; this view maps their events onto Silvestris controls and
//! gives the paged table a bounded row source.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::path::Path;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use gpui::div;
use gpui::point;
use gpui::prelude::FluentBuilder;
use gpui::px;
use gpui::size;
use gpui::AnyElement;
use gpui::AnyWindowHandle;
use gpui::App;
use gpui::AppContext;
use gpui::Bounds;
use gpui::Context;
use gpui::Entity;
use gpui::ExternalPaths;
use gpui::FocusHandle;
use gpui::Focusable;
use gpui::InteractiveElement;
use gpui::IntoElement;
use gpui::ParentElement;
use gpui::Render;
use gpui::SharedString;
use gpui::Styled;
use gpui::Task;
use gpui::Window;
use mbox_archive::preview::ReadOptions;
use mbox_archive::query_needs_body_scan;
use mbox_archive::query_problems;
use mbox_archive::ArchiveStats;
use mbox_archive::Direction;
use mbox_archive::ExportFormat;
use mbox_archive::ExportNaming;
use mbox_archive::ExportOptions;
use mbox_archive::ExportScope;
use mbox_archive::Lifecycle;
use mbox_archive::Progress;
use mbox_archive::Row;
use mbox_archive::SortKey;
use mbox_archive::ViewSpec;
use mbox_viewer::format;
use mbox_viewer::search;
use mbox_viewer::session::ArchiveSession;
use mbox_viewer::session::SessionError;
use mbox_viewer::session::SessionUpdate;
use mbox_viewer::session::FIRST_PAGE;
use mbox_viewer::session::PUMP_EVENTS;
use silvestris::alert::Alert;
use silvestris::alert::AlertButton;
use silvestris::alert::AlertRole;
use silvestris::chrome::open_window;
use silvestris::chrome::window_options;
use silvestris::chrome::WindowFrame;
use silvestris::command::dispatch;
use silvestris::command::CommandRegistry;
use silvestris::command::CommandScope;
use silvestris::controls::icon_text;
use silvestris::controls::Button;
use silvestris::controls::CellContext;
use silvestris::controls::CheckState;
use silvestris::controls::Checkbox;
use silvestris::controls::ColumnAlign;
use silvestris::controls::ColumnStore;
use silvestris::controls::ControlSize;
use silvestris::controls::GridLines;
use silvestris::controls::MemoryColumns;
use silvestris::controls::PagedRows;
use silvestris::controls::RowAccessory;
use silvestris::controls::Scope as ScopeChoice;
use silvestris::controls::ScopeBar;
use silvestris::controls::SortDirection;
use silvestris::controls::SourceList;
use silvestris::controls::SourceListEvent;
use silvestris::controls::TableColumn;
use silvestris::controls::TableEvent;
use silvestris::controls::TableView;
use silvestris::controls::TextField;
use silvestris::controls::TextFieldEvent;
use silvestris::core::command::CommandDescriptor;
use silvestris::core::command::CommandId;
use silvestris::core::command::MenuEntry;
use silvestris::core::command::MenuModel;
use silvestris::core::layout::InspectorPreference;
use silvestris::core::source_list::SourceNode;
use silvestris::core::split::SplitDividerStyle;
use silvestris::core::split::SplitOrientation;
use silvestris::core::split::SplitPane;
use silvestris::core::split::SplitState;
use silvestris::file_panel::OpenPanel;
use silvestris::file_panel::SavePanel;
use silvestris::file_panel::StdFsProvider;
use silvestris::icons::ConsumerArtwork;
use silvestris::icons::DualThemeArtwork;
use silvestris::icons::GeistCommandIcon;
use silvestris::icons::PictorialImage;
use silvestris::modal::ModalScope;
use silvestris::modal::ModalSession;
use silvestris::scaling;
use silvestris::sheet;
use silvestris::sheet::Sheet;
use silvestris::shell::Shell;
use silvestris::split::SplitView;
use silvestris::standard_menus::ids as menu_ids;
use silvestris::standard_menus::StandardMenus;
use silvestris::standard_windows::AppMetadata;
use silvestris::toolbar::Toolbar;
use silvestris::toolbar::ToolbarItem;
use silvestris::ActiveTheme;
use silvestris::Appearance;
use silvestris::ThemeFamily;
use silvestris::ThemePreference;

use crate::details::DetailsEvent;
use crate::details::DetailsSection;
use crate::details::DetailsSheet;
use crate::export::ExportDialog;
use crate::export::ExportEvent;
use crate::merge::MergeDialog;
use crate::merge::MergeEvent;
use crate::preferences::PreferencesEvent;
use crate::preferences::PreferencesSheet;
use crate::reader::ReaderEvent;
use crate::reader::ReaderView;
use crate::settings::DirectionPreference;
use crate::settings::LayoutMode;
use crate::settings::NamingPreference;
use crate::settings::Settings;
use crate::settings::SortPreference;

/// Command context that owns the window's key bindings.
pub const CONTEXT: &str = "MboxReader";

/// Command ids the window registers itself.
pub mod ids {
    /// Standard File > Open.
    pub const OPEN: &str = "file.open";
    /// Standard File > Close.
    pub const CLOSE: &str = "file.close";
    /// Open the current archive again.
    pub const REOPEN: &str = "archive.reopen";
    /// Stop the running job.
    pub const CANCEL: &str = "job.cancel";
    /// Show or hide the source list.
    pub const SIDEBAR: &str = "view.sidebar";
    /// Export the selected messages.
    pub const EXPORT_SELECTED: &str = "file.export-selected";
    /// Export the marked messages.
    pub const EXPORT_MARKED: &str = "file.export-marked";
    /// Export the current results.
    pub const EXPORT_RESULTS: &str = "file.export-results";
    /// Export the whole archive.
    pub const EXPORT_ALL: &str = "file.export-all";
    /// Merge several mailboxes into one.
    pub const MERGE: &str = "file.merge";
    /// Extract every attachment in the current results.
    pub const EXTRACT_ATTACHMENTS: &str = "tools.attachments";
    /// Show archive information.
    pub const INFORMATION: &str = "tools.information";
    /// Rebuild the index from the source.
    pub const REBUILD: &str = "tools.rebuild";
    /// Delete this archive's app-owned cache after closing it.
    pub const CLEAR_CACHE: &str = "tools.clear-cache";
    /// Group messages into conversation threads.
    pub const THREADED: &str = "view.threaded";
    /// Show only marked messages.
    pub const MARKS: &str = "view.marks";
    /// Show only bookmarked messages.
    pub const BOOKMARKS: &str = "view.bookmarks";
    /// Mark or unmark the selected messages.
    pub const MARK: &str = "message.mark";
    /// Bookmark or unbookmark the selected messages.
    pub const BOOKMARK: &str = "message.bookmark";
    /// Clear every session mark.
    pub const CLEAR_MARKS: &str = "message.clear-marks";
    /// List above the reader.
    pub const LAYOUT_HORIZONTAL: &str = "view.layout-horizontal";
    /// List beside the reader.
    pub const LAYOUT_VERTICAL: &str = "view.layout-vertical";
    /// The list alone.
    pub const LAYOUT_LIST: &str = "view.layout-list";
    /// Prefix of the Open Recent commands.
    pub const RECENT: &str = "file.recent.";
    /// Aqua theme family.
    pub const THEME_AQUA: &str = "theme.aqua";
    /// Geist theme family.
    pub const THEME_GEIST: &str = "theme.geist";
    /// Follow the operating system's light/dark appearance.
    pub const APPEARANCE_SYSTEM: &str = "theme.appearance-system";
    /// Force the light appearance.
    pub const APPEARANCE_LIGHT: &str = "theme.appearance-light";
    /// Force the dark appearance.
    pub const APPEARANCE_DARK: &str = "theme.appearance-dark";
    /// Standard Help.
    pub const HELP: &str = "help.show";
}

/// Which result set the source list selected.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Scope {
    /// Every message in the archive.
    All,
    /// One Gmail label.
    Label(String),
}

impl Scope {
    fn id(&self) -> String {
        match self {
            Self::All => "all".into(),
            Self::Label(label) => format!("label:{label}"),
        }
    }
}

/// How the message list groups its rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RowGrouping {
    /// One row per message, in sort order.
    Flat,
    /// Rows grouped into conversation threads.
    Threaded,
}

impl RowGrouping {
    /// Whether rows are grouped into threads.
    fn is_threaded(self) -> bool {
        self == Self::Threaded
    }
}

/// What a search is allowed to match.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SearchScope {
    /// Every message the archive holds.
    All,
    /// Only the messages in the results currently shown.
    WithinResults,
}

impl SearchScope {
    /// Whether the scope is narrowed to the current results.
    fn is_within(self) -> bool {
        self == Self::WithinResults
    }
}

/// A small identity-set view the window keeps in memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OnlyList {
    /// Messages the user marked for this session.
    Marks,
    /// Messages bookmarked for this archive in the settings document.
    Bookmarks,
}

/// Which frozen scope an Export sheet was opened for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ExportKind {
    Selected,
    Marked,
    Results,
    All,
}

/// Ordinal to message-sequence keys, bounded to the rows the table keeps.
///
/// The paged table's key function must be in-memory and instant, so loaded
/// pages record their sequences here. An ordinal without a sequence gets a
/// provisional key that the window resolves as soon as its page lands.
#[derive(Default)]
struct RowKeys {
    sequences: BTreeMap<usize, u64>,
}

impl RowKeys {
    /// Comfortably above the table's viewport, overscan and 4096-row cap.
    const LIMIT: usize = 8192;

    fn insert(&mut self, index: usize, sequence: u64) {
        self.sequences.insert(index, sequence);
    }

    fn trim(&mut self, window: std::ops::Range<usize>) {
        if self.sequences.len() <= Self::LIMIT {
            return;
        }
        let low = window.start.saturating_sub(Self::LIMIT / 2);
        let high = window.end.saturating_add(Self::LIMIT / 2);
        self.sequences
            .retain(|index, _| (low..high).contains(index));
    }

    fn clear(&mut self) {
        self.sequences.clear();
    }

    /// The key the table compares and reports.
    fn key(&self, index: usize) -> SharedString {
        match self.sequences.get(&index) {
            Some(sequence) => key_of(*sequence),
            None => pending_key(index),
        }
    }

    fn sequence_at(&self, index: usize) -> Option<u64> {
        self.sequences.get(&index).copied()
    }
}

/// The key of a loaded message: its source sequence.
fn key_of(sequence: u64) -> SharedString {
    sequence.to_string().into()
}

/// A key for a row whose page has not arrived.
fn pending_key(index: usize) -> SharedString {
    format!("pending:{index}").into()
}

/// Most committed searches kept for the session-local history menu.
const SEARCH_HISTORY: usize = 20;

/// The field controls of the advanced filter panel.
struct FilterFields {
    from: Entity<TextField>,
    to: Entity<TextField>,
    cc: Entity<TextField>,
    subject: Entity<TextField>,
    body: Entity<TextField>,
    label: Entity<TextField>,
    filename: Entity<TextField>,
    after: Entity<TextField>,
    before: Entity<TextField>,
    size: Entity<TextField>,
}

fn filter_field(
    window: &mut Window,
    cx: &mut Context<AppView>,
    placeholder: &'static str,
) -> Entity<TextField> {
    cx.new(|cx| {
        let mut field = TextField::new(window, cx);
        field.set_size(ControlSize::Small, cx);
        field.set_placeholder(placeholder, cx);
        field
    })
}

/// A small caption above one filter field.
fn label_control(label: &'static str, control: Entity<TextField>, cx: &App) -> AnyElement {
    let scale = scaling::effective(cx);
    div()
        .flex()
        .flex_col()
        .gap(scale.ui_px(2.))
        .w(scale.ui_px(150.))
        .child(div().text_size(scale.font_px(10.)).child(label))
        .child(control)
        .into_any_element()
}

/// Parse a key back into a sequence, if the row was loaded.
fn sequence_of(key: &str) -> Option<u64> {
    if key.starts_with("pending:") {
        return None;
    }
    key.parse().ok()
}

fn pending_index(key: &str) -> Option<usize> {
    key.strip_prefix("pending:")?.parse().ok()
}

/// The reader window's view.
pub struct AppView {
    session: ArchiveSession,
    settings: Settings,
    commands: Entity<CommandRegistry>,
    menus: StandardMenus,
    action_menu: MenuModel,
    sources: Entity<SourceList>,
    counts: Rc<RefCell<BTreeMap<String, usize>>>,
    rows: Entity<PagedRows<Row>>,
    table: Entity<TableView<Row>>,
    reader: Entity<ReaderView>,
    marks: Rc<RefCell<BTreeSet<u64>>>,
    bookmarks: Rc<RefCell<BTreeSet<u64>>>,
    list_only: Option<OnlyList>,
    keys: Rc<RefCell<RowKeys>>,
    labels: Vec<(String, u64)>,
    scope: Scope,
    search: Entity<TextField>,
    search_query: String,
    search_pending: bool,
    search_error: Option<String>,
    search_history: Vec<String>,
    history_open: bool,
    within_active: bool,
    within_view: Option<u64>,
    search_debounce: Option<Task<()>>,
    export_subscription: Option<gpui::Subscription>,
    details_subscription: Option<gpui::Subscription>,
    merge_subscription: Option<gpui::Subscription>,
    preferences_subscription: Option<gpui::Subscription>,
    filters: FilterFields,
    filters_open: bool,
    filter_attachments: bool,
    view_total: u64,
    selected_count: usize,
    sort: SortKey,
    direction: Direction,
    lead: Option<u64>,
    status: SharedString,
    last_error: Option<String>,
    focus: FocusHandle,
    window_handle: AnyWindowHandle,
    pending_cache_clear: Option<PathBuf>,
    statistics: Option<Box<ArchiveStats>>,
    stats_pending: bool,
    pump: Task<()>,
    _subscriptions: Vec<gpui::Subscription>,
}

impl AppView {
    /// Build the window. The session is already started; `initial` is an
    /// archive path from the command line, if any.
    pub fn new(
        window: &mut Window,
        session: ArchiveSession,
        settings: Settings,
        initial: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut session = session;
        session.set_preview_options(preview_read_options(settings.preview_budget_mb()));
        let date_format: SharedString = settings.value().date_format.clone().into();
        let row_height = cx.theme().metrics.table_row_height;
        let metadata = AppMetadata::new("mbox", env!("CARGO_PKG_VERSION"))
            .copyright("An archive reader, not a mail client.");
        let menus = StandardMenus::new("mbox")
            .metadata(metadata)
            .file_items(vec![
                MenuEntry::Command(CommandId::new(ids::REOPEN)),
                MenuEntry::Separator,
                MenuEntry::Command(CommandId::new(ids::EXPORT_SELECTED)),
                MenuEntry::Command(CommandId::new(ids::EXPORT_MARKED)),
                MenuEntry::Command(CommandId::new(ids::EXPORT_RESULTS)),
                MenuEntry::Command(CommandId::new(ids::EXPORT_ALL)),
                MenuEntry::Command(CommandId::new(ids::MERGE)),
                MenuEntry::Separator,
                MenuEntry::Command(CommandId::new(ids::EXTRACT_ATTACHMENTS)),
                MenuEntry::Separator,
                MenuEntry::Command(CommandId::new(ids::INFORMATION)),
                MenuEntry::Command(CommandId::new(ids::REBUILD)),
                MenuEntry::Command(CommandId::new(ids::CLEAR_CACHE)),
            ])
            .view(vec![
                MenuEntry::Command(CommandId::new(ids::SIDEBAR)),
                MenuEntry::Command(CommandId::new(ids::THREADED)),
                MenuEntry::Separator,
                MenuEntry::Command(CommandId::new(ids::MARKS)),
                MenuEntry::Command(CommandId::new(ids::BOOKMARKS)),
                MenuEntry::Separator,
                MenuEntry::Command(CommandId::new(ids::MARK)),
                MenuEntry::Command(CommandId::new(ids::BOOKMARK)),
                MenuEntry::Command(CommandId::new(ids::CLEAR_MARKS)),
                MenuEntry::Separator,
                MenuEntry::Command(CommandId::new(ids::LAYOUT_HORIZONTAL)),
                MenuEntry::Command(CommandId::new(ids::LAYOUT_VERTICAL)),
                MenuEntry::Command(CommandId::new(ids::LAYOUT_LIST)),
            ]);
        let commands = cx.new(|_| CommandRegistry::default());
        let focus = cx.focus_handle();
        let window_handle = window.window_handle();

        let keys = Rc::new(RefCell::new(RowKeys::default()));
        let key_source = keys.clone();
        let rows = cx.new(|_| PagedRows::new(move |index| key_source.borrow().key(index)));
        let marks: Rc<RefCell<BTreeSet<u64>>> = Rc::new(RefCell::new(BTreeSet::new()));
        let bookmarks: Rc<RefCell<BTreeSet<u64>>> = Rc::new(RefCell::new(BTreeSet::new()));
        let table = {
            let rows = rows.clone();
            let columns = message_columns(&marks, &bookmarks, date_format.clone());
            let store: Rc<dyn ColumnStore> = Rc::new(MemoryColumns::default());
            cx.new(|cx| {
                let mut table = TableView::paged(rows, columns, cx);
                table.set_autosave(store, "messages.list", cx);
                table.set_fill_width(true, cx);
                table.set_grid(GridLines::None, cx);
                table.set_row_height(row_height, cx);
                table
            })
        };

        let counts: Rc<RefCell<BTreeMap<String, usize>>> = Rc::new(RefCell::new(BTreeMap::new()));
        let reader = cx.new(|cx| ReaderView::new(window, date_format, cx));
        let search = cx.new(|cx| {
            let mut field = TextField::new(window, cx);
            field.set_size(ControlSize::Small, cx);
            field.set_search(true, cx);
            field.set_label("Search", cx);
            field.set_placeholder("Search messages", cx);
            field
        });
        let filters = FilterFields {
            from: filter_field(window, cx, "From"),
            to: filter_field(window, cx, "To"),
            cc: filter_field(window, cx, "Cc"),
            subject: filter_field(window, cx, "Subject"),
            body: filter_field(window, cx, "Message contents"),
            label: filter_field(window, cx, "Label"),
            filename: filter_field(window, cx, "Filename"),
            after: filter_field(window, cx, "After 2024-01-01"),
            before: filter_field(window, cx, "Before 2024-12-31"),
            size: filter_field(window, cx, "Size >1mb"),
        };
        let sources = cx.new(initial_sources);
        {
            let badge_counts = counts.clone();
            sources.update(cx, |list, cx| {
                list.set_row_accessories(
                    move |row| match badge_counts.borrow().get(row.id.as_str()) {
                        Some(count) => vec![RowAccessory::badge(*count)],
                        None => Vec::new(),
                    },
                    cx,
                );
            });
        }

        let initial_sort = sort_from_preference(settings.value().default_sort);
        let initial_direction = direction_from_preference(settings.value().default_direction);
        let mut view = Self {
            session,
            settings,
            commands,
            menus,
            action_menu: MenuModel {
                label: "Action".into(),
                entries: Vec::new(),
            },
            sources,
            counts,
            rows,
            table,
            reader,
            marks,
            bookmarks,
            list_only: None,
            keys,
            labels: Vec::new(),
            scope: Scope::All,
            search,
            search_query: String::new(),
            search_pending: false,
            search_error: None,
            search_history: Vec::new(),
            history_open: false,
            within_active: false,
            within_view: None,
            search_debounce: None,
            export_subscription: None,
            details_subscription: None,
            merge_subscription: None,
            preferences_subscription: None,
            filters,
            filters_open: false,
            filter_attachments: false,
            view_total: 0,
            selected_count: 0,
            sort: initial_sort,
            direction: initial_direction,
            lead: None,
            status: "No archive open".into(),
            last_error: None,
            focus,
            window_handle,
            pending_cache_clear: None,
            statistics: None,
            stats_pending: false,
            pump: Task::ready(()),
            _subscriptions: Vec::new(),
        };
        view.register_commands(window, cx);
        view.start_pump(cx);
        {
            let list = view.sources.clone();
            let subscription = cx.subscribe(&list, |view, _, event: &SourceListEvent, cx| {
                view.source_event(event, cx);
            });
            view._subscriptions.push(subscription);
        }
        let table = view.table.clone();
        let subscription = cx.subscribe(&table, |view, _, event: &TableEvent, cx| {
            view.table_event(event, cx);
        });
        view._subscriptions.push(subscription);
        let reader = view.reader.clone();
        let subscription = cx.subscribe_in(
            &reader,
            window,
            |view, _, event: &ReaderEvent, window, cx| {
                view.reader_event(event, window, cx);
            },
        );
        view._subscriptions.push(subscription);
        let search = view.search.clone();
        let subscription = cx.subscribe(&search, |view, _, event: &TextFieldEvent, cx| {
            view.search_event(event, cx);
        });
        view._subscriptions.push(subscription);
        view.sync_view_commands(cx);
        if let Some(path) = initial {
            view.open_archive(path, None, cx);
        }
        view
    }

    fn add_command(
        registry: &mut CommandRegistry,
        descriptor: CommandDescriptor,
        handler: impl Fn(&CommandId, &mut Window, &mut App) + 'static,
        cx: &mut Context<CommandRegistry>,
    ) {
        if let Err(error) = registry.register(descriptor, handler, cx) {
            tracing::warn!("command was not registered: {error}");
        }
    }

    fn register_commands(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let open = cx.listener(|view, _: &CommandId, window, cx| view.open_panel(window, cx));
        let close = cx.listener(|view, _: &CommandId, window, cx| view.close_archive(window, cx));
        let reopen = cx.listener(|view, _: &CommandId, window, cx| view.reopen(window, cx));
        let cancel = cx.listener(|view, _: &CommandId, _, cx| {
            view.session.cancel();
            view.status = "Cancelling\u{2026}".into();
            cx.notify();
        });
        let sidebar = cx.listener(|view, _: &CommandId, _, cx| view.toggle_sidebar(cx));
        let horizontal =
            cx.listener(|view, _: &CommandId, _, cx| view.set_layout(LayoutMode::Horizontal, cx));
        let vertical =
            cx.listener(|view, _: &CommandId, _, cx| view.set_layout(LayoutMode::Vertical, cx));
        let list = cx.listener(|view, _: &CommandId, _, cx| view.set_layout(LayoutMode::List, cx));
        let help = cx.listener(|view, _: &CommandId, window, cx| view.show_help(window, cx));
        let find = cx.listener(|view, _: &CommandId, window, cx| view.focus_search(window, cx));
        let threaded = cx.listener(|view, _: &CommandId, _, cx| view.toggle_threaded(cx));
        let marks = cx.listener(|view, _: &CommandId, _, cx| view.show_only(OnlyList::Marks, cx));
        let bookmarks =
            cx.listener(|view, _: &CommandId, _, cx| view.show_only(OnlyList::Bookmarks, cx));
        let mark = cx.listener(|view, _: &CommandId, _, cx| view.toggle_mark(cx));
        let bookmark = cx.listener(|view, _: &CommandId, _, cx| view.toggle_bookmark(cx));
        let clear_marks = cx.listener(|view, _: &CommandId, _, cx| view.clear_marks(cx));
        let export_selected = cx.listener(|view, _: &CommandId, window, cx| {
            view.open_export(ExportKind::Selected, window, cx)
        });
        let export_marked = cx.listener(|view, _: &CommandId, window, cx| {
            view.open_export(ExportKind::Marked, window, cx)
        });
        let export_results = cx.listener(|view, _: &CommandId, window, cx| {
            view.open_export(ExportKind::Results, window, cx)
        });
        let export_all = cx.listener(|view, _: &CommandId, window, cx| {
            view.open_export(ExportKind::All, window, cx)
        });
        let extract_attachments =
            cx.listener(|view, _: &CommandId, window, cx| view.extract_attachments(window, cx));
        let information =
            cx.listener(|view, _: &CommandId, window, cx| view.show_information(window, cx));
        let rebuild =
            cx.listener(|view, _: &CommandId, window, cx| view.confirm_rebuild(window, cx));
        let clear_cache =
            cx.listener(|view, _: &CommandId, window, cx| view.clear_cache(window, cx));
        let merge = cx.listener(|view, _: &CommandId, window, cx| view.merge_mailboxes(window, cx));
        let preferences =
            cx.listener(|view, _: &CommandId, window, cx| view.open_preferences(window, cx));
        let theme_aqua = cx.listener(|view, _: &CommandId, _, cx| {
            view.set_theme_family(ThemeFamily::Aqua, cx);
        });
        let theme_geist = cx.listener(|view, _: &CommandId, _, cx| {
            view.set_theme_family(ThemeFamily::Geist, cx);
        });
        let appearance_system = cx.listener(|view, _: &CommandId, _, cx| {
            view.set_appearance(None, cx);
        });
        let appearance_light = cx.listener(|view, _: &CommandId, _, cx| {
            view.set_appearance(Some(Appearance::Light), cx);
        });
        let appearance_dark = cx.listener(|view, _: &CommandId, _, cx| {
            view.set_appearance(Some(Appearance::Dark), cx);
        });
        self.commands.update(cx, |registry, cx| {
            Self::add_command(
                registry,
                CommandDescriptor::action(ids::OPEN, "Open").needs_input(),
                open,
                cx,
            );
            Self::add_command(
                registry,
                CommandDescriptor::action(ids::CLOSE, "Close"),
                close,
                cx,
            );
            Self::add_command(
                registry,
                CommandDescriptor::action(ids::REOPEN, "Reopen"),
                reopen,
                cx,
            );
            Self::add_command(
                registry,
                CommandDescriptor::action(ids::CANCEL, "Cancel"),
                cancel,
                cx,
            );
            Self::add_command(
                registry,
                CommandDescriptor::toggle(ids::SIDEBAR, "Show Sidebar", true)
                    .shortcut("secondary-b"),
                sidebar,
                cx,
            );
            Self::add_command(
                registry,
                CommandDescriptor::radio(
                    ids::LAYOUT_HORIZONTAL,
                    "List Above Reader",
                    "layout",
                    true,
                ),
                horizontal,
                cx,
            );
            Self::add_command(
                registry,
                CommandDescriptor::radio(
                    ids::LAYOUT_VERTICAL,
                    "List Beside Reader",
                    "layout",
                    false,
                ),
                vertical,
                cx,
            );
            Self::add_command(
                registry,
                CommandDescriptor::radio(ids::LAYOUT_LIST, "List Only", "layout", false),
                list,
                cx,
            );
            Self::add_command(
                registry,
                CommandDescriptor::action(ids::HELP, "mbox Help").needs_input(),
                help,
                cx,
            );
            Self::add_command(
                registry,
                CommandDescriptor::action(menu_ids::FIND, "Find").shortcut("secondary-f"),
                find,
                cx,
            );
            Self::add_command(
                registry,
                CommandDescriptor::toggle(ids::THREADED, "Threaded View", false)
                    .shortcut("secondary-t"),
                threaded,
                cx,
            );
            Self::add_command(
                registry,
                CommandDescriptor::toggle(ids::MARKS, "Marks", false),
                marks,
                cx,
            );
            Self::add_command(
                registry,
                CommandDescriptor::toggle(ids::BOOKMARKS, "Bookmarks", false),
                bookmarks,
                cx,
            );
            Self::add_command(
                registry,
                CommandDescriptor::action(ids::MARK, "Mark"),
                mark,
                cx,
            );
            Self::add_command(
                registry,
                CommandDescriptor::action(ids::BOOKMARK, "Bookmark"),
                bookmark,
                cx,
            );
            Self::add_command(
                registry,
                CommandDescriptor::action(ids::CLEAR_MARKS, "Clear Marks"),
                clear_marks,
                cx,
            );
            Self::add_command(
                registry,
                CommandDescriptor::action(ids::EXPORT_SELECTED, "Export Selected\u{2026}"),
                export_selected,
                cx,
            );
            Self::add_command(
                registry,
                CommandDescriptor::action(ids::EXPORT_MARKED, "Export Marked\u{2026}"),
                export_marked,
                cx,
            );
            Self::add_command(
                registry,
                CommandDescriptor::action(ids::EXPORT_RESULTS, "Export Results\u{2026}"),
                export_results,
                cx,
            );
            Self::add_command(
                registry,
                CommandDescriptor::action(ids::EXPORT_ALL, "Export All\u{2026}"),
                export_all,
                cx,
            );
            Self::add_command(
                registry,
                CommandDescriptor::action(ids::EXTRACT_ATTACHMENTS, "Extract Attachments\u{2026}"),
                extract_attachments,
                cx,
            );
            Self::add_command(
                registry,
                CommandDescriptor::action(ids::INFORMATION, "Archive Information\u{2026}"),
                information,
                cx,
            );
            Self::add_command(
                registry,
                CommandDescriptor::action(ids::REBUILD, "Rebuild Index\u{2026}"),
                rebuild,
                cx,
            );
            Self::add_command(
                registry,
                CommandDescriptor::action(ids::CLEAR_CACHE, "Clear Cache"),
                clear_cache,
                cx,
            );
            Self::add_command(
                registry,
                CommandDescriptor::action(ids::MERGE, "Merge Mailboxes\u{2026}"),
                merge,
                cx,
            );
            Self::add_command(
                registry,
                CommandDescriptor::action(menu_ids::PREFERENCES, "Preferences\u{2026}"),
                preferences,
                cx,
            );
            Self::add_command(
                registry,
                CommandDescriptor::radio(ids::THEME_AQUA, "Aqua", "theme.family", true),
                theme_aqua,
                cx,
            );
            Self::add_command(
                registry,
                CommandDescriptor::radio(ids::THEME_GEIST, "Geist", "theme.family", false),
                theme_geist,
                cx,
            );
            Self::add_command(
                registry,
                CommandDescriptor::radio(
                    ids::APPEARANCE_SYSTEM,
                    "Follow System",
                    "theme.appearance",
                    true,
                ),
                appearance_system,
                cx,
            );
            Self::add_command(
                registry,
                CommandDescriptor::radio(ids::APPEARANCE_LIGHT, "Light", "theme.appearance", false),
                appearance_light,
                cx,
            );
            Self::add_command(
                registry,
                CommandDescriptor::radio(ids::APPEARANCE_DARK, "Dark", "theme.appearance", false),
                appearance_dark,
                cx,
            );
        });
        self.menus.install(&self.commands, cx);
        self.sync_recent(cx);
        match self.commands.read(cx).bindings(CONTEXT, cx) {
            Ok(keys) => cx.bind_keys(keys),
            Err(error) => tracing::warn!("key bindings were not installed: {error}"),
        }
    }

    /// Drain one burst of worker events and apply it. The window does this
    /// from its timer; tests and embedders may call it directly.
    pub fn drain_once(&mut self, cx: &mut Context<Self>) -> usize {
        let updates = self.session.pump(PUMP_EVENTS);
        let count = updates.len();
        for update in updates {
            self.apply(update, cx);
        }
        count
    }

    /// Messages in the current view.
    #[must_use]
    pub fn message_count(&self) -> u64 {
        self.view_total
    }

    /// Selected rows, as the status line counts them.
    #[must_use]
    pub fn selected_count(&self) -> usize {
        self.selected_count
    }

    /// The status line as currently composed.
    #[must_use]
    pub fn status(&self) -> &str {
        &self.status
    }

    /// The last error that was shown in the status line.
    #[must_use]
    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    /// Whether archive statistics have been computed for the open archive.
    #[must_use]
    pub fn has_information(&self) -> bool {
        self.statistics.is_some()
    }

    /// The reader pane.
    #[must_use]
    pub fn reader(&self) -> &Entity<ReaderView> {
        &self.reader
    }

    /// Select the row at `index` and show it in the reader. Keyboard
    /// navigation uses this, and so do tests that need a known lead.
    pub fn select_row(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(sequence) = self.keys.borrow().sequence_at(index) else {
            return;
        };
        self.rows.update(cx, |rows, cx| {
            rows.select(index);
            cx.notify();
        });
        self.lead = Some(sequence);
        self.session.select(Some(sequence));
        self.selected_count = self.rows.read(cx).selected_count();
        self.show_message(sequence, cx);
        self.update_status(cx);
        cx.notify();
    }

    /// Set the search field and run the query. `SearchScope::WithinResults`
    /// freezes the current result view as the search scope. History, commands
    /// and tests use this.
    pub fn run_search(
        &mut self,
        query: impl Into<String>,
        scope: SearchScope,
        cx: &mut Context<Self>,
    ) {
        let query = query.into();
        self.search
            .update(cx, |field, cx| field.set_text(query, cx));
        self.within_active = scope.is_within();
        self.within_view = if scope.is_within() {
            self.session.view().map(|view| view.id)
        } else {
            None
        };
        self.commit_search(cx);
    }

    /// The last query that reached the backend.
    #[must_use]
    pub fn committed_query(&self) -> &str {
        &self.search_query
    }

    /// The inline search error, when the parser rejected a term.
    #[must_use]
    pub fn search_error(&self) -> Option<&str> {
        self.search_error.as_deref()
    }

    /// The text currently in the search field.
    #[must_use]
    pub fn search_text(&self, cx: &App) -> String {
        self.search.read(cx).text().to_string()
    }

    /// The number of messages marked in this session.
    #[must_use]
    pub fn mark_count(&self) -> usize {
        self.marks.borrow().len()
    }

    /// The number of locally bookmarked messages.
    #[must_use]
    pub fn bookmark_count(&self) -> usize {
        self.bookmarks.borrow().len()
    }

    /// Whether the list is currently grouped into threads.
    #[must_use]
    pub fn is_threaded(&self) -> bool {
        self.settings.value().threaded
    }

    /// Group or ungroup the list, keeping the query and scope.
    pub fn set_threaded(&mut self, grouping: RowGrouping, cx: &mut Context<Self>) {
        if self.settings.value().threaded == grouping.is_threaded() {
            return;
        }
        self.settings
            .update(|settings| settings.threaded = grouping.is_threaded());
        self.sync_view_commands(cx);
        self.refresh_view(cx);
    }

    /// Show the session marks list, or return to the previous scope.
    pub fn view_marks(&mut self, cx: &mut Context<Self>) {
        self.show_only(OnlyList::Marks, cx);
    }

    /// Show the bookmark list, or return to the previous scope.
    pub fn view_bookmarks(&mut self, cx: &mut Context<Self>) {
        self.show_only(OnlyList::Bookmarks, cx);
    }

    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search.read(cx).focus_handle(cx).focus(window, cx);
    }

    /// Poll the worker lanes. A frame drains a bounded burst; while idle the
    /// interval is longer, so an open window does not spin.
    fn start_pump(&mut self, cx: &mut Context<Self>) {
        self.pump = cx.spawn(async move |this, cx| {
            let mut idle = false;
            loop {
                let delay = if idle { 120 } else { 16 };
                cx.background_executor()
                    .timer(Duration::from_millis(delay))
                    .await;
                let outcome = this.update(cx, |view, cx| view.drain_once(cx));
                match outcome {
                    Ok(count) => idle = count == 0,
                    Err(_) => break,
                }
            }
        });
    }

    fn apply(&mut self, update: SessionUpdate, cx: &mut Context<Self>) {
        match update {
            SessionUpdate::Opened(info) => {
                self.keys.borrow_mut().clear();
                self.labels.clear();
                self.scope = Scope::All;
                self.reader.update(cx, |reader, cx| reader.clear(cx));
                self.reset_search(cx);
                self.marks.borrow_mut().clear();
                let bookmarks = self.settings.bookmarks(&info.source);
                *self.bookmarks.borrow_mut() = bookmarks;
                self.list_only = None;
                self.view_total = info.message_count;
                self.sort = sort_from_preference(self.settings.value().default_sort);
                self.direction = direction_from_preference(self.settings.value().default_direction);
                self.lead = None;
                self.selected_count = 0;
                self.last_error = None;
                self.statistics = None;
                self.stats_pending = false;
                self.rows.update(cx, |rows, cx| {
                    rows.clear_selection();
                    rows.set_shape(0, 0);
                    cx.notify();
                });
                self.settings.note_recent(&info.source);
                self.sync_recent(cx);
                self.rebuild_sources(cx);
                self.status = format!("Opening {}\u{2026}", display_name(&info.source)).into();
                self.refresh_view(cx);
                self.sync_view_commands(cx);
                if let Err(error) = self.session.request_labels() {
                    self.report_session(error, cx);
                }
            }
            SessionUpdate::OpenFailed(message) => {
                self.last_error = Some(message);
                self.status = "The archive could not be opened".into();
            }
            SessionUpdate::Closed => {
                self.keys.borrow_mut().clear();
                self.view_total = 0;
                self.lead = None;
                self.selected_count = 0;
                self.labels.clear();
                self.scope = Scope::All;
                self.reader.update(cx, |reader, cx| reader.clear(cx));
                self.reset_search(cx);
                self.marks.borrow_mut().clear();
                self.bookmarks.borrow_mut().clear();
                self.list_only = None;
                self.rows.update(cx, |rows, cx| {
                    rows.clear_selection();
                    rows.set_shape(0, 0);
                    cx.notify();
                });
                self.rebuild_sources(cx);
                self.status = "No archive open".into();
                if let Some(path) = self.pending_cache_clear.take() {
                    self.finish_cache_clear(&path);
                }
            }
            SessionUpdate::ViewBuilt(view) => {
                let count = usize::try_from(view.total).unwrap_or(usize::MAX);
                self.view_total = view.total;
                self.search_pending = false;
                self.search_error = None;
                self.lead = None;
                self.selected_count = 0;
                self.keys.borrow_mut().clear();
                self.session.select(None);
                self.reader.update(cx, |reader, cx| reader.clear(cx));
                self.rows.update(cx, |rows, cx| {
                    rows.clear_selection();
                    rows.set_shape(view.id, count);
                    cx.notify();
                });
                self.status = if count == 0 {
                    "No matching messages".into()
                } else {
                    String::new().into()
                };
                self.update_status(cx);
                if let Err(error) = self.session.request_page(0, FIRST_PAGE) {
                    self.report_session(error, cx);
                }
            }
            SessionUpdate::ViewFailed(message) => {
                self.search_pending = false;
                self.search_error = Some(message.clone());
                self.last_error = Some(message.clone());
                self.status = format!(
                    "The search failed; still showing the previous {} messages: {message}",
                    self.view_total
                )
                .into();
            }
            SessionUpdate::Labels(labels) => {
                self.labels = labels;
                self.rebuild_sources(cx);
            }
            SessionUpdate::Page {
                view,
                offset,
                total,
                rows,
            } => {
                self.view_total = total;
                let start = usize::try_from(offset).unwrap_or(usize::MAX);
                {
                    let mut keys = self.keys.borrow_mut();
                    for (position, row) in rows.iter().enumerate() {
                        keys.insert(start + position, row.id.sequence);
                    }
                    keys.trim(start..start.saturating_add(rows.len()));
                }
                let inserted = self.rows.update(cx, |model, cx| {
                    let inserted = model.insert_page(view, start, rows);
                    cx.notify();
                    inserted
                });
                if inserted > 0 {
                    self.resolve_pending_lead(cx);
                }
                self.update_status(cx);
            }
            SessionUpdate::Progress(progress) => {
                self.status = progress_line(&progress).into();
            }
            SessionUpdate::Failed(message) => {
                if self.search_pending {
                    self.search_error = Some(message.clone());
                    self.search_pending = false;
                }
                self.last_error = Some(message.clone());
                self.status = message.into();
            }
            SessionUpdate::Preview { sequence, preview } => {
                self.reader.update(cx, |reader, cx| {
                    reader.show(sequence, *preview, cx);
                });
                self.request_next_raw(cx);
            }
            SessionUpdate::RawPage { sequence, page } => {
                self.reader.update(cx, |reader, cx| {
                    reader.append_raw(sequence, page, cx);
                });
                self.request_next_raw(cx);
            }
            SessionUpdate::AttachmentSaved { path, .. } => {
                self.status = format!("Saved attachment to {}", path.display()).into();
            }
            SessionUpdate::AttachmentsExported(report) => {
                self.status = format!(
                    "Saved {} attachment files to {}",
                    report.written,
                    report.destination.display()
                )
                .into();
            }
            SessionUpdate::BodySaved { path, .. } => {
                self.status = format!("Saved the full body to {}", path.display()).into();
            }
            SessionUpdate::Exported(report) => {
                self.status = report.summary().into();
            }
            SessionUpdate::Statistics(stats) => {
                self.statistics = Some(stats);
                if self.stats_pending {
                    self.stats_pending = false;
                    let handle = self.window_handle;
                    cx.defer(move |cx| {
                        let _ = handle.update(cx, |root, window, cx| {
                            if let Ok(view) = root.downcast::<AppView>() {
                                view.update(cx, |view, cx| view.present_information(window, cx));
                            }
                        });
                    });
                }
            }
            SessionUpdate::Merged(report) => {
                self.status = report.summary().into();
            }
            SessionUpdate::MergeProgress(progress) => {
                self.status = progress_line(&progress).into();
            }
            SessionUpdate::MergeFailed(message) => {
                self.last_error = Some(message.clone());
                self.status = message.into();
            }
            // A worker event this build does not know yet carries no state
            // the window can apply, so it only needs a repaint.
            _ => {}
        }
        cx.notify();
    }

    /// Ask for the reader's next raw page when it still wants one.
    fn request_next_raw(&mut self, cx: &mut Context<Self>) {
        let next = self
            .reader
            .update(cx, |reader, _| reader.next_raw_request());
        let Some((sequence, offset)) = next else {
            return;
        };
        if let Err(error) = self
            .session
            .request_raw_page(sequence, offset, crate::reader::RAW_PAGE)
        {
            self.reader.update(cx, |reader, cx| reader.fail_raw(cx));
            self.report_session(error, cx);
        }
    }

    /// Show a message in the reader: its row metadata at once, then the body.
    fn show_message(&mut self, sequence: u64, cx: &mut Context<Self>) {
        let index = self.rows.update(cx, |rows, _| rows.locate_lead());
        let row = index.and_then(|index| self.rows.read(cx).row(index).cloned());
        self.reader
            .update(cx, |reader, cx| reader.begin(sequence, row.as_ref(), cx));
        if let Err(error) = self.session.request_preview(sequence) {
            self.reader.update(cx, |reader, cx| {
                reader.fail(sequence, error.to_string(), cx)
            });
            self.report_session(error, cx);
        }
    }

    fn reader_event(&mut self, event: &ReaderEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            ReaderEvent::SaveAttachment {
                sequence,
                part_index,
            } => self.save_attachment(*sequence, *part_index, window, cx),
            ReaderEvent::SaveAllAttachments { sequence } => {
                self.save_all_attachments(*sequence, window, cx);
            }
            ReaderEvent::SaveFullBody { sequence } => {
                self.save_full_body(*sequence, window, cx);
            }
            ReaderEvent::ExportHtml { sequence } => {
                self.export_html(*sequence, window, cx);
            }
            ReaderEvent::RawPage { sequence, offset } => {
                if let Err(error) =
                    self.session
                        .request_raw_page(*sequence, *offset, crate::reader::RAW_PAGE)
                {
                    self.reader.update(cx, |reader, cx| reader.fail_raw(cx));
                    self.report_session(error, cx);
                }
            }
            ReaderEvent::Dismiss => {
                self.table.read(cx).focus_handle(cx).focus(window, cx);
            }
        }
    }

    fn save_attachment(
        &mut self,
        sequence: u64,
        part_index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = self
            .reader
            .read(cx)
            .preview()
            .and_then(|preview| {
                preview
                    .attachments
                    .iter()
                    .find(|attachment| attachment.part_index == part_index)
            })
            .map(|attachment| attachment.filename.clone())
            .unwrap_or_else(|| format!("attachment-{part_index}"));
        let provider = Rc::new(StdFsProvider::new());
        let view = cx.entity();
        SavePanel::new(provider)
            .name(name)
            .confirmation_label("Save")
            .on_finish(move |outcome, cx| {
                let Some(path) = outcome.first_path() else {
                    return;
                };
                view.update(cx, |view, cx| {
                    match view
                        .session
                        .extract_attachment(sequence, part_index, path.clone())
                    {
                        Ok(()) => {
                            view.status = format!("Saving {}", path.display()).into();
                        }
                        Err(error) => view.report_session(error, cx),
                    }
                    cx.notify();
                });
            })
            .begin_sheet(window.window_handle(), window, cx);
    }

    fn save_all_attachments(&mut self, sequence: u64, window: &mut Window, cx: &mut Context<Self>) {
        let provider = Rc::new(StdFsProvider::new());
        let view = cx.entity();
        OpenPanel::new(provider)
            .title("Save Attachments")
            .allows_multiple(false)
            .can_choose_files(false)
            .can_choose_directories(true)
            .on_finish(move |outcome, cx| {
                let Some(directory) = outcome.paths.first().cloned() else {
                    return;
                };
                view.update(cx, |view, cx| {
                    match view.session.export_attachments(
                        ExportScope::Selected(vec![sequence]),
                        ExportNaming::DateSubject,
                        directory,
                    ) {
                        Ok(()) => view.status = "Saving attachments\u{2026}".into(),
                        Err(error) => view.report_session(error, cx),
                    }
                    cx.notify();
                });
            })
            .begin_sheet(window.window_handle(), window, cx);
    }

    fn save_full_body(&mut self, sequence: u64, window: &mut Window, cx: &mut Context<Self>) {
        let provider = Rc::new(StdFsProvider::new());
        let view = cx.entity();
        SavePanel::new(provider)
            .name(format!("message-{sequence}.txt"))
            .confirmation_label("Save")
            .on_finish(move |outcome, cx| {
                let Some(path) = outcome.first_path() else {
                    return;
                };
                view.update(cx, |view, cx| {
                    match view.session.save_full_body(sequence, path.clone()) {
                        Ok(()) => {
                            view.status = format!("Saving {}", path.display()).into();
                        }
                        Err(error) => view.report_session(error, cx),
                    }
                    cx.notify();
                });
            })
            .begin_sheet(window.window_handle(), window, cx);
    }

    fn export_html(&mut self, sequence: u64, window: &mut Window, cx: &mut Context<Self>) {
        let provider = Rc::new(StdFsProvider::new());
        let view = cx.entity();
        OpenPanel::new(provider)
            .title("Export Message as HTML")
            .allows_multiple(false)
            .can_choose_files(false)
            .can_choose_directories(true)
            .on_finish(move |outcome, cx| {
                let Some(directory) = outcome.paths.first().cloned() else {
                    return;
                };
                view.update(cx, |view, cx| {
                    match view.session.export(
                        ExportScope::Selected(vec![sequence]),
                        ExportOptions {
                            format: ExportFormat::Html,
                            ..ExportOptions::default()
                        },
                        directory,
                    ) {
                        Ok(()) => {
                            view.status = "Exporting sanitized HTML\u{2026}".into();
                        }
                        Err(error) => view.report_session(error, cx),
                    }
                    cx.notify();
                });
            })
            .begin_sheet(window.window_handle(), window, cx);
    }

    fn report_session(&mut self, error: SessionError, cx: &mut Context<Self>) {
        self.last_error = Some(error.to_string());
        self.status = error.to_string().into();
        cx.notify();
    }

    fn update_status(&mut self, cx: &mut Context<Self>) {
        if self.view_total == 0 {
            self.status = "No matching messages".into();
            cx.notify();
            return;
        }
        let scope = match &self.scope {
            Scope::All => "All Messages".to_string(),
            Scope::Label(label) => label.clone(),
        };
        let direction = match self.direction {
            Direction::Ascending => "ascending",
            Direction::Descending => "descending",
            // Any other direction still sorts one way or the other; the
            // generic word names the axis without claiming which end.
            _ => "sorted",
        };
        let selected = if self.selected_count > 0 {
            format!(", {} selected", self.selected_count)
        } else {
            String::new()
        };
        self.status = format!(
            "{scope}: {} messages{selected} \u{00b7} {}, {direction}",
            self.view_total,
            sort_label(self.sort)
        )
        .into();
        cx.notify();
    }

    fn open_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let provider = Rc::new(StdFsProvider::new());
        let view = cx.entity();
        OpenPanel::new(provider)
            .title("Open Mailbox")
            .allows_multiple(false)
            .can_choose_files(true)
            .can_choose_directories(false)
            .file_type_filter("Mailboxes", ["mbox", "mbx"])
            .allows_other_types(true)
            .on_finish(move |outcome, cx| {
                if let Some(path) = outcome.paths.first() {
                    view.update(cx, |view, cx| view.open_archive(path.clone(), None, cx));
                }
            })
            .run_modal(window, cx);
    }

    fn open_archive(&mut self, path: PathBuf, window: Option<&mut Window>, cx: &mut Context<Self>) {
        if !path.is_file() {
            let message = format!("{} does not exist or is not a file.", path.display());
            self.last_error = Some(message.clone());
            self.status = message.clone().into();
            if let Some(window) = window {
                Alert::new("File Not Found")
                    .message(message)
                    .informative("Choose another archive with File > Open.")
                    .button(AlertButton::new("ok", "OK").role(AlertRole::Default))
                    .window_title("mbox")
                    .run_modal(window, cx);
            }
            cx.notify();
            return;
        }
        match self.session.open(&path) {
            Ok(_) => {
                self.last_error = None;
                self.status = format!("Opening {}\u{2026}", display_name(&path)).into();
                self.keys.borrow_mut().clear();
                self.labels.clear();
                self.scope = Scope::All;
                self.reset_search(cx);
                self.view_total = 0;
                self.lead = None;
                self.selected_count = 0;
                self.rows.update(cx, |rows, cx| {
                    rows.clear_selection();
                    rows.set_shape(0, 0);
                    cx.notify();
                });
                self.rebuild_sources(cx);
            }
            Err(error) => {
                self.last_error = Some(error.to_string());
                self.status = error.to_string().into();
            }
        }
        cx.notify();
    }

    fn close_archive(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if let Err(error) = self.session.close() {
            self.report_session(error, cx);
        } else {
            self.status = "Closing\u{2026}".into();
        }
        cx.notify();
    }

    fn reopen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(archive) = self.session.archive() else {
            self.open_panel(window, cx);
            return;
        };
        let path = archive.source.clone();
        self.open_archive(path, Some(window), cx);
    }

    fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.settings.update(|settings| {
            settings.sidebar.expanded = !settings.sidebar.expanded;
        });
        self.sync_view_commands(cx);
        cx.notify();
    }

    fn set_layout(&mut self, layout: LayoutMode, cx: &mut Context<Self>) {
        self.settings.update(|settings| settings.layout = layout);
        self.sync_view_commands(cx);
        cx.notify();
    }

    fn source_event(&mut self, event: &SourceListEvent, cx: &mut Context<Self>) {
        let SourceListEvent::Selected(id) = event else {
            return;
        };
        let next = if id == "all" {
            Scope::All
        } else if let Some(label) = id.strip_prefix("label:") {
            Scope::Label(label.to_string())
        } else {
            return;
        };
        if next == self.scope && self.list_only.is_none() {
            return;
        }
        self.scope = next;
        self.list_only = None;
        self.within_active = false;
        self.within_view = None;
        self.sync_view_commands(cx);
        self.refresh_view(cx);
    }

    fn view_spec(&self) -> ViewSpec {
        let label = match &self.scope {
            Scope::All => None,
            Scope::Label(label) => Some(label.clone()),
        };
        let within = if self.within_active {
            self.within_view
                .or_else(|| self.session.view().map(|view| view.id))
        } else {
            None
        };
        let only = match self.list_only {
            Some(OnlyList::Marks) => Some(self.marks.borrow().iter().copied().collect()),
            Some(OnlyList::Bookmarks) => Some(self.bookmarks.borrow().iter().copied().collect()),
            None => None,
        };
        ViewSpec {
            query: if only.is_some() {
                String::new()
            } else {
                self.search_query.clone()
            },
            label: if only.is_some() { None } else { label },
            sort: self.sort,
            direction: self.direction,
            threaded: self.settings.value().threaded,
            within: if only.is_some() { None } else { within },
            only,
        }
    }

    /// Submit the current scope's view. The previous rows stay until the new
    /// view is published, so a busy lane never blanks the list.
    fn request_current_view(&mut self, cx: &mut Context<Self>) -> Result<(), SessionError> {
        if self.within_active {
            self.within_view = self
                .within_view
                .or_else(|| self.session.view().map(|view| view.id));
        }
        let spec = self.view_spec();
        self.status = if self.search_query.is_empty() {
            "Building the view\u{2026}".into()
        } else {
            "Searching\u{2026}".into()
        };
        let result = self.session.request_view(spec);
        if result.is_err() {
            self.search_pending = false;
        }
        cx.notify();
        result
    }

    /// Restart the view after a non-search control changed, reporting a busy
    /// or closed lane without discarding the visible results.
    fn refresh_view(&mut self, cx: &mut Context<Self>) {
        if let Err(error) = self.request_current_view(cx) {
            self.report_session(error, cx);
        }
    }

    fn apply_filters(&mut self, cx: &mut Context<Self>) {
        let mut terms: Vec<String> = Vec::new();
        for (field, control) in [
            ("from", &self.filters.from),
            ("to", &self.filters.to),
            ("cc", &self.filters.cc),
            ("subject", &self.filters.subject),
            ("body", &self.filters.body),
            ("label", &self.filters.label),
            ("filename", &self.filters.filename),
        ] {
            let value = control.read(cx).text().to_string();
            match search::field_term(field, &value) {
                Ok(Some(term)) => terms.push(term),
                Ok(None) => {}
                Err(error) => {
                    self.search_error = Some(error);
                    cx.notify();
                    return;
                }
            }
        }
        for (prefix, control) in [
            ("after", &self.filters.after),
            ("before", &self.filters.before),
            ("size", &self.filters.size),
        ] {
            let value = control.read(cx).text().to_string();
            match search::filter_term(prefix, &value) {
                Ok(Some(term)) => terms.push(term),
                Ok(None) => {}
                Err(error) => {
                    self.search_error = Some(error);
                    cx.notify();
                    return;
                }
            }
        }
        if self.filter_attachments {
            terms.push("has:attachment".to_string());
        }
        if terms.is_empty() {
            self.filters_open = false;
            cx.notify();
            return;
        }
        let addition = terms.join(" ");
        let current = self.search.read(cx).text().trim().to_string();
        let combined = if current.is_empty() {
            addition
        } else {
            format!("{current} {addition}")
        };
        if let Some(term) = query_problems(&combined).first() {
            self.search_error = Some(format!(
                "The filters cannot be combined with the current search: {term}."
            ));
            cx.notify();
            return;
        }
        self.search
            .update(cx, |field, cx| field.set_text(combined, cx));
        self.filters_open = false;
        self.commit_search(cx);
    }

    fn filter_panel(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let scale = scaling::effective(cx);
        let theme = cx.theme().clone();
        let attachments = Checkbox::new("filter-attachments", "Has attachment")
            .size(ControlSize::Small)
            .checked(self.filter_attachments)
            .on_change(cx.listener(|view, state: &CheckState, _, cx| {
                view.filter_attachments = *state == CheckState::On;
                cx.notify();
            }));
        let apply = Button::new("filter-apply", "Apply Filters")
            .size(ControlSize::Small)
            .on_click(cx.listener(|view, _, _, cx| view.apply_filters(cx)));
        let close = Button::new("filter-close", "Cancel")
            .size(ControlSize::Small)
            .on_click(cx.listener(|view, _, _, cx| {
                view.filters_open = false;
                cx.notify();
            }));
        let mut first = div().flex().items_end().gap(scale.ui_px(6.));
        for (label, control) in [
            ("Sender (From)", &self.filters.from),
            ("To", &self.filters.to),
            ("Cc", &self.filters.cc),
            ("Subject", &self.filters.subject),
            ("Message Contents", &self.filters.body),
        ] {
            first = first.child(label_control(label, control.clone(), cx));
        }
        let mut second = div().flex().items_end().gap(scale.ui_px(6.));
        for (label, control) in [
            ("Label", &self.filters.label),
            ("Filename", &self.filters.filename),
            ("After", &self.filters.after),
            ("Before", &self.filters.before),
            ("Size", &self.filters.size),
        ] {
            second = second.child(label_control(label, control.clone(), cx));
        }
        div()
            .flex()
            .flex_col()
            .gap(scale.ui_px(6.))
            .p(scale.ui_px(8.))
            .border_t_1()
            .border_color(silvestris::convert::hsla(theme.colors.separator))
            .child(first)
            .child(second)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(scale.ui_px(8.))
                    .child(attachments)
                    .child(apply)
                    .child(close),
            )
            .into_any_element()
    }

    fn search_row(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let scale = scaling::effective(cx);
        let theme = cx.theme().clone();
        let search = self.search.clone();
        let scope = ScopeBar::new(
            "search-scope",
            "Search scope",
            vec![
                ScopeChoice::new("all", "All Messages"),
                ScopeChoice::new("within", "Within Results"),
            ],
        )
        .selected(if self.within_active { "within" } else { "all" })
        .on_select(cx.listener(|view, id: &SharedString, _, cx| {
            let scope = if id.as_ref() == "within" {
                SearchScope::WithinResults
            } else {
                SearchScope::All
            };
            view.set_within_scope(scope, cx);
        }));
        let run = Button::new("search-run", "Search")
            .size(ControlSize::Small)
            .on_click(cx.listener(|view, _, _, cx| view.commit_search(cx)));
        let clear = Button::new("search-clear", "Clear")
            .size(ControlSize::Small)
            .on_click(cx.listener(|view, _, _, cx| view.clear_search(cx)));
        let history = Button::new("search-history", "History")
            .size(ControlSize::Small)
            .on_click(cx.listener(|view, _, _, cx| {
                view.history_open = !view.history_open;
                cx.notify();
            }));
        let syntax = Button::new("search-syntax", "Syntax\u{2026}")
            .size(ControlSize::Small)
            .on_click(cx.listener(|view, _, window, cx| view.show_syntax_help(window, cx)));
        let filters = Button::new(
            "search-filters",
            if self.filters_open {
                "Hide Filters"
            } else {
                "Filters\u{2026}"
            },
        )
        .size(ControlSize::Small)
        .on_click(cx.listener(|view, _, _, cx| {
            view.filters_open = !view.filters_open;
            cx.notify();
        }));
        let error = self.search_error.clone();
        let draft = search.read(cx).text().trim().to_string();
        let hint = if self.search_pending {
            Some("Searching\u{2026}".to_string())
        } else if !draft.is_empty() && draft != self.search_query {
            if query_needs_body_scan(&draft) {
                Some("Press Return or Search to scan message contents.".to_string())
            } else {
                Some("Press Return or Search to run this search.".to_string())
            }
        } else {
            None
        };
        let searching = self.search_pending;
        let mut history_list = div().flex().flex_wrap().gap(scale.ui_px(4.));
        if self.history_open {
            for (index, query) in self.search_history.iter().take(8).cloned().enumerate() {
                history_list = history_list.child(
                    Button::new(
                        SharedString::from(format!("search-history-{index}")),
                        SharedString::from(query),
                    )
                    .size(ControlSize::Mini)
                    .on_click(cx.listener(move |view, _, _, cx| view.use_history(index, cx))),
                );
            }
        }
        let panel = self.filters_open.then(|| self.filter_panel(cx));
        div()
            .flex()
            .flex_col()
            .gap(scale.ui_px(4.))
            .px(scale.ui_px(8.))
            .py(scale.ui_px(6.))
            .border_b_1()
            .border_color(silvestris::convert::hsla(theme.colors.separator))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(scale.ui_px(6.))
                    .child(div().flex_1().min_w(scale.ui_px(180.)).child(search))
                    .child(scope)
                    .child(run)
                    .child(clear)
                    .child(history)
                    .child(syntax)
                    .child(filters),
            )
            .when(searching, |row| {
                row.child(
                    div()
                        .text_size(scale.font_px(theme.type_.size_small))
                        .text_color(silvestris::convert::hsla(theme.colors.text_secondary))
                        .child("Searching\u{2026}"),
                )
            })
            .when_some(hint.filter(|_| !searching), |row, hint| {
                row.child(
                    div()
                        .text_size(scale.font_px(theme.type_.size_small))
                        .text_color(silvestris::convert::hsla(theme.colors.text_secondary))
                        .child(hint),
                )
            })
            .when(self.history_open, |row| row.child(history_list))
            .when_some(error, |row, error| {
                row.child(
                    div()
                        .text_size(scale.font_px(theme.type_.size_small))
                        .text_color(silvestris::convert::hsla(theme.colors.error))
                        .child(error),
                )
            })
            .when_some(panel, |row, panel| row.child(panel))
            .into_any_element()
    }

    fn reset_search(&mut self, cx: &mut Context<Self>) {
        self.search_debounce = None;
        self.search.update(cx, |field, cx| field.set_text("", cx));
        self.search_query.clear();
        self.search_pending = false;
        self.search_error = None;
        self.within_active = false;
        self.within_view = None;
        self.history_open = false;
        self.filters_open = false;
        self.filter_attachments = false;
    }

    fn search_event(&mut self, event: &TextFieldEvent, cx: &mut Context<Self>) {
        match event {
            TextFieldEvent::Changed => {
                let text = self.search.read(cx).text().to_string();
                self.search_error = query_problems(&text).first().map(|term| {
                    format!("The search does not understand {term}; see Syntax for the filters.")
                });
                self.schedule_search(cx);
                cx.notify();
            }
            TextFieldEvent::Submitted => self.commit_search(cx),
            TextFieldEvent::EndedEditing => {}
        }
    }

    /// Commit a cheap metadata search after the user stops typing. Queries
    /// that need the body scan wait for Return or the Search button.
    fn schedule_search(&mut self, cx: &mut Context<Self>) {
        self.search_debounce = None;
        let text = self.search.read(cx).text().trim().to_string();
        if text == self.search_query
            || text.is_empty()
            || !query_problems(&text).is_empty()
            || query_needs_body_scan(&text)
        {
            return;
        }
        let generation = self.session.generation();
        let expected = text;
        self.search_debounce = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(350))
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.session.generation() != generation {
                    return;
                }
                let current = view.search.read(cx).text().trim().to_string();
                if current != expected || !query_problems(&current).is_empty() {
                    return;
                }
                view.commit_search(cx);
            });
        }));
    }

    fn commit_search(&mut self, cx: &mut Context<Self>) {
        self.search_debounce = None;
        let text = self.search.read(cx).text().trim().to_string();
        if let Some(term) = query_problems(&text).first() {
            self.search_error = Some(format!(
                "The search does not understand {term}; see Syntax for the filters."
            ));
            self.search_pending = false;
            cx.notify();
            return;
        }
        self.search_error = None;
        if !text.is_empty() {
            self.search_history.retain(|entry| entry != &text);
            self.search_history.insert(0, text.clone());
            self.search_history.truncate(SEARCH_HISTORY);
        }
        let previous_query = std::mem::replace(&mut self.search_query, text);
        let previous_only = if self.list_only.is_some() {
            let only = self.list_only;
            self.list_only = None;
            self.sync_view_commands(cx);
            only
        } else {
            None
        };
        self.history_open = false;
        match self.request_current_view(cx) {
            Ok(()) => {
                self.search_pending = true;
                self.status = "Searching\u{2026}".into();
            }
            Err(error) => {
                // Keep the previous complete result and committed query; the
                // draft stays in the field so it can be corrected or retried.
                self.search_query = previous_query;
                self.list_only = previous_only;
                self.search_pending = false;
                self.search_error = Some(error.to_string());
                self.report_session(error, cx);
            }
        }
        cx.notify();
    }

    pub fn clear_search(&mut self, cx: &mut Context<Self>) {
        self.search_debounce = None;
        self.search.update(cx, |field, cx| field.set_text("", cx));
        self.search_query.clear();
        self.search_error = None;
        self.search_pending = false;
        self.refresh_view(cx);
    }

    fn set_within_scope(&mut self, scope: SearchScope, cx: &mut Context<Self>) {
        if self.within_active == scope.is_within() {
            return;
        }
        self.within_active = scope.is_within();
        self.within_view = if scope.is_within() {
            self.session.view().map(|view| view.id)
        } else {
            None
        };
        if !self.search_query.is_empty() {
            self.commit_search(cx);
        } else {
            cx.notify();
        }
    }

    fn use_history(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(query) = self.search_history.get(index).cloned() else {
            return;
        };
        self.search
            .update(cx, |field, cx| field.set_text(query, cx));
        self.history_open = false;
        self.commit_search(cx);
    }

    fn toggle_threaded(&mut self, cx: &mut Context<Self>) {
        let threaded = self.settings.value().threaded;
        self.settings
            .update(|settings| settings.threaded = !threaded);
        self.sync_view_commands(cx);
        self.refresh_view(cx);
    }

    fn show_only(&mut self, list: OnlyList, cx: &mut Context<Self>) {
        let next = if self.list_only == Some(list) {
            None
        } else {
            Some(list)
        };
        self.set_only_view(next, cx);
    }

    fn set_only_view(&mut self, list: Option<OnlyList>, cx: &mut Context<Self>) {
        self.list_only = list;
        if list.is_some() {
            self.search_query.clear();
            self.within_active = false;
            self.within_view = None;
            self.search.update(cx, |field, cx| field.set_text("", cx));
        }
        self.sync_view_commands(cx);
        self.refresh_view(cx);
    }

    /// The messages the current selection names, for a mark or bookmark.
    fn selected_sequences(&self, cx: &Context<Self>) -> Vec<u64> {
        let mut sequences = Vec::new();
        self.rows.read(cx).for_each_selected(|key| {
            if let Some(sequence) = sequence_of(&key) {
                sequences.push(sequence);
            }
        });
        if sequences.is_empty() {
            if let Some(sequence) = self.lead {
                sequences.push(sequence);
            }
        }
        sequences
    }

    pub fn toggle_mark(&mut self, cx: &mut Context<Self>) {
        let sequences = self.selected_sequences(cx);
        if sequences.is_empty() {
            self.status = "Select a message first.".into();
            cx.notify();
            return;
        }
        let all_marked = sequences
            .iter()
            .all(|sequence| self.marks.borrow().contains(sequence));
        {
            let mut marks = self.marks.borrow_mut();
            for sequence in &sequences {
                if all_marked {
                    marks.remove(sequence);
                } else {
                    marks.insert(*sequence);
                }
            }
        }
        self.table.update(cx, |_, cx| cx.notify());
        self.status = if all_marked {
            "Marks cleared for the selection.".into()
        } else {
            format!("Marked {} message(s).", sequences.len()).into()
        };
        if self.list_only == Some(OnlyList::Marks) {
            self.refresh_view(cx);
        } else {
            self.update_status(cx);
        }
    }

    pub fn toggle_bookmark(&mut self, cx: &mut Context<Self>) {
        let sequences = self.selected_sequences(cx);
        let Some(source) = self.session.archive().map(|archive| archive.source.clone()) else {
            return;
        };
        if sequences.is_empty() {
            self.status = "Select a message first.".into();
            cx.notify();
            return;
        }
        let all_booked = sequences
            .iter()
            .all(|sequence| self.bookmarks.borrow().contains(sequence));
        {
            let mut bookmarks = self.bookmarks.borrow_mut();
            for sequence in &sequences {
                if all_booked {
                    bookmarks.remove(sequence);
                } else {
                    bookmarks.insert(*sequence);
                }
            }
        }
        let current = self.bookmarks.borrow().clone();
        self.settings.set_bookmarks(&source, &current);
        self.table.update(cx, |_, cx| cx.notify());
        self.status = if all_booked {
            "Bookmarks cleared for the selection.".into()
        } else {
            format!("Bookmarked {} message(s).", sequences.len()).into()
        };
        if self.list_only == Some(OnlyList::Bookmarks) {
            self.refresh_view(cx);
        } else {
            self.update_status(cx);
        }
    }

    pub fn show_information(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.statistics.is_some() {
            self.present_information(window, cx);
            return;
        }
        self.stats_pending = true;
        match self.session.request_statistics() {
            Ok(()) => self.status = "Computing archive information\u{2026}".into(),
            Err(error) => {
                self.stats_pending = false;
                self.report_session(error, cx);
            }
        }
        cx.notify();
    }

    fn present_information(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(stats) = self.statistics.clone() else {
            return;
        };
        let intro = format!("{} \u{00b7} {} messages", stats.path, stats.message_count);
        let sections = information_sections(&stats);
        let session = cx.new(|_| ModalSession::new(ModalScope::Application));
        let sheet_view = cx.new(|_| DetailsSheet::savable(intro, sections, session.clone()));
        self.details_subscription = Some(cx.subscribe_in(
            &sheet_view,
            window,
            |view, _, event: &DetailsEvent, window, cx| view.details_event(event, window, cx),
        ));
        let content = sheet_view.clone();
        let sheet = Sheet::new(
            "Archive Information",
            640.0,
            session,
            move |_, _| content.clone().into_any_element(),
            cx,
        );
        if !sheet::present(window.window_handle(), sheet, cx) {
            self.status = "Close the open sheet first.".into();
            cx.notify();
        }
    }

    fn details_event(&mut self, event: &DetailsEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(stats) = self.statistics.clone() else {
            return;
        };
        let (extension, content) = match event {
            DetailsEvent::SaveJson => match serde_json::to_string_pretty(stats.as_ref()) {
                Ok(json) => ("json", json),
                Err(error) => {
                    self.status = format!("Statistics could not be encoded: {error}").into();
                    cx.notify();
                    return;
                }
            },
            DetailsEvent::SaveCsv => ("csv", stats.to_csv(',')),
        };
        let source = PathBuf::from(&stats.path);
        let name = mbox_archive::stats::default_statistics_name(&source, extension);
        let provider = Rc::new(StdFsProvider::new());
        let app = cx.entity();
        let extension = extension.to_string();
        SavePanel::new(provider)
            .name(name)
            .confirmation_label("Save")
            .allowed_types(vec![extension.as_str()])
            .on_finish(move |outcome, cx| {
                let Some(path) = outcome.first_path().cloned() else {
                    return;
                };
                let result = std::fs::write(&path, content.as_bytes());
                app.update(cx, |view, cx| {
                    view.status = match result {
                        Ok(()) => format!("Saved statistics to {}", path.display()).into(),
                        Err(error) => format!("Statistics were not saved: {error}").into(),
                    };
                    cx.notify();
                });
            })
            .run_modal(window, cx);
    }

    fn confirm_rebuild(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let app = cx.entity();
        Alert::new("Rebuild Index")
            .message("Scan the mailbox again and replace its cached index?")
            .informative(
                "The current index stays in use until the new one is complete, and the \
                 original mailbox is only read. Bookmarks are kept; session marks are cleared.",
            )
            .button(AlertButton::new("rebuild-cancel", "Cancel").role(AlertRole::Cancel))
            .button(AlertButton::new("rebuild", "Rebuild").role(AlertRole::Default))
            .on_result(move |result, _, cx| {
                if result.choice.as_deref() == Some("rebuild") {
                    app.update(cx, |view, cx| {
                        match view.session.rebuild() {
                            Ok(_) => {
                                view.status = "Rebuilding the index\u{2026}".into();
                                view.statistics = None;
                                view.stats_pending = false;
                            }
                            Err(error) => view.report_session(error, cx),
                        }
                        cx.notify();
                    });
                }
            })
            .window_title("mbox")
            .run_modal(window, cx);
    }

    fn clear_cache(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.session.cache_root().to_path_buf();
        let (target, source) = match self.session.archive() {
            Some(archive) => (
                archive
                    .cache_path
                    .parent()
                    .map_or_else(|| archive.cache_path.clone(), Path::to_path_buf),
                Some(archive.source.display().to_string()),
            ),
            None => (root.clone(), None),
        };
        let bytes = directory_size(&target);
        let message = match &source {
            Some(source) => format!(
                "Delete the cached index for {source}? {} of app-owned cache will be removed.",
                format::size_label(bytes)
            ),
            None => format!(
                "Delete every app-owned cached index? {} will be removed.",
                format::size_label(bytes)
            ),
        };
        let app = cx.entity();
        let target_for_result = target.clone();
        Alert::new("Clear Cache")
            .message(message)
            .informative(
                "Only files under the application's cache directory are removed. \
                 The mailbox and any exported files are never touched.",
            )
            .button(AlertButton::new("cache-cancel", "Cancel").role(AlertRole::Cancel))
            .button(AlertButton::new("cache-clear", "Clear Cache").role(AlertRole::Destructive))
            .no_default()
            .on_result(move |result, _, cx| {
                if result.choice.as_deref() == Some("cache-clear") {
                    let target = target_for_result.clone();
                    app.update(cx, |view, cx| view.begin_cache_clear(target, cx));
                }
            })
            .window_title("mbox")
            .run_modal(window, cx);
    }

    fn begin_cache_clear(&mut self, target: PathBuf, cx: &mut Context<Self>) {
        let root = self.session.cache_root().to_path_buf();
        if !target.starts_with(&root) {
            self.status = "That folder is not part of the application cache.".into();
            cx.notify();
            return;
        }
        if self.session.generation().is_some() {
            self.pending_cache_clear = Some(target);
            if let Err(error) = self.session.close() {
                self.pending_cache_clear = None;
                self.report_session(error, cx);
            } else {
                self.status = "Closing the archive to clear its cache\u{2026}".into();
                cx.notify();
            }
        } else {
            self.finish_cache_clear(&target);
            cx.notify();
        }
    }

    fn finish_cache_clear(&mut self, target: &Path) {
        let root = self.session.cache_root();
        if !target.starts_with(root) {
            self.status = "That folder is not part of the application cache.".into();
            return;
        }
        let result = if target.is_dir() {
            std::fs::remove_dir_all(target)
        } else if target.exists() {
            std::fs::remove_file(target)
        } else {
            Ok(())
        };
        self.status = match result {
            Ok(()) => "Cleared the cached index.".into(),
            Err(error) => format!("The cache was not cleared: {error}").into(),
        };
        self.statistics = None;
        self.stats_pending = false;
    }

    pub fn merge_mailboxes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let initial = self.session.archive().map(|archive| archive.source.clone());
        let session = cx.new(|_| ModalSession::new(ModalScope::Application));
        let dialog = cx.new(|_| MergeDialog::new(initial, session.clone()));
        self.merge_subscription = Some(cx.subscribe(&dialog, |view, _, event: &MergeEvent, cx| {
            view.merge_event(event, cx)
        }));
        let content = dialog.clone();
        let sheet = Sheet::new(
            "Merge Mailboxes",
            620.0,
            session,
            move |_, _| content.clone().into_any_element(),
            cx,
        );
        if !sheet::present(window.window_handle(), sheet, cx) {
            self.status = "Close the open sheet before merging.".into();
            cx.notify();
        }
    }

    fn merge_event(&mut self, event: &MergeEvent, cx: &mut Context<Self>) {
        let MergeEvent::Run {
            inputs,
            output,
            options,
        } = event;
        let count = inputs.len();
        match self.session.merge(inputs.clone(), output.clone(), *options) {
            Ok(()) => {
                self.status = format!(
                    "Merging {count} mailboxes into {}\u{2026}",
                    output.display()
                )
                .into();
            }
            Err(error) => self.report_session(error, cx),
        }
        cx.notify();
    }

    pub fn open_preferences(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let session = cx.new(|_| ModalSession::new(ModalScope::Application));
        let cache_root = self.session.cache_root().to_path_buf();
        let sheet_view = {
            let settings = self.settings.value().clone();
            cx.new(|cx| PreferencesSheet::new(&settings, &cache_root, session.clone(), window, cx))
        };
        self.preferences_subscription = Some(
            cx.subscribe(&sheet_view, |view, _, event: &PreferencesEvent, cx| {
                view.preferences_event(event, cx)
            }),
        );
        let content = sheet_view.clone();
        let sheet = Sheet::new(
            "Preferences",
            620.0,
            session,
            move |_, _| content.clone().into_any_element(),
            cx,
        );
        if !sheet::present(window.window_handle(), sheet, cx) {
            self.status = "Close the open sheet first.".into();
            cx.notify();
        }
    }

    fn preferences_event(&mut self, event: &PreferencesEvent, cx: &mut Context<Self>) {
        let PreferencesEvent::Save(draft) = event;
        let mut draft = draft.as_ref().clone();
        // Appearance is owned by the action menu. A sheet opened earlier must
        // not restore a stale theme when it saves its unrelated fields.
        draft.theme = self.settings.value().theme;
        self.settings.replace(draft);
        self.session
            .set_preview_options(preview_read_options(self.settings.preview_budget_mb()));
        self.sync_recent(cx);
        self.sync_view_commands(cx);
        self.status = match self.settings.save_error() {
            Some(error) => format!("Preferences applied, but could not be saved: {error}").into(),
            None => "Preferences saved.".into(),
        };
        self.update_status(cx);
    }

    pub fn set_theme_family(&mut self, family: ThemeFamily, cx: &mut Context<Self>) {
        self.apply_theme_preference(|theme| theme.family = family, cx);
    }

    pub fn set_appearance(&mut self, appearance: Option<Appearance>, cx: &mut Context<Self>) {
        self.apply_theme_preference(|theme| theme.appearance = appearance, cx);
    }

    /// One route for every theme change: persist, apply through Silvestris and
    /// refresh the presentation values the widgets cached at construction.
    fn apply_theme_preference(
        &mut self,
        change: impl FnOnce(&mut ThemePreference),
        cx: &mut Context<Self>,
    ) {
        let mut theme = self.settings.value().theme;
        change(&mut theme);
        if theme == self.settings.value().theme {
            return;
        }
        self.settings.update(|settings| settings.theme = theme);
        silvestris::set_theme_preference(theme, cx);
        self.theme_changed(cx);
        self.sync_view_commands(cx);
        self.status = match self.settings.save_error() {
            Some(error) => format!("Appearance changed, but could not be saved: {error}").into(),
            None => "Appearance updated.".into(),
        };
        cx.notify();
    }

    fn theme_changed(&mut self, cx: &mut Context<Self>) {
        let row_height = cx.theme().metrics.table_row_height;
        self.table
            .update(cx, |table, cx| table.set_row_height(row_height, cx));
        self.reader
            .update(cx, |reader, cx| reader.theme_changed(cx));
    }

    fn clear_marks(&mut self, cx: &mut Context<Self>) {
        self.marks.borrow_mut().clear();
        self.table.update(cx, |_, cx| cx.notify());
        self.status = "All session marks cleared.".into();
        if self.list_only == Some(OnlyList::Marks) {
            self.refresh_view(cx);
        } else {
            self.update_status(cx);
        }
    }

    fn export_scope(&self, kind: ExportKind, cx: &Context<Self>) -> Option<(ExportScope, String)> {
        match kind {
            ExportKind::Selected => {
                let selected = self.rows.read(cx).selected_count();
                if selected == 0 {
                    return None;
                }
                // A select-all is represented by the view itself, so rows
                // that were never paged in are still exported.
                if u64::try_from(selected).ok() == Some(self.view_total) {
                    let view = self.session.view()?;
                    return Some((
                        ExportScope::View(view.id),
                        format!("all {selected} selected messages"),
                    ));
                }
                let sequences = self.selected_sequences(cx);
                if sequences.len() != selected {
                    // A partial selection that reaches unloaded rows cannot
                    // be named exactly; refuse rather than export a subset.
                    return None;
                }
                Some((
                    ExportScope::Selected(sequences),
                    format!("{selected} selected message(s)"),
                ))
            }
            ExportKind::Marked => {
                let sequences: Vec<u64> = self.marks.borrow().iter().copied().collect();
                if sequences.is_empty() {
                    return None;
                }
                let count = sequences.len();
                Some((
                    ExportScope::Selected(sequences),
                    format!("{count} marked message(s)"),
                ))
            }
            ExportKind::Results => {
                let view = self.session.view()?;
                Some((
                    ExportScope::View(view.id),
                    format!("{} messages in the current results", view.total),
                ))
            }
            ExportKind::All => {
                let archive = self.session.archive()?;
                Some((
                    ExportScope::All,
                    format!("all {} messages", archive.message_count),
                ))
            }
        }
    }

    pub fn open_export(&mut self, kind: ExportKind, window: &mut Window, cx: &mut Context<Self>) {
        let Some((scope, description)) = self.export_scope(kind, cx) else {
            self.status =
                "Nothing is exportable there, or some selected rows are not loaded yet.".into();
            cx.notify();
            return;
        };
        let session = cx.new(|_| ModalSession::new(ModalScope::Application));
        let naming = match self.settings.value().export_naming {
            NamingPreference::DateSubject => ExportNaming::DateSubject,
            NamingPreference::Sequence => ExportNaming::Sequence { start: 1, width: 0 },
        };
        let separator = self
            .settings
            .value()
            .csv_separator
            .chars()
            .next()
            .unwrap_or(',');
        let dialog = cx.new(|cx| {
            ExportDialog::new(
                window,
                scope,
                description,
                naming,
                separator,
                session.clone(),
                cx,
            )
        });
        self.export_subscription =
            Some(cx.subscribe(&dialog, |view, _, event: &ExportEvent, cx| {
                view.export_event(event, cx)
            }));
        let content = dialog.clone();
        let sheet = Sheet::new(
            "Export",
            560.0,
            session,
            move |_, _| content.clone().into_any_element(),
            cx,
        );
        if !sheet::present(window.window_handle(), sheet, cx) {
            self.status = "Close the open sheet before exporting.".into();
            cx.notify();
        }
    }

    fn export_event(&mut self, event: &ExportEvent, cx: &mut Context<Self>) {
        let ExportEvent::Run {
            scope,
            options,
            destination,
        } = event;
        let naming = match options.naming {
            ExportNaming::DateSubject => NamingPreference::DateSubject,
            ExportNaming::Sequence { .. } => NamingPreference::Sequence,
            // The preference records what the sheet opens with next time.
            // An unknown naming scheme has no matching preference, so keep
            // the current one rather than guess.
            _ => self.settings.value().export_naming,
        };
        let separator = options.csv_separator.to_string();
        self.settings.update(|settings| {
            settings.export_naming = naming;
            settings.csv_separator = separator;
        });
        if let Err(error) =
            self.start_export(scope.clone(), options.clone(), destination.clone(), cx)
        {
            self.report_session(error, cx);
        }
    }

    /// Start a bounded export through the session. The command and the
    /// dialog share this entry point.
    pub fn start_export(
        &mut self,
        scope: ExportScope,
        options: ExportOptions,
        destination: PathBuf,
        cx: &mut Context<Self>,
    ) -> Result<(), SessionError> {
        let status = format!("Exporting to {}\u{2026}", destination.display());
        self.session.export(scope, options, destination)?;
        self.status = status.into();
        cx.notify();
        Ok(())
    }

    fn extract_attachments(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.session.view() else {
            self.status = "Open a result before extracting attachments.".into();
            cx.notify();
            return;
        };
        let scope = ExportScope::View(view.id);
        let provider = Rc::new(StdFsProvider::new());
        let app = cx.entity();
        OpenPanel::new(provider)
            .title("Extract Attachments")
            .allows_multiple(false)
            .can_choose_files(false)
            .can_choose_directories(true)
            .on_finish(move |outcome, cx| {
                let Some(directory) = outcome.paths.first().cloned() else {
                    return;
                };
                app.update(cx, |app, cx| {
                    match app.session.export_attachments(
                        scope.clone(),
                        ExportNaming::DateSubject,
                        directory,
                    ) {
                        Ok(()) => app.status = "Extracting attachments\u{2026}".into(),
                        Err(error) => app.report_session(error, cx),
                    }
                    cx.notify();
                });
            })
            .run_modal(window, cx);
    }

    fn show_syntax_help(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let syntax = "from:alice  to:bob  cc:carol  subject:invoice\n\
                      body:receipt  label:Work  filename:report.pdf  id:abc@example\n\
                      has:attachment  has:no-attachment\n\
                      after:2024-01-01  before:2024-12-31  date:2024-03  size:>1mb\n\
                      A leading - negates a term; OR joins two terms; quoted text\n\
                      matches the whole phrase. Date and size filters always combine\n\
                      with AND.";
        Alert::new("Search Syntax")
            .message("The search field accepts the same filters as the terminal tool.")
            .informative(syntax)
            .button(AlertButton::new("ok", "OK").role(AlertRole::Default))
            .window_title("mbox")
            .run_modal(window, cx);
    }

    fn table_event(&mut self, event: &TableEvent, cx: &mut Context<Self>) {
        match event {
            TableEvent::SelectionSummary { count, lead } => {
                self.selected_count = *count;
                self.lead = lead.as_deref().and_then(sequence_of);
                self.session.select(self.lead);
                if let Some(sequence) = self.lead {
                    self.show_message(sequence, cx);
                }
                self.update_status(cx);
            }
            TableEvent::Activated(ids) => {
                let sequence = ids.first().and_then(|key| {
                    sequence_of(key).or_else(|| {
                        pending_index(key).and_then(|index| self.keys.borrow().sequence_at(index))
                    })
                });
                if let Some(sequence) = sequence {
                    self.lead = Some(sequence);
                    self.session.select(Some(sequence));
                    self.show_message(sequence, cx);
                    self.status = format!("Message {sequence} selected").into();
                    cx.notify();
                }
            }
            TableEvent::Sorted { column, direction } => {
                let Some(sort) = sort_key(column.as_ref()) else {
                    return;
                };
                self.sort = sort;
                self.direction = match direction {
                    SortDirection::Ascending => Direction::Ascending,
                    SortDirection::Descending => Direction::Descending,
                };
                self.refresh_view(cx);
            }
            TableEvent::RowsNeeded { revision, ranges } => {
                if *revision != self.current_revision() {
                    return;
                }
                for range in ranges {
                    let Ok(offset) = u64::try_from(range.start) else {
                        continue;
                    };
                    let Ok(length) = u32::try_from(range.len()) else {
                        continue;
                    };
                    if let Err(error) = self.session.request_page(offset, length) {
                        tracing::debug!("page was not requested: {error}");
                    }
                }
            }
            TableEvent::ContextMenuSummary { lead, count, .. } => {
                self.selected_count = *count;
                self.lead = lead.as_deref().and_then(sequence_of);
                self.session.select(self.lead);
                self.update_status(cx);
            }
            TableEvent::ContextMenu { .. }
            | TableEvent::BackgroundContextMenu { .. }
            | TableEvent::SelectionChanged(_)
            | TableEvent::Edited { .. }
            | TableEvent::Dropped { .. } => {}
        }
    }

    /// A click on a placeholder selects a provisional key. Once the page
    /// arrives, select the real row so the lead names a message.
    fn resolve_pending_lead(&mut self, cx: &mut Context<Self>) {
        let pending = self.rows.read(cx).lead().and_then(|key| pending_index(key));
        let Some(index) = pending else {
            return;
        };
        if self.keys.borrow().sequence_at(index).is_some() {
            self.rows.update(cx, |rows, cx| {
                rows.select(index);
                cx.notify();
            });
            self.lead = self.keys.borrow().sequence_at(index);
            self.session.select(self.lead);
            self.selected_count = 1;
            if let Some(sequence) = self.lead {
                self.show_message(sequence, cx);
            }
            self.update_status(cx);
        }
    }

    fn current_revision(&self) -> u64 {
        self.session.view().map_or(0, |view| view.id)
    }

    fn rebuild_sources(&mut self, cx: &mut Context<Self>) {
        let list = self.sources.clone();
        let nodes = source_nodes(&self.labels);
        let selected = self.scope.id();
        {
            let mut counts = self.counts.borrow_mut();
            counts.clear();
            counts.insert(
                "all".into(),
                usize::try_from(self.view_total).unwrap_or(usize::MAX),
            );
            for (label, count) in &self.labels {
                counts.insert(
                    format!("label:{label}"),
                    usize::try_from(*count).unwrap_or(usize::MAX),
                );
            }
        }
        list.update(cx, |list, cx| {
            if let Err(error) = list.replace(nodes, cx) {
                tracing::warn!("source list could not be updated: {error}");
                return;
            }
            list.select(&selected, cx);
        });
    }

    fn sync_recent(&mut self, cx: &mut Context<Self>) {
        let recent = self.settings.recent();
        let handles: Vec<_> = (0..recent.len())
            .map(|index| {
                cx.listener(move |view, _: &CommandId, window, cx| {
                    view.open_recent(index, window, cx)
                })
            })
            .collect();
        let existing: Vec<CommandId> = (0..crate::settings::MAX_RECENT)
            .map(|index| CommandId::new(format!("{}{index}", ids::RECENT)))
            .collect();
        self.commands.update(cx, |registry, cx| {
            for id in &existing {
                registry.remove(id, cx);
            }
            for (index, handler) in handles.into_iter().enumerate() {
                let label = recent
                    .get(index)
                    .and_then(|path| path.file_name())
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| format!("Recent {index}"));
                let descriptor =
                    CommandDescriptor::action(&format!("{}{index}", ids::RECENT), &label);
                if let Err(error) = registry.register(descriptor, handler, cx) {
                    tracing::warn!("recent command was not registered: {error}");
                }
            }
        });
        self.rebuild_menus(cx);
    }

    fn open_recent(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let recent = self.settings.recent();
        let Some(path) = recent.get(index).cloned() else {
            return;
        };
        self.open_archive(path, Some(window), cx);
    }

    fn sync_view_commands(&mut self, cx: &mut Context<Self>) {
        let sidebar = self.settings.value().sidebar.expanded;
        let layout = self.settings.value().layout;
        let threaded = self.settings.value().threaded;
        let marks = self.list_only == Some(OnlyList::Marks);
        let bookmarks = self.list_only == Some(OnlyList::Bookmarks);
        let theme = self.settings.value().theme;
        self.commands.update(cx, |registry, cx| {
            for descriptor in [
                CommandDescriptor::toggle(ids::SIDEBAR, "Show Sidebar", sidebar)
                    .shortcut("secondary-b"),
                CommandDescriptor::toggle(ids::THREADED, "Threaded View", threaded)
                    .shortcut("secondary-t"),
                CommandDescriptor::toggle(ids::MARKS, "Marks", marks),
                CommandDescriptor::toggle(ids::BOOKMARKS, "Bookmarks", bookmarks),
                CommandDescriptor::radio(
                    ids::LAYOUT_HORIZONTAL,
                    "List Above Reader",
                    "layout",
                    layout == LayoutMode::Horizontal,
                ),
                CommandDescriptor::radio(
                    ids::LAYOUT_VERTICAL,
                    "List Beside Reader",
                    "layout",
                    layout == LayoutMode::Vertical,
                ),
                CommandDescriptor::radio(
                    ids::LAYOUT_LIST,
                    "List Only",
                    "layout",
                    layout == LayoutMode::List,
                ),
                CommandDescriptor::radio(
                    ids::THEME_AQUA,
                    "Aqua",
                    "theme.family",
                    theme.family == ThemeFamily::Aqua,
                ),
                CommandDescriptor::radio(
                    ids::THEME_GEIST,
                    "Geist",
                    "theme.family",
                    theme.family == ThemeFamily::Geist,
                ),
                CommandDescriptor::radio(
                    ids::APPEARANCE_SYSTEM,
                    "Follow System",
                    "theme.appearance",
                    theme.appearance.is_none(),
                ),
                CommandDescriptor::radio(
                    ids::APPEARANCE_LIGHT,
                    "Light",
                    "theme.appearance",
                    theme.appearance == Some(Appearance::Light),
                ),
                CommandDescriptor::radio(
                    ids::APPEARANCE_DARK,
                    "Dark",
                    "theme.appearance",
                    theme.appearance == Some(Appearance::Dark),
                ),
            ] {
                if let Err(error) = registry.publish(descriptor, cx) {
                    tracing::warn!("command state was not published: {error}");
                }
            }
        });
        self.rebuild_menus(cx);
    }

    fn rebuild_menus(&mut self, cx: &mut Context<Self>) {
        let registry = self.commands.read(cx);
        let has = |id: &str| registry.descriptors().get(&CommandId::new(id)).is_some();
        let command = |id: &str| MenuEntry::Command(CommandId::new(id));
        let mut entries: Vec<MenuEntry> = Vec::new();

        if has(ids::OPEN) {
            entries.push(command(ids::OPEN));
        }
        let recent: Vec<MenuEntry> = (0..self.settings.recent().len())
            .map(|index| command(&format!("{}{index}", ids::RECENT)))
            .collect();
        if !recent.is_empty() {
            entries.push(MenuEntry::Submenu {
                label: "Open Recent".into(),
                entries: recent,
            });
        }
        if has(ids::CLOSE) {
            entries.push(command(ids::CLOSE));
        }
        if has(ids::REOPEN) {
            entries.push(command(ids::REOPEN));
        }

        let mut export = Vec::new();
        for id in [
            ids::EXPORT_SELECTED,
            ids::EXPORT_MARKED,
            ids::EXPORT_RESULTS,
            ids::EXPORT_ALL,
        ] {
            if has(id) {
                export.push(command(id));
            }
        }
        if !export.is_empty() {
            entries.push(MenuEntry::Separator);
            entries.push(MenuEntry::Submenu {
                label: "Export".into(),
                entries: export,
            });
        }
        if has(ids::EXTRACT_ATTACHMENTS) {
            entries.push(command(ids::EXTRACT_ATTACHMENTS));
        }
        if has(ids::MERGE) {
            entries.push(command(ids::MERGE));
        }

        entries.push(MenuEntry::Separator);
        if has(ids::SIDEBAR) {
            entries.push(command(ids::SIDEBAR));
        }
        if has(ids::THREADED) {
            entries.push(command(ids::THREADED));
        }
        let layout: Vec<MenuEntry> = [
            ids::LAYOUT_HORIZONTAL,
            ids::LAYOUT_VERTICAL,
            ids::LAYOUT_LIST,
        ]
        .iter()
        .filter(|id| has(id))
        .map(|id| command(id))
        .collect();
        if !layout.is_empty() {
            entries.push(MenuEntry::Submenu {
                label: "Layout".into(),
                entries: layout,
            });
        }
        if has(ids::MARKS) {
            entries.push(command(ids::MARKS));
        }
        if has(ids::BOOKMARKS) {
            entries.push(command(ids::BOOKMARKS));
        }
        if has(ids::MARK) {
            entries.push(command(ids::MARK));
        }
        if has(ids::BOOKMARK) {
            entries.push(command(ids::BOOKMARK));
        }
        if has(ids::CLEAR_MARKS) {
            entries.push(command(ids::CLEAR_MARKS));
        }

        entries.push(MenuEntry::Separator);
        for id in [ids::INFORMATION, ids::REBUILD, ids::CLEAR_CACHE] {
            if has(id) {
                entries.push(command(id));
            }
        }

        let mut appearance = Vec::new();
        for id in [ids::THEME_AQUA, ids::THEME_GEIST] {
            if has(id) {
                appearance.push(command(id));
            }
        }
        let modes: Vec<MenuEntry> = [
            ids::APPEARANCE_SYSTEM,
            ids::APPEARANCE_LIGHT,
            ids::APPEARANCE_DARK,
        ]
        .iter()
        .filter(|id| has(id))
        .map(|id| command(id))
        .collect();
        if !appearance.is_empty() && !modes.is_empty() {
            appearance.push(MenuEntry::Separator);
        }
        appearance.extend(modes);
        if !appearance.is_empty() {
            entries.push(MenuEntry::Submenu {
                label: "Appearance".into(),
                entries: appearance,
            });
        }

        entries.push(MenuEntry::Separator);
        if has(menu_ids::FIND) {
            entries.push(command(menu_ids::FIND));
        }
        if has(menu_ids::MINIMIZE) {
            entries.push(command(menu_ids::MINIMIZE));
        }
        if has(menu_ids::ZOOM) {
            entries.push(command(menu_ids::ZOOM));
        }
        if has(menu_ids::BRING_ALL_TO_FRONT) {
            entries.push(command(menu_ids::BRING_ALL_TO_FRONT));
        }
        let windows: Vec<MenuEntry> = registry
            .descriptors()
            .iter()
            .filter(|descriptor| descriptor.id.as_str().starts_with(menu_ids::WINDOW_ITEM))
            .map(|descriptor| MenuEntry::Command(descriptor.id.clone()))
            .collect();
        if !windows.is_empty() {
            entries.push(MenuEntry::Submenu {
                label: "Windows".into(),
                entries: windows,
            });
        }

        entries.push(MenuEntry::Separator);
        if has(menu_ids::PREFERENCES) {
            entries.push(command(menu_ids::PREFERENCES));
        }
        if has(menu_ids::ABOUT) {
            entries.push(command(menu_ids::ABOUT));
        }
        if has(ids::HELP) {
            entries.push(command(ids::HELP));
        }

        self.action_menu = MenuModel {
            label: "Action".into(),
            entries,
        };
    }

    fn show_help(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let sections = help_sections();
        let session = cx.new(|_| ModalSession::new(ModalScope::Application));
        let sheet_view = cx.new(|_| {
            DetailsSheet::new(
                "mbox reads an existing MBOX archive where it is. Nothing here talks to a \
                 network or changes the archive.",
                sections,
                session.clone(),
            )
        });
        self.details_subscription = Some(cx.subscribe_in(
            &sheet_view,
            window,
            |view, _, event: &DetailsEvent, window, cx| view.details_event(event, window, cx),
        ));
        let content = sheet_view.clone();
        let sheet = Sheet::new(
            "mbox Help",
            680.0,
            session,
            move |_, _| content.clone().into_any_element(),
            cx,
        );
        if !sheet::present(window.window_handle(), sheet, cx) {
            self.status = "Close the open sheet first.".into();
            cx.notify();
        }
    }

    fn save_geometry(&mut self, window: &Window) {
        let bounds = window.bounds();
        let frame = [
            bounds.origin.x.as_f32(),
            bounds.origin.y.as_f32(),
            bounds.size.width.as_f32(),
            bounds.size.height.as_f32(),
        ];
        self.settings
            .update(|settings| settings.window = Some(frame));
    }

    fn on_close(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.save_geometry(window);
        self.session.cancel();
        cx.notify();
    }

    fn sidebar_element(&self) -> AnyElement {
        self.sources.clone().into_any_element()
    }

    fn workspace(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let _ = window;
        let scale = scaling::effective(cx);
        let table = self.table.clone().into_any_element();
        let reader = self.reader_element(cx);
        match self.settings.value().layout {
            LayoutMode::List => table,
            LayoutMode::Horizontal | LayoutMode::Vertical => {
                let orientation = if self.settings.value().layout == LayoutMode::Horizontal {
                    SplitOrientation::Horizontal
                } else {
                    SplitOrientation::Vertical
                };
                let state = self.settings.value().split.clone();
                let list = div()
                    .size_full()
                    .min_h(scale.ui_px(120.))
                    .min_w(scale.ui_px(220.))
                    .child(table)
                    .into_any_element();
                let pane = div()
                    .size_full()
                    .min_h(scale.ui_px(120.))
                    .min_w(scale.ui_px(220.))
                    .child(reader)
                    .into_any_element();
                let list_pane = SplitPane {
                    min: 200.0,
                    ..SplitPane::default()
                };
                let reader_pane = SplitPane {
                    min: 160.0,
                    ..SplitPane::default()
                };
                SplitView::new("message-split", orientation)
                    .divider_style(SplitDividerStyle::Thin)
                    .state(state)
                    .on_resize(cx.listener(|view, state: &SplitState, _, cx| {
                        view.settings
                            .update(|settings| settings.split = state.clone());
                        cx.notify();
                    }))
                    .pane("message-list", list_pane, list)
                    .pane("message-reader", reader_pane, pane)
                    .into_any_element()
            }
        }
        .into_any_element()
    }

    fn reader_element(&mut self, cx: &Context<Self>) -> AnyElement {
        let _ = cx;
        self.reader.clone().into_any_element()
    }

    fn toolbar(&self) -> Toolbar {
        let threaded = if self.settings.value().threaded {
            "Threaded"
        } else {
            "Flat"
        };
        let marked = self
            .lead
            .is_some_and(|sequence| self.marks.borrow().contains(&sequence));
        let booked = self
            .lead
            .is_some_and(|sequence| self.bookmarks.borrow().contains(&sequence));
        // Artwork: the Aqua half is Silvestris's own pictorial family, so the
        // toolbar keeps the measured 32 px illustrations. The Geist half is the
        // nearest monochrome command symbol; Geist has no conversation, flag or
        // bookmark role yet, so Threaded reuses ListView, Mark reuses Add and
        // Bookmark reuses Save until those symbols exist.
        let items = vec![
            ToolbarItem::pictorial_command(
                "toolbar-open",
                "Open\u{2026}",
                ids::OPEN,
                dual_theme_artwork("Open", PictorialImage::Open, GeistCommandIcon::Open),
            ),
            ToolbarItem::pictorial_toggle(
                "toolbar-threaded",
                threaded,
                ids::THREADED,
                dual_theme_artwork(
                    "Threaded",
                    PictorialImage::ChatBubbles,
                    GeistCommandIcon::ListView,
                ),
            ),
            ToolbarItem::pictorial_command(
                "toolbar-mark",
                if marked { "Unmark" } else { "Mark" },
                ids::MARK,
                dual_theme_artwork("Mark", PictorialImage::Flag, GeistCommandIcon::Add),
            ),
            ToolbarItem::pictorial_command(
                "toolbar-bookmark",
                if booked { "Unbookmark" } else { "Bookmark" },
                ids::BOOKMARK,
                dual_theme_artwork("Bookmark", PictorialImage::Bookmark, GeistCommandIcon::Save),
            ),
            ToolbarItem::flexible_space("toolbar-space"),
            ToolbarItem::pictorial_pop_down(
                "toolbar-action",
                "Action",
                self.action_menu.clone(),
                dual_theme_artwork(
                    "Action",
                    PictorialImage::Sliders,
                    GeistCommandIcon::Overflow,
                ),
            ),
        ];
        Toolbar::new(
            "reader-toolbar",
            "Reader Toolbar",
            self.commands.clone(),
            items,
        )
        .customizable(false)
    }

    fn status_bar(&self, cx: &App) -> AnyElement {
        let progress = self
            .session
            .progress()
            .map(progress_line)
            .unwrap_or_else(|| self.status.to_string());
        let scale = scaling::effective(cx);
        let theme = cx.theme().clone();
        div()
            .h(scale.ui_px(theme.metrics.status_bar_height))
            .flex()
            .items_center()
            .px(scale.ui_px(12.))
            .text_size(scale.font_px(theme.type_.size_small))
            .text_color(silvestris::convert::hsla(theme.colors.text_secondary))
            .child(div().truncate().child(progress))
            .into_any_element()
    }

    fn empty_state(&self, cx: &mut Context<Self>) -> AnyElement {
        let scale = scaling::effective(cx);
        let open = Button::new("welcome-open", "Open Mailbox\u{2026}")
            .size(ControlSize::Regular)
            .on_click(cx.listener(|view, _, window, cx| view.open_panel(window, cx)));
        let recent: Vec<PathBuf> = self.settings.recent().into_iter().take(5).collect();
        let theme = cx.theme().clone();
        let mut column = div()
            .flex()
            .flex_col()
            .items_center()
            .gap(scale.ui_px(12.))
            .p(scale.ui_px(32.))
            .text_color(silvestris::convert::hsla(theme.colors.text));
        column = column
            .child(div().text_size(scale.font_px(20.)).child("mbox"))
            .child(
                div()
                    .text_size(scale.font_px(13.))
                    .text_color(silvestris::convert::hsla(theme.colors.text_secondary))
                    .child("Open an MBOX archive to browse it in place."),
            )
            .child(open);
        if !recent.is_empty() {
            let mut list = div()
                .flex()
                .flex_col()
                .gap(scale.ui_px(4.))
                .mt(scale.ui_px(12.));
            for (index, path) in recent.iter().enumerate() {
                let label = display_name(path);
                list = list.child(
                    Button::new(
                        SharedString::from(format!("recent-{index}")),
                        SharedString::from(label),
                    )
                    .size(ControlSize::Small)
                    .on_click(
                        cx.listener(move |view, _, window, cx| view.open_recent(index, window, cx)),
                    ),
                );
            }
            column = column.child(list);
        }
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(column)
            .into_any_element()
    }

    fn opening_state(&self, cx: &mut Context<Self>) -> AnyElement {
        let scale = scaling::effective(cx);
        let cancel = Button::new("cancel-open", "Cancel")
            .size(ControlSize::Small)
            .on_click(cx.listener(|view, _, _, cx| {
                view.session.cancel();
                view.status = "Cancelling\u{2026}".into();
                cx.notify();
            }));
        let theme = cx.theme().clone();
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(scale.ui_px(10.))
            .p(scale.ui_px(32.))
            .text_color(silvestris::convert::hsla(theme.colors.text))
            .child(self.status.clone())
            .child(cancel)
            .into_any_element()
    }

    fn failed_state(&self, cx: &mut Context<Self>) -> AnyElement {
        let scale = scaling::effective(cx);
        let message = self
            .session
            .failure()
            .map(str::to_owned)
            .or_else(|| self.last_error.clone())
            .unwrap_or_else(|| "The archive could not be opened.".into());
        let try_again = Button::new("failed-retry", "Try Again")
            .size(ControlSize::Small)
            .on_click(cx.listener(|view, _, window, cx| view.reopen(window, cx)));
        let another = Button::new("failed-open", "Open Another\u{2026}")
            .size(ControlSize::Small)
            .on_click(cx.listener(|view, _, window, cx| view.open_panel(window, cx)));
        let theme = cx.theme().clone();
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(scale.ui_px(10.))
            .p(scale.ui_px(32.))
            .text_size(scale.font_px(13.))
            .text_color(silvestris::convert::hsla(theme.colors.text))
            .child(
                div()
                    .text_size(scale.font_px(16.))
                    .child("Could Not Open Archive"),
            )
            .child(
                div()
                    .max_w(scale.ui_px(520.))
                    .text_color(silvestris::convert::hsla(theme.colors.text_secondary))
                    .child(message),
            )
            .child(
                div()
                    .flex()
                    .gap(scale.ui_px(8.))
                    .child(try_again)
                    .child(another),
            )
            .into_any_element()
    }

    fn ready_state(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let sidebar = self.settings.value().sidebar;
        let inspector = InspectorPreference {
            visible: false,
            pinned: false,
            width: 260.0,
        };
        let rail_commands = self.commands.clone();
        let rail = Button::new("sources-rail", "Sources")
            .size(ControlSize::Mini)
            .on_click(move |_, window, cx| {
                dispatch(
                    &rail_commands,
                    None,
                    &CommandId::new(ids::SIDEBAR),
                    window,
                    cx,
                );
            });
        let search = self.search_row(cx);
        let workspace = self.workspace(window, cx);
        let content = div()
            .size_full()
            .flex()
            .flex_col()
            .child(search)
            .child(div().flex_1().min_h(px(0.)).child(workspace))
            .into_any_element();
        let sidebar_content = self.sidebar_element();
        Shell::new(
            "mbox-shell",
            sidebar,
            inspector,
            sidebar_content,
            rail,
            content,
        )
        .on_sidebar_change(cx.listener(|view, preference, _, cx| {
            view.settings
                .update(|settings| settings.sidebar = *preference);
            view.sync_view_commands(cx);
            cx.notify();
        }))
        .into_any_element()
    }

    fn title(&self) -> SharedString {
        match self.session.archive() {
            Some(archive) => SharedString::from(display_name(&archive.source)),
            None => SharedString::from("mbox"),
        }
    }
}

impl Render for AppView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content: AnyElement = match self.session.lifecycle() {
            Lifecycle::Empty => self.empty_state(cx),
            Lifecycle::Opening { .. } | Lifecycle::Closing { .. } => self.opening_state(cx),
            Lifecycle::Failed { .. } => self.failed_state(cx),
            Lifecycle::Ready(_) => self.ready_state(window, cx),
            // An archive in a state this build does not know yet is not
            // known to be ready, so show the transitional screen instead of
            // content it may not have.
            _ => self.opening_state(cx),
        };
        let toolbar = self.toolbar();
        let status = self.status_bar(cx);
        let entity = cx.entity();
        let frame = WindowFrame::new(self.title())
            .toolbar_component(toolbar, cx)
            .bottom_bar(status)
            .on_close_requested(move |window, cx| {
                entity.update(cx, |view, cx| view.on_close(window, cx));
                true
            });
        scaling::content_root(window, cx).child(
            CommandScope::new("mbox-commands", CONTEXT, self.commands.clone()).child(
                div()
                    .size_full()
                    .track_focus(&self.focus)
                    .on_drop(cx.listener(|view, paths: &ExternalPaths, _, cx| {
                        if let Some(path) = paths.paths().first() {
                            view.open_archive(path.clone(), None, cx);
                        }
                    }))
                    .child(frame.child(content)),
            ),
        )
    }
}

/// Pair an Aqua pictorial illustration with the nearest Geist command
/// symbol, so one toolbar item carries both theme presentations.
fn dual_theme_artwork(
    label: &'static str,
    aqua: PictorialImage,
    geist: GeistCommandIcon,
) -> DualThemeArtwork {
    DualThemeArtwork::new(
        ConsumerArtwork::with_state(label, move |state, _, _| aqua.element(state)),
        geist,
    )
}

/// The default message columns.
fn message_columns(
    marks: &Rc<RefCell<BTreeSet<u64>>>,
    bookmarks: &Rc<RefCell<BTreeSet<u64>>>,
    date_format: SharedString,
) -> Vec<TableColumn<Row>> {
    let marked = marks.clone();
    let booked = bookmarks.clone();
    vec![
        TableColumn::custom(
            "subject",
            "Subject",
            move |row: &Row, cell: &CellContext, _window, cx| {
                let scale = scaling::effective(cx);
                let mut line = div().flex().items_center().gap(scale.ui_px(6.));
                if marked.borrow().contains(&row.sequence) {
                    line = line.child(
                        div()
                            .flex_none()
                            .text_color(silvestris::convert::hsla(cell.text))
                            .child("*"),
                    );
                }
                if booked.borrow().contains(&row.sequence) {
                    line = line.child(
                        div()
                            .flex_none()
                            .text_color(silvestris::convert::hsla(cell.text))
                            .child("+"),
                    );
                }
                if let Some(thread) = row.thread {
                    if thread.depth > 0 {
                        line = line.child(
                            div()
                                .flex_none()
                                .w(scale.ui_px(f32::from(thread.depth) * 12.)),
                        );
                    }
                }
                line = line.child(icon_text("", format::subject_label(row)));
                if let Some(thread) = row.thread {
                    if thread.count > 1 {
                        line = line.child(
                            div()
                                .flex_none()
                                .text_color(silvestris::convert::hsla(cell.text))
                                .child(format!("({})", thread.count)),
                        );
                    }
                }
                let label = format::attachment_label(row);
                if !label.is_empty() {
                    line = line.child(
                        div()
                            .flex_none()
                            .text_color(silvestris::convert::hsla(cell.text))
                            .child(label),
                    );
                }
                line.into_any_element()
            },
        )
        .text_value(|row| SharedString::from(format::subject_label(row)))
        .width(300.)
        .external_sortable(),
        TableColumn::text("from", "From", |row: &Row| {
            SharedString::from(format::from_label(row))
        })
        .width(160.)
        .external_sortable(),
        TableColumn::text("date", "Date", move |row: &Row| {
            SharedString::from(format::date_label(row.date, &date_format))
        })
        .width(150.)
        .external_sortable(),
        TableColumn::text("size", "Size", |row: &Row| {
            SharedString::from(format::size_label(row.size))
        })
        .width(70.)
        .align(ColumnAlign::Trailing)
        .external_sortable(),
        TableColumn::text("labels", "Labels", |row: &Row| {
            SharedString::from(format::labels_label(row))
        })
        .width(120.)
        .hidden(true),
    ]
}

/// The reader's preview budgets for a decoded-body setting in MiB.
fn preview_read_options(megabytes: u32) -> ReadOptions {
    let text = u64::from(megabytes.max(1)) * 1024 * 1024;
    ReadOptions {
        raw_budget: text.saturating_mul(2),
        text_budget: text,
        ..ReadOptions::default()
    }
    .sanitized()
}

fn sort_from_preference(preference: SortPreference) -> SortKey {
    match preference {
        SortPreference::Date => SortKey::Date,
        SortPreference::From => SortKey::From,
        SortPreference::Subject => SortKey::Subject,
        SortPreference::Size => SortKey::Size,
    }
}

fn direction_from_preference(preference: DirectionPreference) -> Direction {
    match preference {
        DirectionPreference::Descending => Direction::Descending,
        DirectionPreference::Ascending => Direction::Ascending,
    }
}

/// The sections of the Archive Information sheet.
fn information_sections(stats: &ArchiveStats) -> Vec<DetailsSection> {
    let senders: Vec<SharedString> = if stats.top_senders.is_empty() {
        vec!["No sender frequencies were recorded.".into()]
    } else {
        stats
            .top_senders
            .iter()
            .map(|(sender, count)| SharedString::from(format!("{count:>7}  {sender}")))
            .collect()
    };
    vec![
        DetailsSection::new(
            "Archive",
            vec![
                format!("Path: {}", stats.path).into(),
                format!("File size: {}", format::size_label(stats.file_size)).into(),
                format!("Messages: {}", stats.message_count).into(),
                format!("Skipped while indexing: {}", stats.skipped_count).into(),
            ],
        ),
        DetailsSection::new(
            "Dates",
            vec![
                format!("Oldest: {}", stats.oldest.as_deref().unwrap_or("unknown")).into(),
                format!("Newest: {}", stats.newest.as_deref().unwrap_or("unknown")).into(),
            ],
        ),
        DetailsSection::new(
            "Index",
            vec![
                format!("Cache size: {}", format::size_label(stats.index_size)).into(),
                format!("Build time: {} ms", stats.indexing_time_ms).into(),
            ],
        ),
        DetailsSection::new(
            "Attachments",
            vec![format!(
                "Messages with attachments: {} ({:.1}%)",
                stats.with_attachments, stats.attachment_percentage
            )
            .into()],
        ),
        DetailsSection::new(
            "Message-IDs",
            vec![
                format!("Unique: {}", stats.unique_ids).into(),
                format!("Duplicates after the first: {}", stats.duplicate_ids).into(),
                format!("Missing: {}", stats.without_message_id).into(),
            ],
        ),
        DetailsSection::new("Top senders", senders),
    ]
}

/// The sections of the Help sheet.
fn help_sections() -> Vec<DetailsSection> {
    vec![
        DetailsSection::new(
            "Read-only guarantee",
            vec![
                "mbox opens an existing MBOX file in place and never writes to it, renames it, \
                 moves it or deletes it."
                    .into(),
                "The disk index, paging and preview caches live under the application's own cache \
                 directory. Exports go only where you send them."
                    .into(),
            ],
        ),
        DetailsSection::new(
            "Search syntax",
            vec![
                "from:user@gmail.com   to:team@company.com   cc:boss@company.com".into(),
                "subject:invoice   body:contract signed   label:Inbox   filename:report.pdf".into(),
                "id:<abc@domain>   has:attachment   has:no-attachment".into(),
                "date:2024-01-15   date:2024-03   date:2024-01-01..2024-06-30".into(),
                "after:2024-01-01   before:2025-01-01   size:>1mb   size:<5mb".into(),
                "A leading - excludes a term; OR joins terms; quotes match an exact phrase.".into(),
                "A space is an implicit AND. Date, size and has: filters always combine with AND.".into(),
                "The Filters button fills From, Subject and Message contents for you; filled \
                 fields always combine with AND and use the same grammar as typed terms."
                    .into(),
                "Metadata searches run while you type; body and bare-word searches wait for Enter \
                 or Search because they scan the archive. A message that cannot be decoded within \
                 its budget makes the scan partial, never a complete no-match."
                    .into(),
            ],
        ),
        DetailsSection::new(
            "Toolbar, action menu and appearance",
            vec![
                "The Action control at the trailing end of the toolbar holds Open, Open Recent, \
                 Close, Reopen, Export, Extract Attachments, Merge, view and layout choices, marks \
                 and bookmarks, Archive Information, Rebuild Index, Clear Cache, Appearance, Find, \
                 window commands, Preferences and Help. It works with or without an open archive."
                    .into(),
                "Appearance offers Aqua or Geist, and Light, Dark or Follow System. A change applies \
                 to this window at once and is saved for the next launch; the archive, preview, \
                 search and selection stay in place."
                    .into(),
            ],
        ),
        DetailsSection::new(
            "Export",
            vec![
                "EML: one message per file. CSV: one row per message. Text: decoded plain text.".into(),
                "HTML: one sanitized page per message; remote images and raw markup are optional \
                 and explicitly warned because they can contact the sender or run script."
                    .into(),
                "MBOX: one mailbox. Maildir: one mailbox directory with read/replied/flagged flags.".into(),
                "The scope is frozen when the sheet opens: selected, marked, current results or all.".into(),
            ],
        ),
        DetailsSection::new(
            "Attachments and truncation",
            vec![
                "Attachments are identified by MIME part, so saving one cannot silently save a \
                 different part."
                    .into(),
                "Previews and conversions are bounded. A cut preview is labelled as truncated; a \
                 body search reports messages it could not decode within its budget."
                    .into(),
            ],
        ),
        DetailsSection::new(
            "Shortcuts",
            vec![
                "Ctrl+O Open   Ctrl+W Close   Ctrl+F Find   Ctrl+, Preferences".into(),
                "Ctrl+B Sidebar   Ctrl+T Threaded view   Return open in list-only layout".into(),
                "Drag an .mbox file onto the window to open it.".into(),
            ],
        ),
        DetailsSection::new(
            "Diagnostics and privacy",
            vec![
                "Logs are diagnostic only: they never include message subjects or bodies by default, \
                 and no archive path is sent anywhere."
                    .into(),
                "mbox has no accounts, no network features, no import and no synchronization.".into(),
            ],
        ),
        DetailsSection::new(
            "Attribution",
            vec![
                "The MBOX parser, search, threading and exporters are the MIT-licensed mboxShell \
                 project. The window layer is Silvestris, also MIT-licensed."
                    .into(),
                "The archive is never uploaded, indexed remotely or used to train anything.".into(),
            ],
        ),
    ]
}

/// The size of a file or of every file below a directory.
fn directory_size(path: &Path) -> u64 {
    if path.is_file() {
        return std::fs::metadata(path).map_or(0, |metadata| metadata.len());
    }
    let mut total = 0u64;
    let mut stack = vec![path.to_path_buf()];
    while let Some(directory) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&directory) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            if metadata.is_dir() {
                stack.push(entry.path());
            } else {
                total = total.saturating_add(metadata.len());
            }
        }
    }
    total
}

/// Builds the sidebar's initial source list.
///
/// The static tree has unique row ids, so [`SourceList::new`] accepts it. It
/// is the only constructor and GPUI's entity builder takes an infallible
/// closure, so a rejection cannot be propagated out of [`AppView::new`]: it
/// is logged and the list is retried with an empty tree, which the default
/// tree accepts without inspecting any id.
fn initial_sources(cx: &mut Context<SourceList>) -> SourceList {
    let mut nodes = source_nodes(&[]);
    loop {
        match SourceList::new(nodes, cx) {
            Ok(list) => return list,
            Err(error) => {
                tracing::error!("the source list was rejected: {error}");
                nodes = Vec::new();
            }
        }
    }
}

fn source_nodes(labels: &[(String, u64)]) -> Vec<SourceNode> {
    let mut nodes = vec![SourceNode::section(
        "mailboxes",
        "Mailboxes",
        vec![SourceNode::new("all", "All Messages")],
    )];
    if !labels.is_empty() {
        let children: Vec<SourceNode> = labels
            .iter()
            .map(|(label, _)| SourceNode::new(format!("label:{label}"), label.clone()))
            .collect();
        nodes.push(SourceNode::section("labels", "Labels", children));
    }
    nodes
}

fn display_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

fn sort_key(column: &str) -> Option<SortKey> {
    match column {
        "date" => Some(SortKey::Date),
        "from" => Some(SortKey::From),
        "subject" => Some(SortKey::Subject),
        "size" => Some(SortKey::Size),
        _ => None,
    }
}

fn sort_label(sort: SortKey) -> &'static str {
    match sort {
        SortKey::Date => "Date",
        SortKey::From => "From",
        SortKey::Subject => "Subject",
        SortKey::Size => "Size",
        // A column this build does not know still has a neutral label.
        _ => "Messages",
    }
}

fn progress_line(progress: &Progress) -> String {
    let job = match progress.kind {
        mbox_archive::JobKind::Indexing => "Indexing",
        mbox_archive::JobKind::Searching => "Searching",
        mbox_archive::JobKind::Threading => "Threading",
        mbox_archive::JobKind::Exporting => "Exporting",
        mbox_archive::JobKind::Merging => "Merging",
        mbox_archive::JobKind::Statistics => "Computing statistics",
        // A future job kind still has a truthful generic label.
        _ => "Working",
    };
    match progress.total {
        Some(total) if total > 0 => {
            let percent = progress.completed.saturating_mul(100) / total;
            format!("{job}: {percent}% of {total}")
        }
        _ => format!("{job}: {} done", progress.completed),
    }
}

/// Open the reader window.
pub fn open(
    cx: &mut App,
    session: ArchiveSession,
    settings: Settings,
    initial: Option<PathBuf>,
) -> anyhow::Result<()> {
    let scale = scaling::effective(cx);
    let default_bounds = Bounds::centered(None, size(scale.ui_px(1180.), scale.ui_px(760.)), cx);
    let bounds = match settings.value().window {
        Some([x, y, width, height])
            if width.is_finite() && height.is_finite() && width >= 640.0 && height >= 420.0 =>
        {
            Bounds::new(point(px(x), px(y)), size(px(width), px(height)))
        }
        _ => default_bounds,
    };
    let options = window_options(
        "mbox",
        bounds,
        size(scale.ui_px(640.), scale.ui_px(420.)),
        cx,
    );
    open_window(options, cx, |window, cx| {
        cx.new(|cx| AppView::new(window, session, settings, initial, cx))
    })?;
    cx.activate(true);
    Ok(())
}

/// The settings and cache roots, both under the user's own directories.
///
/// The settings file lives in the configuration directory; the disk index
/// lives in the cache directory. Neither is ever written next to an archive.
#[must_use]
pub fn user_paths() -> (PathBuf, PathBuf) {
    let base = dirs::config_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(std::env::temp_dir);
    let settings = base.join("mbox-desktop").join("settings.json");
    let cache = dirs::cache_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(std::env::temp_dir)
        .join("mbox-desktop")
        .join("index");
    (settings, cache)
}

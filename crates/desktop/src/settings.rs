//! The application's own settings: window frame, layout and recent archives.
//!
//! These live in Silvestris's versioned preferences store under the user's
//! configuration directory. The cache index lives under the cache directory,
//! and neither is ever written next to a source archive.

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::path::Path;
use std::path::PathBuf;

use serde::Deserialize;
use serde::Serialize;
use silvestris::core::layout::SidebarPreference;
use silvestris::core::prefs::FileStorage;
use silvestris::core::prefs::Loaded;
use silvestris::core::prefs::Store;
use silvestris::core::prefs::Versioned;
use silvestris::core::scale_preferences::ScalePreferences;
use silvestris::core::split::SplitState;
use silvestris::ThemePreference;

/// How the message list and the reader share the workspace.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum LayoutMode {
    /// List above the reader.
    #[default]
    Horizontal,
    /// List beside the reader.
    Vertical,
    /// The list alone; Return opens the message.
    List,
}

impl LayoutMode {
    /// Stable identifier for menus and tests.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Horizontal => "horizontal",
            Self::Vertical => "vertical",
            Self::List => "list",
        }
    }

    /// The layout a stored identifier names.
    #[must_use]
    pub fn from_identifier(value: &str) -> Option<Self> {
        match value {
            "horizontal" => Some(Self::Horizontal),
            "vertical" => Some(Self::Vertical),
            "list" => Some(Self::List),
            _ => None,
        }
    }
}

/// Everything the window restores at launch.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AppSettings {
    /// Schema version for migrations.
    pub schema_version: u32,
    /// Sidebar visibility and width.
    pub sidebar: SidebarPreference,
    /// The current split arrangement.
    pub layout: LayoutMode,
    /// Divider position of the message/reader split.
    pub split: SplitState,
    /// Window frame as `x, y, width, height`.
    pub window: Option<[f32; 4]>,
    /// Recently opened archives, newest first.
    pub recent: Vec<String>,
    /// Whether the list groups messages into conversation threads.
    #[serde(default)]
    pub threaded: bool,
    /// Local bookmarks, keyed by the canonical source path.
    #[serde(default)]
    pub bookmarks: BTreeMap<String, Vec<u64>>,
    /// The Silvestris theme the window starts in.
    #[serde(default)]
    pub theme: ThemePreference,
    /// Sort applied when a new archive opens.
    #[serde(default)]
    pub default_sort: SortPreference,
    /// Sort direction applied when a new archive opens.
    #[serde(default)]
    pub default_direction: DirectionPreference,
    /// `strftime` pattern for dates in the list and reader.
    #[serde(default = "default_date_format")]
    pub date_format: String,
    /// Decoded body budget in MiB. Clamped to [`PREVIEW_BUDGET_RANGE`].
    #[serde(default = "default_preview_budget")]
    pub preview_budget_mb: u32,
    /// An alternate cache directory, or the platform default when absent.
    #[serde(default)]
    pub cache_dir: Option<String>,
    /// Naming an export sheet starts with.
    #[serde(default)]
    pub export_naming: NamingPreference,
    /// CSV separator an export sheet starts with.
    #[serde(default = "default_separator")]
    pub csv_separator: String,
    /// Interface and text scale. Absent means 100% with text following the
    /// interface.
    #[serde(default)]
    pub scale: ScalePreferences,
}

/// Sort applied when an archive opens.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum SortPreference {
    /// Newest first by message date.
    #[default]
    Date,
    /// By sender.
    From,
    /// By subject.
    Subject,
    /// By size.
    Size,
}

impl SortPreference {
    /// Stable identifier for menus and storage.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Date => "date",
            Self::From => "from",
            Self::Subject => "subject",
            Self::Size => "size",
        }
    }

    /// The preference a stored identifier names.
    #[must_use]
    pub fn from_identifier(value: &str) -> Option<Self> {
        match value {
            "date" => Some(Self::Date),
            "from" => Some(Self::From),
            "subject" => Some(Self::Subject),
            "size" => Some(Self::Size),
            _ => None,
        }
    }
}

/// Direction applied when an archive opens.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum DirectionPreference {
    /// Newest or largest first.
    #[default]
    Descending,
    /// Oldest or smallest first.
    Ascending,
}

/// Naming an export sheet starts with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum NamingPreference {
    /// Date and subject.
    #[default]
    DateSubject,
    /// Zero-padded sequence number.
    Sequence,
}

/// The decoded-body budget range, in MiB.
pub const PREVIEW_BUDGET_RANGE: std::ops::RangeInclusive<u32> = 1..=32;

fn default_date_format() -> String {
    "%b %e, %Y %H:%M".to_string()
}

fn default_preview_budget() -> u32 {
    4
}

fn default_separator() -> String {
    ",".to_string()
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            sidebar: SidebarPreference {
                expanded: true,
                width: 232.0,
            },
            layout: LayoutMode::default(),
            split: SplitState::with_dividers([("message-split", 380.0)]),
            window: None,
            recent: Vec::new(),
            threaded: false,
            bookmarks: BTreeMap::new(),
            theme: ThemePreference::default(),
            default_sort: SortPreference::default(),
            default_direction: DirectionPreference::default(),
            date_format: default_date_format(),
            preview_budget_mb: default_preview_budget(),
            cache_dir: None,
            export_naming: NamingPreference::default(),
            csv_separator: default_separator(),
            scale: ScalePreferences::default(),
        }
    }
}

/// Bumped when a field changes meaning.
pub const SCHEMA_VERSION: u32 = 1;

impl Versioned for AppSettings {
    fn schema_version(&self) -> u32 {
        self.schema_version
    }

    fn set_schema_version(&mut self, version: u32) {
        self.schema_version = version;
    }
}

/// Loaded settings plus the store they came from.
pub struct Settings {
    store: Store<FileStorage>,
    value: AppSettings,
    malformed: Option<String>,
    save_error: Option<String>,
}

impl Settings {
    /// Read the settings file, falling back to defaults.
    #[must_use]
    pub fn load(path: impl Into<PathBuf>) -> Self {
        let (store, loaded) = Store::open_versioned::<AppSettings>(path, &[]);
        let (value, malformed) = match loaded {
            Loaded::Missing(value) | Loaded::Ok(value) => (value, None),
            Loaded::Malformed { value, error } => (value, Some(error)),
        };
        Self {
            store,
            value,
            malformed,
            save_error: None,
        }
    }

    /// The current values.
    #[must_use]
    pub fn value(&self) -> &AppSettings {
        &self.value
    }

    /// Why the file could not be read, when it could not.
    #[must_use]
    pub fn malformed(&self) -> Option<&str> {
        self.malformed.as_deref()
    }

    /// Why the last change could not be written, when it could not. The value
    /// still applies in memory; this is a nonfatal warning.
    #[must_use]
    pub fn save_error(&self) -> Option<&str> {
        self.save_error.as_deref()
    }

    /// The decoded-body budget, clamped to a workable value.
    #[must_use]
    pub fn preview_budget_mb(&self) -> u32 {
        self.value
            .preview_budget_mb
            .clamp(*PREVIEW_BUDGET_RANGE.start(), *PREVIEW_BUDGET_RANGE.end())
    }

    /// The cache directory the user chose, if any.
    #[must_use]
    pub fn cache_dir(&self) -> Option<PathBuf> {
        self.value
            .cache_dir
            .as_ref()
            .map(PathBuf::from)
            .filter(|path| !path.as_os_str().is_empty())
    }

    /// Replace the whole document, as the preferences sheet does after
    /// validating its draft.
    pub fn replace(&mut self, value: AppSettings) {
        self.update(|settings| *settings = value);
    }

    /// Change a setting and write the document.
    ///
    /// A malformed file is never overwritten: the store refuses the save and
    /// the error is logged, so the user's preferences are not lost.
    pub fn update(&mut self, change: impl FnOnce(&mut AppSettings)) {
        let before = self.value.clone();
        change(&mut self.value);
        if self.value == before {
            return;
        }
        if let Err(error) = self.store.save(&self.value) {
            tracing::warn!("settings were not written: {error}");
            self.save_error = Some(error.to_string());
        } else {
            self.save_error = None;
        }
    }

    /// Remember `path` as the most recent archive.
    pub fn note_recent(&mut self, path: &Path) {
        let Some(text) = path.to_str().map(str::to_owned) else {
            return;
        };
        self.update(|settings| {
            settings.recent.retain(|entry| entry != &text);
            settings.recent.insert(0, text);
            settings.recent.truncate(MAX_RECENT);
        });
    }

    /// The recent archives that still exist.
    #[must_use]
    pub fn recent(&self) -> Vec<PathBuf> {
        self.value
            .recent
            .iter()
            .map(PathBuf::from)
            .filter(|path| path.is_file())
            .collect()
    }

    /// Local bookmarks for one source archive.
    #[must_use]
    pub fn bookmarks(&self, source: &Path) -> BTreeSet<u64> {
        let key = canonical_key(source);
        self.value
            .bookmarks
            .get(&key)
            .map(|entries| entries.iter().copied().collect())
            .unwrap_or_default()
    }

    /// Store the bookmarks of one source archive.
    pub fn set_bookmarks(&mut self, source: &Path, marks: &BTreeSet<u64>) {
        let key = canonical_key(source);
        let entries: Vec<u64> = marks.iter().copied().collect();
        self.update(|settings| {
            if entries.is_empty() {
                settings.bookmarks.remove(&key);
            } else {
                settings.bookmarks.insert(key.clone(), entries);
            }
        });
    }
}

/// Bookmarks follow the file, not the path spelling, so a symlink and its
/// target share one set. The source fingerprint is deliberately not part of
/// the key: an appended message keeps the user's earlier bookmarks, and a
/// removed sequence is simply skipped when the view is built.
fn canonical_key(source: &Path) -> String {
    source
        .canonicalize()
        .unwrap_or_else(|_| source.to_path_buf())
        .to_string_lossy()
        .into_owned()
}

/// How many recent archives the menu keeps.
pub const MAX_RECENT: usize = 10;

#[cfg(test)]
mod tests {
    use super::*;
    use silvestris::core::scale_preferences::ScalePercent;
    use silvestris::Appearance;
    use silvestris::ThemeFamily;

    fn preference(family: ThemeFamily, appearance: Option<Appearance>) -> ThemePreference {
        ThemePreference { family, appearance }
    }

    #[test]
    fn every_theme_combination_round_trips_without_touching_other_fields() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("settings.json");
        let combinations = [
            (ThemeFamily::Aqua, Some(Appearance::Light)),
            (ThemeFamily::Aqua, Some(Appearance::Dark)),
            (ThemeFamily::Geist, Some(Appearance::Light)),
            (ThemeFamily::Geist, Some(Appearance::Dark)),
            (ThemeFamily::Aqua, None),
        ];
        for (family, appearance) in combinations {
            let mut settings = Settings::load(&path);
            settings.update(|value| {
                value.theme = preference(family, appearance);
                value.preview_budget_mb = 9;
                value.default_sort = SortPreference::Subject;
                value.bookmarks.insert("archive".into(), vec![3, 9]);
            });
            assert!(settings.save_error().is_none());
            let loaded = Settings::load(&path);
            assert_eq!(loaded.value().theme, preference(family, appearance));
            assert_eq!(loaded.value().preview_budget_mb, 9);
            assert_eq!(loaded.value().default_sort, SortPreference::Subject);
            assert_eq!(loaded.value().bookmarks.get("archive"), Some(&vec![3, 9]));
        }
    }

    #[test]
    fn scale_round_trips_with_an_independent_text_size() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("settings.json");
        let scale = ScalePreferences::default()
            .with_ui_percent(ScalePercent::try_from(125).expect("supported"))
            .with_font_percent(ScalePercent::try_from(150).expect("supported"));
        let mut settings = Settings::load(&path);
        settings.update(|value| value.scale = scale);
        assert!(settings.save_error().is_none());
        assert_eq!(Settings::load(&path).value().scale, scale);
    }

    #[test]
    fn a_malformed_document_is_not_overwritten_by_a_theme_change() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("settings.json");
        std::fs::write(&path, "{ not json").expect("write malformed");
        let mut settings = Settings::load(&path);
        assert!(settings.malformed().is_some());
        settings.update(|value| {
            value.theme = preference(ThemeFamily::Geist, Some(Appearance::Dark));
        });
        assert!(settings.save_error().is_some());
        assert_eq!(
            std::fs::read_to_string(&path).expect("read back"),
            "{ not json"
        );
        assert_eq!(
            settings.value().theme,
            preference(ThemeFamily::Geist, Some(Appearance::Dark)),
            "the change still applies in memory"
        );
    }
}

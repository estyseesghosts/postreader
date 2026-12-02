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
use silvestris::core::split::SplitState;

/// How the message list and the reader share the workspace.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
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

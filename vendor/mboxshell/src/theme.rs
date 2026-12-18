//! Theme selection shared by the TUI and the headless library.
//!
//! Only the theme *kind* lives here: it is a plain `std` enum with no
//! terminal dependency, so configuration validation can use it whether or not
//! the `tui` feature is enabled. The colored [`Theme`](crate::tui::theme::Theme)
//! definitions stay in the TUI module.

/// Which theme the TUI draws with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeKind {
    /// Fixed colors for a dark background (default).
    Dark,
    /// Fixed colors for a light background.
    Light,
    /// No colors: the terminal's palette plus bold/underline/reverse.
    Terminal,
}

impl ThemeKind {
    /// Parse a theme name as written in the config (`dark`, `light`,
    /// `terminal`; `mono`/`none` are accepted for `terminal`).
    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "dark" => Some(Self::Dark),
            "light" => Some(Self::Light),
            "terminal" | "mono" | "none" | "no-color" => Some(Self::Terminal),
            _ => None,
        }
    }

    /// Resolve the theme from the environment and the configured name.
    ///
    /// `NO_COLOR` set to anything non-empty wins, as the convention asks;
    /// then `MBOXSHELL_THEME`, then the config value. An unknown name falls
    /// back to `dark` rather than failing to start.
    pub fn resolve(configured: &str) -> Self {
        Self::resolve_with(
            std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty()),
            std::env::var("MBOXSHELL_THEME").ok().as_deref(),
            configured,
        )
    }

    pub(crate) fn resolve_with(no_color: bool, env_theme: Option<&str>, configured: &str) -> Self {
        if no_color {
            return Self::Terminal;
        }
        env_theme
            .and_then(Self::from_name)
            .or_else(|| Self::from_name(configured))
            .unwrap_or(Self::Dark)
    }
}

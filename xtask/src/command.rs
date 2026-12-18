//! The subcommands the harness understands.

/// The subcommands this harness understands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Command {
    Fmt,
    Style,
    Clippy,
    Test,
    Doc,
    Headless,
    Check,
}

impl Command {
    /// Every subcommand, in usage order.
    pub const ALL: [Self; 7] = [
        Self::Fmt,
        Self::Style,
        Self::Clippy,
        Self::Test,
        Self::Doc,
        Self::Headless,
        Self::Check,
    ];

    /// The word typed after `cargo xtask`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Fmt => "fmt",
            Self::Style => "style",
            Self::Clippy => "clippy",
            Self::Test => "test",
            Self::Doc => "doc",
            Self::Headless => "headless",
            Self::Check => "check",
        }
    }

    /// The one-line description shown in the usage text.
    pub fn about(self) -> &'static str {
        match self {
            Self::Fmt => "check formatting",
            Self::Style => "check the Rust style rules",
            Self::Clippy => "lint every target and deny warnings",
            Self::Test => "run the workspace tests",
            Self::Doc => "build the documentation, private items included, denying warnings",
            Self::Headless => "check the desktop graph for terminal/CLI crates",
            Self::Check => "run every gate in order",
        }
    }

    /// Parses a subcommand name.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|command| command.name() == name)
    }
}

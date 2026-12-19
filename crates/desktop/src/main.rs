//! The MBOX desktop viewer.
//!
//! Opens an existing archive in place: the window composes Silvestris
//! controls, the worker lanes own every disk read, and the paged table asks
//! for the rows it is about to draw.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::PathBuf;

use mbox_desktop::app;
use mbox_desktop::settings;
use mbox_viewer::session::ArchiveSession;

fn main() -> anyhow::Result<()> {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).init();

    let initial = std::env::args_os().nth(1).map(PathBuf::from);
    let (config_path, default_cache) = app::user_paths();
    let settings = settings::Settings::load(config_path);
    if let Some(error) = settings.malformed() {
        tracing::warn!("settings were not readable and will not be overwritten: {error}");
    }
    let cache_root = settings.cache_dir().unwrap_or(default_cache);
    let theme = settings.value().theme;
    let session = ArchiveSession::start(cache_root)
        .map_err(|error| anyhow::anyhow!("the archive workers did not start: {error}"))?;

    gpui_platform::application().run(move |cx| {
        if let Err(error) = silvestris::init(theme, cx) {
            tracing::error!("the interface could not start: {error:#}");
            cx.quit();
            return;
        }
        // Restore the saved interface and text scale before the first window
        // exists; later changes apply through the same runtime preferences.
        silvestris::scaling::set_preferences(settings.value().scale, cx);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        if let Err(error) = app::open(cx, session, settings, initial) {
            tracing::error!("the window could not open: {error:#}");
            cx.quit();
        }
    });
    Ok(())
}

#!/bin/sh
# The desktop release graph must not link a terminal UI or CLI-only crates.
# `cargo tree` is checked for the normal dependency edges of the desktop
# package; dev-dependencies and build scripts are irrelevant to the shipped
# binary.
set -eu

cd "$(dirname "$0")/.."

graph=$(cargo tree -p mbox-desktop --edges normal --prefix none --quiet)

if printf '%s\n' "$graph" | grep -E '^(ratatui|crossterm|clap|indicatif|clap_complete|clap_mangen|tracing-appender|signal-hook) '; then
    echo "headless check failed: a terminal/CLI crate is in the desktop graph" >&2
    exit 1
fi

echo "headless check passed"

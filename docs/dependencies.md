# Dependencies

## Upstream trees

| Tree | Revision | Use | Licence |
|---|---|---|---|
| Silvestris | `cb3fd8a558d7fddc5791085959fd9d2a96ab65a0` (v0.2.1; paged table added in `d331cc4`) | window, controls, views, files | private repository (`estyseesghosts/silvestris`, no public URL); no published licence file in the local checkout, so do not redistribute this build until that is resolved |
| GPUI / gpui_platform | `6b720973027999bae402df23d469026f4cced988` | application runtime, pinned by Silvestris | Apache-2.0 |
| mboxShell | fork `estyseesghosts/mboxshell`, branch `postreader-headless`, commit `d773ca974b5690a48bc4467ead105cfe36870c4b`; upstream base `3abe7dcd5ce72614c88b16da64eb3a7f63c3c7cd` (dcarrero/mboxshell 1.4.2; the recorded `258c6b8` is unavailable) | parser, MIME, query grammar, exporters; vendored at `vendor/mboxshell` | MIT |

The mboxShell fork is vendored in-tree at `vendor/mboxshell`. Its patch is
recorded in `docs/fork-mboxshell.md`; the CLI and TUI keep their default
feature behaviour. Silvestris is a path dependency, a private repository
checked out beside the workspace, so a change to its generic paged table and
this viewer can be reviewed together.

## Selected direct dependencies

| Crate | Why |
|---|---|
| `redb` | disk index, ordered views, bounded page reads |
| `chrono` | dates, RFC 2822/ISO parsing, display |
| `serde` / `serde_json` / `postcard` | DTOs, settings and the lossless entry blob |
| `sha2` | source fingerprint and export dedup hashing |
| `thiserror` / `anyhow` | typed archive errors, contextual operation errors |
| `tempfile` | tests and atomic staging |
| `tracing` | structured diagnostics |
| `dirs` | configuration and cache directories |
| `mail-parser` 0.9 (Apache-2.0 OR MIT) | decoded MIME parts for the readable-body path, used with the fork's parser |
| `html2text` 0.12 (MIT) | bounded HTML-only alternative conversion |
| `encoding_rs` 0.8 (Apache-2.0 OR MIT, BSD-3-Clause) | declared charset decoding for MIME text |

Silvestris is compiled with `go`, `source-code-pro`, `geist-sans` and
`geist-mono` so the Aqua and Geist families resolve to bundled fonts on a clean
portable installation. Enabling those features does not change the pinned
Silvestris revision or its code.

No HTTP, webview, scripting or mail-client crate is present. The release
dependency graph must not contain `ratatui`, `crossterm` or CLI-only crates;
`cargo xtask headless` asserts that.

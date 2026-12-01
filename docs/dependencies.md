# Dependencies

## Upstream trees

| Tree | Revision | Use | Licence |
|---|---|---|---|
| Silvestris | `dfeb3cde2844a7639de5c0605345c364da9658ca` plus the paged-table change in the local checkout | window, controls, views, files | MIT |
| GPUI / gpui_platform | `6b720973027999bae402df23d469026f4cced988` | application runtime, pinned by Silvestris | Apache-2.0 |
| mboxShell | `3abe7dcd5ce72614c88b16da64eb3a7f63c3c7cd` plus the local headless patch | parser, MIME, query grammar, exporters | MIT |

The local mboxShell fork is a path dependency during development. Its patch is
recorded in `docs/fork-mboxshell.md`; the CLI and TUI keep their default
feature behaviour. Silvestris is also a path dependency so a change to its
generic paged table and this viewer can be reviewed together.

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

No HTTP, webview, scripting or mail-client crate is present. The release
dependency graph must not contain `ratatui`, `crossterm` or CLI-only crates;
`scripts/check-headless.sh` asserts that.

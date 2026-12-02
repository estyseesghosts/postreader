# Dependencies

## Upstream trees

| Tree | Revision | Use | Licence |
|---|---|---|---|
| Silvestris | `47160066f7c4856cebe420598b22784cfa0b3af8` (paged table added in `d331cc4`) | window, controls, views, files | no published licence file in the local checkout; do not redistribute this build until that is resolved |
| GPUI / gpui_platform | `6b720973027999bae402df23d469026f4cced988` | application runtime, pinned by Silvestris | Apache-2.0 |
| mboxShell | `258c6b859ea40a690ee7485e53b77f84a6a6dc73` plus the local headless patch | parser, MIME, query grammar, exporters | MIT |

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

# Postreader mboxShell fork

This repository is the headless fork of mboxShell that Postreader builds
against. It is a small, reviewable patch on top of upstream 1.4.2.

- **Upstream:** <https://github.com/dcarrero/mboxshell>
- **Base commit:** `3abe7dcd5ce72614c88b16da64eb3a7f63c3c7cd`
- **Version:** 1.4.2
- **Base kind:** reconstruction. The originally recorded base
  `258c6b859ea40a690ee7485e53b77f84a6a6dc73` was a local commit that is no
  longer available upstream; `3abe7dcd` is the upstream 1.4.2 commit and
  matches the version in Postreader's `Cargo.lock` and the ref Postreader's CI
  checks out.
- **Fork code HEAD:** `275440b53e6eb526e80671f9a4416c3969cd4ddf`
  (the `fork: document the Postreader patch` commit that adds this file sits
  directly on top of the code; the tip of `postreader-headless` is that
  documentation commit).

## The three changes

### 1. The TUI and CLI are optional Cargo features

Upstream 1.4.2 depends unconditionally on `ratatui`, `crossterm`,
`signal-hook`, `clap`, `clap_complete`, `clap_mangen`, `indicatif`,
`tracing-subscriber` and `tracing-appender`, so the library cannot be built
without a terminal. Postreader is a headless archive reader and its
`scripts/check-headless.sh` forbids those crates in the desktop graph.

The nine crates are now `optional = true`, behind two features that are both
on by default (`default = ["cli", "tui"]`), so plain `cargo build` and
`cargo install` behave exactly as upstream. The `mboxshell` binary requires
both features. `indicatif` is enabled by both, because the TUI and the CLI
each use it. The `ThemeKind` enum (plain `std`, no terminal dependency) moved
to a headless `theme` module so configuration validation works in both
configurations; `tui::theme` re-exports it.

### 2. JWZ threading is a headless module

Postreader calls `mboxshell::threading::build_threads`, but upstream keeps the
algorithm in `src/tui/threading.rs`, so it is only available with the `tui`
feature. The file moves unchanged to `src/threading.rs` and is declared at the
crate root, not feature-gated. `tui` re-exports it, so the old
`mboxshell::tui::threading` path still works for the TUI.

### 3. A cancellable header scan

Postreader indexes and merges on a worker and must stop when the user cancels.
Upstream `parse_headers_scanned` can only stop at a message boundary, so one
multi-gigabyte message cannot be interrupted. The scan body moves into a
private `scan_headers` that checks an optional cancel predicate before every
physical line; `parse_headers_scanned` keeps its signature and behaviour, and
`parse_headers_scanned_cancelable` returns `MboxError::Cancelled` as soon as
the predicate is true. The predicate is `&dyn Fn() -> bool`, matching
Postreader's call sites.

### 4. The export building blocks are public

Postreader drives each export format itself on a bounded worker, so it needs
the per-message helpers rather than the batch `export_*` functions. The
helpers (`write_attachment`, `FolderNaming::file_stem`, `maildir_flags`,
`eml_filename`, `skip_from_line`, `unescape_mboxrd`,
`reencode_message_as_qp`, `separator_padding`, `sanitize_header_value`) are
now public, and three streaming types are added: `csv::CsvWriter`,
`maildir::MaildirWriter` and `eml::MboxrdUnescaper`, plus
`html::InlineImages::from_raw`. Each matches the behaviour of its batch
counterpart; the streaming unescaper is tested against `unescape_mboxrd` for
every chunk size.

## Public API Postreader relies on

| Item path | Call site (Postreader) | Argument types | Return handling |
|---|---|---|---|
| `parser::mbox::MboxParser::new` | builder.rs:162; merge.rs:191 | `&Path` | `?` -> `Result<MboxParser>` |
| `MboxParser::file_size` | builder.rs:163 | `&self` | `u64` |
| `MboxParser::parse_headers_scanned_cancelable` | builder.rs:185; merge.rs:310 | `&mut ScannedHeaderCallback<'_>` = `FnMut(u64,u64,&[u8],bool)->bool`; `Option<&dyn Fn(u64,u64)>`; `&dyn Fn()->bool` | `Result<u64>`; count ignored; `Err(MboxError::Cancelled)` matched |
| `threading::build_threads` | query.rs:363 | `&[MailEntry]` | `Vec<threading::Thread>` |
| `threading::Thread` | query.rs:371,796,807 | fields `total_count`, `nodes: Vec<(usize, ...)>` | read-only |
| `error::MboxError` | builder.rs:255; merge.rs:317; error.rs | `MboxError::Cancelled`; `From<MboxError>` | — |
| `model::mail::{MailEntry, MailBody}` | many | DTOs | — |
| `model::address::EmailAddress` | preview.rs:14; source.rs:149 | struct literal | — |
| `parser::header::{parse_headers_to_entry_scanned, decode_encoded_words, parse_date}` | builder.rs:196; merge.rs:200; preview.rs | `(&[u8],u64,u64,u64,Option<bool>)` etc. | `Result<MailEntry>` etc. |
| `parser::mime::{parse_message_body, visit_named_attachments, visit_attachments, html_to_text}` | export.rs | `&[u8]` etc. | `Result<MailBody>` etc. |
| `export::{attachment,csv,eml,html,maildir,text,mbox}::*` | export.rs; tests | various | — |
| `fsutil::{same_file, create_temp_beside, create_unique, create_dir_no_follow}` | export.rs; merge.rs | — | — |
| `mailbox_naming::unique_display_names` | merge.rs | `&[PathBuf]` | `Vec<String>` |
| `search::{metadata, needs_body_scan, query::*, execute}` | query.rs; tests | — | — |
| `store::reader::MboxStore` | query.rs; tests | — | — |
| `index::builder::build_index` | tests | `(&Path, bool, Option<..>)` | `Result<Vec<MailEntry>>` |

## How to verify

Default features (must match upstream behaviour):

```sh
cargo build && ls target/debug/mboxshell
cargo test 2>&1 | grep -E '^test result|FAILED'
cargo clippy --all-targets 2>&1 | grep -c '^warning'
cargo fmt --check
```

Headless library (no terminal, no CLI crates):

```sh
cargo build --lib --no-default-features
cargo test --lib --no-default-features 2>&1 | grep -E '^test result|FAILED'
cargo tree --no-default-features -e normal --prefix none \
  | grep -E '^(ratatui|crossterm|clap|indicatif|clap_complete|clap_mangen|tracing-appender|signal-hook) ' \
  && echo FAIL || echo "headless graph OK"
cargo clippy --lib --no-default-features -- -D warnings
cargo fmt --check
```

## How to rebase onto a newer upstream

```sh
git fetch upstream
git rebase upstream/main
# resolve conflicts, then rerun both verification blocks above
```

**Warning:** a rebase changes the parser behaviour Postreader was tested
against. Re-run Postreader's full verification (`cargo test --workspace`,
`scripts/check-headless.sh`, the native smoke test) before shipping, and update
the base hash and fork HEAD in this file and in Postreader's
`docs/dependencies.md`.
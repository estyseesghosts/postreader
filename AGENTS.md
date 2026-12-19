# AGENTS.md — mbox-desktop

Rules for agent sessions working on this workspace. Read the plan in
`postreader.md`, `README.md`, `docs/architecture.md` and the relevant guide
before writing code.

## Read first

This is a Rust workspace. Follow, in this order:

1. `~\workdir\style-guides\README.md` (general review standard).
2. `~\workdir\style-guides\rust-style-guide.md`.
3. The Google Rust Style Guide:
   <https://google.github.io/styleguide/rust/>.
4. `~\workdir\style-guides\markdown-style-guide.md` for Markdown.
5. Silvestris `docs/*.md` and its `AGENTS.md` before changing anything the
   window layer owns.

If a local style-guide checkout is absent, use the mirror at
<https://github.com/estyseesghosts/style-guides>.

## What this is

A native archive reader, not a mail client. It opens an existing MBOX where it
is, reads it without modifying it, and offers browsing, search, sorting,
threads, marks, statistics and export. There are no accounts, no network
features, no import and no synchronization.

## Boundaries

- `crates/archive` is headless. It owns the disk index, source validation,
  bounded message reads, MIME/address DTOs, paged search, sorting, threads,
  statistics and export jobs. It must never depend on GPUI, Silvestris or
  `viewer`.
- `crates/viewer` owns presentation state: row cells, formatting, selection
  semantics, layout preferences and the headless command/state machine. It may
  consume `archive` DTOs.
- `crates/desktop` wires the GPUI application, window, menus, toolbar and
  views. It depends on both other crates.
- Archive data crosses a worker boundary as owned, bounded DTOs. Nothing
  containing `Rc`, an open file handle or a SQLite connection is sent between
  threads.

## Non-negotiables

- No production panic paths. `unwrap` is allowed only where an invariant is
  proven and documented, and not on file, user or network input.
- No `unsafe` code. The workspace denies it.
- No broad glob imports. Import types by name; call top-level functions with
  their module (`format::date`, not an imported `date`).
- No unbounded per-archive collections in the hot path. The index is on disk;
  pages, previews, search results and export batches are bounded.
- The source MBOX is opened read-only. Verify that every workflow leaves its
  bytes unchanged.
- Caches live under the application's own cache directory. Never write next to
  a source archive and never delete anything outside that directory.
- Cancellation, truncation and partial failure are reported. A truncated
  preview must not read as a complete attachment list or a complete negative
  search.
- Use Silvestris controls and theme tokens. Do not paint private copies of
  standard controls, hard-code colours, or add a second command system.

## Third-party trees

- Silvestris lives at `..\..\silvestris` (v0.2.1, commit `cb3fd8a5`). Only additive,
  generic changes belong there, gated by its own rules. Do not revert or
  reformat unrelated work in that checkout.
- The mboxShell fork is vendored in-tree at `vendor/mboxshell`; that copy is
  what the workspace builds against. Fork development happens in the fork
  repository, checked out separately at `..\mboxshell`. Its TUI and CLI must
  keep building with their default features; the headless backend must build
  with no default features.
- Retain the MIT notices. Record fork revisions in `docs/dependencies.md`.

## Git

The only identity an agent may use is:

```text
terezi <jules@foxtails.me>
```

Do not add `Co-Authored-By` or any other agent attribution. Commit reviewable
slices; do not mix formatting-only commits with behaviour changes.

## Verify

```sh
cargo xtask check
```

`check` runs every gate in order. Each one also runs alone: `fmt`, `style`,
`clippy`, `doc`, `test`, `headless`.

A green build is not proof of a working viewer: exercise the headless archive
tests, the state-machine tests and, where possible, the native window.

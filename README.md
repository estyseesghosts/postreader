# mbox-desktop

A native MBOX archive reader for Windows and Linux, built on
Silvestris and the backend of [mboxShell](https://github.com/dcarrero/mboxshell).

It opens an existing MBOX in place and lets you browse, search, sort, thread,
bookmark and export its messages. It is not a mail client: there are no
accounts, no network features, no import, and the source archive is never
modified.

The reader presents decoded text: a usable `text/plain` alternative wins, and
HTML-only mail is converted to readable text with a real parser. The original
bytes stay reachable through Raw Source and original-format export.

The window has one toolbar row and no menu strip. Open, recent archives,
export, marks, layout, archive tools, Appearance (Aqua/Geist, Light/Dark/Follow
System), Preferences and Help live in the Action control at the trailing end.

## Layout

```text
crates/archive   headless disk index, reads, search, threads, export
crates/viewer    presentation state, row formatting and filter terms
crates/desktop   GPUI window, toolbar action menu and views
```

`postreader.md` is the product and implementation plan. `docs/parity.md` maps
every archive-facing mboxShell capability to its GUI route.

## Build

The workspace expects one sibling checkout, Silvestris, a private
repository checked out next to the workspace:

```text
..\..\silvestris-fidelity-main   Silvestris at the pinned revision
```

mboxShell is vendored in-tree at `vendor/mboxshell`.

```sh
cargo build --release -p mbox-desktop
cargo xtask check
```

`cargo xtask check` runs every gate in order: `fmt`, `style`, `clippy`, `doc`,
`test` and `headless`. Each gate also runs alone, for example `cargo xtask test`.

Rust 1.98.1 is pinned in `rust-toolchain.toml`. Windows uses the GNU host.
GPUI is pinned to Zed `6b720973027999bae402df23d469026f4cced988`, the revision
Silvestris builds against.

## Portable Windows build

```powershell
powershell -ExecutionPolicy Bypass -File scripts\package-windows.ps1
```

The script builds `mbox-desktop.exe` for the Windows GUI subsystem (no console
window), verifies the PE subsystem, stages the executable with `NOTICES.txt`
and the bundled-font and upstream licences, and writes
`dist\mbox-desktop-<version>-windows-x64.zip`.

The build is portable: no installer and no registry entries. It needs 64-bit
Windows 10 or 11 with DirectX 11 and DirectComposition, which GPUI requires.
Settings live under `%APPDATA%\mbox-desktop`, the index under
`%LOCALAPPDATA%\mbox-desktop\index`, and the source archive is never modified.

## Linux package

Releases now include a Linux x64 archive next to the Windows zip. On Linux
the settings live in `~/.config/mbox-desktop/settings.json` and the index
cache in `~/.cache/mbox-desktop/index`, the platform config and cache
directories. `packaging/README-LINUX.txt` covers the archive contents.

## Usage

```sh
mbox-desktop [path/to/archive.mbox]
```

Opening a mailbox builds a per-user cache index the first time. Later opens
validate the source fingerprint and reuse it. See `docs/limitations.md` for
the bounded preview and export behaviour on oversized messages.

## Searching

Type a bare word to match sender, subject and readable message contents, or
use the existing grammar (`from:`, `subject:`, `body:`, dates, sizes, `OR`,
negation and quoted phrases). The Filters panel fills the same terms without
requiring syntax, and filled fields combine with AND. Metadata searches run
after a short pause; body and bare-word searches run on Enter or Search because
they scan the archive. Replacing a search cancels what it supersedes, and only
the latest accepted view is published. A decoded-body miss is reported as
partial rather than as a complete negative.

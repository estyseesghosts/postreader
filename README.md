# mbox-desktop

A native MBOX archive reader for Windows and Linux, built on
[Silvestris](https://github.com/estyseesghosts/silvestris) and the backend of
[mboxShell](https://github.com/dcarrero/mboxshell).

It opens an existing MBOX in place and lets you browse, search, sort, thread,
bookmark and export its messages. It is not a mail client: there are no
accounts, no network features, no import, and the source archive is never
modified.

## Layout

```text
crates/archive   headless disk index, reads, search, threads, export
crates/viewer    presentation state and row formatting
crates/desktop   GPUI window, menus, toolbar and views
```

`postreader.md` is the product and implementation plan. `docs/parity.md` maps
every archive-facing mboxShell capability to its GUI route.

## Build

The workspace expects two sibling checkouts:

```text
..\mboxshell                     the audited fork
..\..\silvestris-fidelity-main   Silvestris at the pinned revision
```

```sh
cargo build --release -p mbox-desktop
cargo test --workspace
```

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

## Usage

```sh
mbox-desktop [path/to/archive.mbox]
```

Opening a mailbox builds a per-user cache index the first time. Later opens
validate the source fingerprint and reuse it. See `docs/limitations.md` for
the bounded preview and export behaviour on oversized messages.

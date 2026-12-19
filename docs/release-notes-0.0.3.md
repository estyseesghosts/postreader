# postreader 0.0.3

The third tagged release of postreader, a native reader for existing MBOX
archives. It moves the window layer to Silvestris 0.2.1, makes the interface
scalable, and rebuilds the toolbar on the standard Silvestris control. It is
still not a mail client: there are no accounts, no network features, no import
and no synchronization, and the source archive is opened read-only.

## Downloads

`mbox-desktop-0.0.3-windows-x64.zip` is a portable 64-bit Windows build. It
contains `mbox-desktop.exe`, `README-WINDOWS.txt`, `NOTICES.txt` and the
third-party and font licence texts. Unzip it and run `mbox-desktop.exe`; no
installer, administrator rights or registry entries are involved.

`mbox-desktop-0.0.3-linux-x64.tar.gz` is a portable 64-bit Linux build. It
contains `mbox-desktop`, `README-LINUX.txt`, `NOTICES.txt` and the licence
texts under `licenses/`. Extract it and run `./mbox-desktop` from the
extracted folder.

`SHA256SUMS.txt` lists the archive digests.

## What changed

The workspace now builds against Silvestris 0.2.1
(`cb3fd8a558d7fddc5791085959fd9d2a96ab65a0`), checked out as the sibling
`silvestris` directory. The CI and release workflows pin the same commit.

The interface scales. Preferences carries an interface scale and a text scale
that can follow it or be set independently, and text follows the interface by
default. The setting is stored in `AppSettings` with serde defaults, so an
older settings file opens at 100 percent with text following. Authored
geometry and text roles resolve through the scale; hairlines, flex ratios,
pointer deltas and persisted window bounds stay logical.

The toolbar is the standard Silvestris `Toolbar`. Open, Threaded, Mark and
Bookmark are pictorial items, and the Action pop-down at the trailing end
builds its menu from the same command registry as the keyboard shortcuts. Aqua
draws pictorial buttons; Geist draws command symbols.

The window tests grew to cover a table row click, the Preferences controls and
the toolbar presentation.

## What it does

The reader is unchanged from 0.0.2: it opens an MBOX in place, builds a
bounded, paged disk index on first open, and offers browsing, sorting,
threading, search, marks, bookmarks, previews and exports. Search covers
metadata and readable bodies with the mboxShell query grammar and a Filters
panel, and a body scan that hits an oversized message reports a partial
result rather than a complete negative. Decoded text is presented: a usable
`text/plain` part wins, HTML-only mail is converted with a real parser, and
raw source and original-file export remain available.

## Requirements

Windows: 64-bit Windows 10 or 11, a DirectX 11 capable adapter and
DirectComposition, which the Silvestris/GPUI window layer requires.

Linux: 64-bit Linux with X11 or Wayland and a GPU driver capable of running
GPUI. If the executable bit was lost while unpacking, restore it with
`chmod +x mbox-desktop`.

Neither build needs an installer, administrator rights, a network connection,
a terminal, a script runtime or a mail client.

## Known limitations

- No native GUI run was performed on this host for 0.0.3. The workspace builds
  and the automated and headless window tests pass; the window itself was not
  exercised on a display here.
- The Linux artifact is produced by the GitHub release runner, not by a
  locally exercised window.
- Geist reuses a few command symbols until each role has its own glyph.

## Verification

`docs/verification.md` records the commands, test coverage and the checks that
were not run.

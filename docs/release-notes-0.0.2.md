# postreader 0.0.2

The second tagged release of postreader, a native reader for existing MBOX
archives. It publishes a Linux x64 build next to the Windows one. It is still
not a mail client: there are no accounts, no network features, no import and no
synchronization, and the source archive is opened read-only.

## Downloads

`mbox-desktop-0.0.2-windows-x64.zip` is a portable 64-bit Windows build. It
contains `mbox-desktop.exe`, `README-WINDOWS.txt`, `NOTICES.txt` and the
third-party and font licence texts. Unzip it and run `mbox-desktop.exe`; no
installer, administrator rights or registry entries are involved.

`mbox-desktop-0.0.2-linux-x64.tar.gz` is a portable 64-bit Linux build. It
contains `mbox-desktop`, `README-LINUX.txt`, `NOTICES.txt` and the licence
texts under `licenses/`. Extract it and run `./mbox-desktop` from the
extracted folder.

`SHA256SUMS.txt` lists the archive digests.

## What it does

The reader is unchanged from 0.0.1: it opens an MBOX in place, builds a
bounded, paged disk index on first open, and offers browsing, sorting,
threading, search, marks, bookmarks, previews and exports. Search covers
metadata and readable bodies with the mboxShell query grammar and a Filters
panel, and a body scan that hits an oversized message reports a partial
result rather than a complete negative. Decoded text is presented: a usable
`text/plain` part wins, HTML-only mail is converted with a real parser, and
raw source and original-file export remain available. The window is one
toolbar row with an Action menu for Open, Recent, Export, Marks, Layout,
Archive tools, Appearance (Aqua/Geist, Light/Dark/Follow System),
Preferences and Help.

## Requirements

Windows: 64-bit Windows 10 or 11, a DirectX 11 capable adapter and
DirectComposition, which the Silvestris/GPUI window layer requires.

Linux: 64-bit Linux with X11 or Wayland and a GPU driver capable of running
GPUI. If the executable bit was lost while unpacking, restore it with
`chmod +x mbox-desktop`.

Neither build needs an installer, administrator rights, a network connection,
a terminal, a script runtime or a mail client.

## Known limitations

- The Linux artifact is produced by the GitHub release runner, not by a
  locally exercised window. No native window run on Linux is recorded; the
  Fedora host that verified 0.0.2 built the workspace and ran the automated
  tests.
- The native visual acceptance pass was waived for this release by the author
  on 2026-12-01. Headless GPUI window tests and the archive/service test
  suites are the recorded acceptance evidence; the waived checks are listed
  in `docs/verification.md` for a machine with a display.
- Message bodies, previews and attachment lists are deliberately bounded.
  Oversized or truncated results are labelled as such rather than presented
  as complete.

## Verification

`docs/verification.md` records the exact commands, test counts, the
100,000-message timing and memory measurements, and the checks that were not
run.

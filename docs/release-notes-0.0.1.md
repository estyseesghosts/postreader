# postreader 0.0.1

The first tagged release of postreader, a native reader for existing MBOX
archives. It is not a mail client: there are no accounts, no network features,
no import and no synchronization, and the source archive is opened read-only.

## Downloads

`mbox-desktop-0.0.1-windows-x64.zip` is a portable 64-bit Windows build. It
contains `mbox-desktop.exe`, `README-WINDOWS.txt`, `NOTICES.txt` and the
third-party and font licence texts. Unzip it and run `mbox-desktop.exe`; no
installer, administrator rights or registry entries are involved.

`SHA256SUMS.txt` lists the archive digest.

## What it does

- Opens an MBOX in place and builds a bounded, paged disk index on first open.
- Browses, sorts, threads, searches, marks, bookmarks, previews and exports.
- Presents decoded readable text: a usable `text/plain` part wins, and
  HTML-only mail is converted with a real parser. Raw source and original-file
  export remain available.
- Searches metadata and readable bodies, including the mboxShell query grammar
  (`from:`, `subject:`, `body:`, dates, sizes, `OR`, negation, quoted phrases)
  and a Filters panel whose fields combine with AND.
- Publishes only the latest accepted view, cancelling superseded scans. A body
  scan that hits an oversized message reports the result as partial instead of
  as a complete negative.
- One toolbar row with an Action menu holding Open, Recent, Export, Marks,
  Layout, Archive tools, Appearance (Aqua/Geist, Light/Dark/Follow System),
  Preferences and Help. Theme changes apply immediately.

## Requirements

- 64-bit Windows 10 or 11.
- A DirectX 11 capable adapter and DirectComposition, which the
  Silvestris/GPUI window layer requires.

## Known limitations

- Only the Windows x64 build is published here. The Linux build could not be
  executed in the release environment; the workspace keeps its Linux feature
  configuration, but no Linux binary is claimed.
- The native visual acceptance pass was waived for this release by the author.
  Headless GPUI window tests and the archive/service test suites are the
  recorded acceptance evidence.
- Message bodies, previews and attachment lists are deliberately bounded.
  Oversized or truncated results are labelled as such rather than presented as
  complete.

## Verification

`docs/verification.md` records the exact commands, test counts, the
100,000-message timing and memory measurements, and the checks that were not
run.

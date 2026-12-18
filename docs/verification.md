# Verification and acceptance

Recorded on 2026-12-01 for the focused repair plan. This is the evidence for
the automated checks and an explicit list of what was not run. It does not
claim that a green build proves the native window behaves correctly.

## Environment

- Host (current): Linux, Fedora, `x86_64-unknown-linux-gnu`, Rust 1.98.1 from
  `rust-toolchain.toml`. The workspace builds and its tests pass here.
- Host (historical, 0.0.1 measurement): Windows,
  `x86_64-pc-windows-gnu`, Rust 1.98 toolchain from `rust-toolchain.toml`.
  The build, test and packaging records below were taken there.
- Silvestris: `47160066f7c4856cebe420598b22784cfa0b3af8` (unchanged).
- GPUI: Zed `6b720973027999bae402df23d469026f4cced988` (unchanged).
- mboxShell: path dependency at the revision in `docs/dependencies.md`
  (unchanged).

## Automated checks

| Check | Command | Result |
|---|---|---|
| Formatting | `cargo xtask fmt` | pass (recorded under the old `cargo fmt --all -- --check`; `xtask fmt` runs the same rustfmt check over each workspace member) |
| Lints | `cargo clippy --workspace --all-targets -- -D warnings` | pass |
| Tests | `cargo test --workspace` | pass (see counts below) |
| Release build | `cargo build --release -p mbox-desktop` | pass |
| Headless dependency graph | `cargo xtask headless` | `headless check passed` (recorded under the old shell script, which ran the same `cargo tree` check; that script is retired) |
| Portable package | `scripts/package-windows.ps1` | pass, `dist/mbox-desktop-0.0.1-windows-x64.zip` |

Package checks performed by the script and re-inspected:

- PE optional-header subsystem is `IMAGE_SUBSYSTEM_WINDOWS_GUI` (2), so no
  console window opens.
- The archive contains `mbox-desktop.exe`, `README-WINDOWS.txt`,
  `NOTICES.txt`, the mbox-desktop, mboxShell, GPUI, mail-parser, html2text and
  encoding_rs licence texts, plus the bundled font licences under
  `licenses/fonts/` including Geist Sans and Geist Mono.

Test binaries and what they cover:

- `mbox-archive` unit tests: body presentation, preview, schema, service state,
  query evaluation, merge, export helpers (39 tests).
- `mbox-archive/tests/export.rs` (18), `merge.rs` (6), `preview.rs` (7),
  `search.rs` (7), `search_parity.rs` (7), `service.rs` (17),
  `immutable.rs` (1).
- `mbox-viewer` unit tests (8) and `session.rs` (3).
- `mbox-desktop/tests/window.rs` (13): open, selection and preview, search via
  the real field, Search after focus loss, clearing a pending search,
  marks/bookmarks/threading, export, empty/error state, information, merge and
  preferences sheets, action menu, immediate theme switching during a preview
  and a search, and source immutability across theme changes.

The service tests now cover A-to-B-to-C replacement, a full queue that reports
`Busy` without superseding the accepted view, clearing while a body scan runs
over an archive that also contains an oversized message, archive A-to-B-to-A
with a stale B view rejected, an oversized body reported as incomplete rather
than a silent negative, and reuse of an identical completed view.

`immutable.rs` computes the source SHA-256 before and after opening, six
search routes (metadata, readable body, bare word, attachment filter), preview
and raw-page reads, a cancelled search, an EML export, and a forced cache
rebuild; the digest must be unchanged.

## Large-archive measurement

The harness is `crates/archive/examples/large_bench.rs`, driven by
`scripts/measure-large-archive.ps1`. It generates a synthetic archive in a
fresh temporary directory, measures the headless paths, and deletes the
archive and cache. Peak working set is sampled from outside the process, so no
`unsafe` Win32 call is added.

Command (100,000 messages, capped to an 8 GiB process-memory job object):

```powershell
powershell -ExecutionPolicy Bypass -File scripts\measure-large-archive.ps1 `
  -Messages 100000 -MemoryLimitMiB 8192
```

Host: Windows 11 Pro, AMD Ryzen AI MAX+ 395 (16 cores, 32 threads), 59.6 GiB
RAM, release build. The host is larger than 8 GiB, so the script applies a
`JOB_OBJECT_LIMIT_PROCESS_MEMORY` cap of 8 GiB to the benchmark process. The
cap limits the process's committed memory; system page cache still benefits
from the host's RAM, so this is a constrained-process equivalent, not a full
8 GiB machine.

| Phase | Time | Result |
|---|---|---|
| Generate 100,000 messages | 427 ms | 109,177,499 bytes (104 MiB) |
| Cold open and index build | 3,643 ms | 100,000 messages |
| Metadata search (`subject:invoice`) | 266 ms | 2,000 rows, 100-row first page |
| Cold body search (`body:"contract signed"`) | 1,547 ms | 1,031 rows, not truncated |
| First preview | <1 ms | 950 characters |
| Middle preview | <1 ms | 815 characters |
| Rapid A-to-B replacement (worker service) | 1,638 ms | B published with 720 rows |
| Forced cache rebuild | 3,726 ms | 100,000 messages |
| Peak working set | — | 82.5 MiB under the 8,192 MiB cap |

The replacement test submits `body:"incident alpha"` and then immediately
`body:"incident beta"` through the real `ArchiveService` and waits for B. The
elapsed time is one body scan, not two, and the published view is B; A was
cancelled rather than allowed to win. Peak working set stays below the size of
the archive, so retention is not proportional to total body text or result
count.

## Fixed defect worth naming

The window tests exposed an intermittent missing first view. `ServiceHandle`
submitted a `BuildView` and then stored its revision, while the index lane
compared the dequeued revision with `!=` against the stored value. If the lane
dequeued between those two steps it skipped the newest request and no view was
ever published. The lane now skips only requests strictly older than the
stored revision, and a build that is dequeued before the store still runs.
`tests/window.rs` exercises this through repeated open/search cycles.

## Linux host

0.0.2 is verified on Linux: the desktop crate builds and its tests pass on a
Fedora host with Rust 1.98.1. The Windows artifact is built by the GitHub
runner. What was not done: no native window run on Linux. The GUI acceptance
below was waived on Windows and has not been performed on a Linux display
either.

## Not executed

- **Native manual GUI acceptance — waived by the user on 2026-12-01.** The
  user waived the visual four-theme, action-menu, selection/copy and highlight
  pass for this repair. The headless GPUI window tests are the acceptance
  evidence for those paths. The checks below remain unverified by eye and are
  listed for a future release, not claimed as completed here.

## Waived manual acceptance list

These are the checks the waiver above covers. They are still worth running
before a public release on a machine with a display.

1. Open a synthetic archive on Windows and Linux; confirm the toolbar has one
   row and no menu strip.
2. Walk the Action menu with the keyboard: open, traverse, check/disabled
   states, dismiss with Escape and an outside click, dispatch one command once.
3. Read plain, HTML-only, quoted-printable, base64, Windows-1252 and forwarded
   messages in all four theme combinations; verify wrapping, long URLs,
   non-Latin text, selection and copy.
4. Run metadata, sender, subject, body and combined searches; confirm stale
   results never replace a newer query and that an undecodable body is shown
   as partial.
5. Switch Aqua/Geist and Light/Dark while a preview and a search are live;
   restart and confirm the saved theme and all unrelated settings survive.

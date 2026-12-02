# Parity checklist

Keyed to the audited mboxShell 1.4.2 source (`src/main.rs`, `src/tui/app.rs`,
`src/tui/event.rs`), not to its older manual.

Status values: **done**, **partial**, **excluded** (with a reason), and
**pending**. A capability is done only when a GUI route exists and its
semantics come from the upstream backend, not from an approximation.

## Open and indexing

| Upstream | Source | Desktop route | Status |
|---|---|---|---|
| `open FILE` | `main.rs` `Open` | Action → Open, Ctrl+O, drag-open, command-line path | done |
| `index FILE [--force]` | `main.rs` `Index` | implicit on open; Action → Rebuild Index (confirmed, cache preserved until success) | done |
| index cache validation | `index/builder.rs` | own cache index with source fingerprint; legacy sidecars ignored | done |
| cancel indexing | `build_index_cancelable` | Cancel in the opening progress area | done |
| empty file vs invalid MBOX | `index/builder.rs` | distinct alert text | pending |

## Browsing

| Upstream | Source | Desktop route | Status |
|---|---|---|---|
| message list | `tui/app.rs` | paged table: attachment, From, Subject, Date, Size; optional To/labels | partial |
| layouts horizontal/vertical/list-only | `app.rs` layouts | Action → Layout and persisted preference | done |
| label sidebar | `app.rs` labels | source list with index counts | done |
| sort by date/from/subject/size | `app.rs` sort fields | column headers and View → Sort | done |
| threads | `tui/threading.rs` | Threaded View toggle, depth and count in the subject cell | done |
| marked messages | `app.rs` marked set | Mark/Unmark, View Marks, Clear Marks, Export Marked; local bookmarks persist by source path | done |
| full headers | `tui/widgets/mail_view.rs` | reader Full Headers mode | done |
| raw source | `mail_view.rs` | reader Raw Source mode, paged | done |
| in-body search | `mail_view.rs` | reader Find Next/Previous with match count | done |
| attachment list and popup | `attachment_popup.rs` | reader attachment section | partial |

## Search

| Upstream | Source | Desktop route | Status |
|---|---|---|---|
| query grammar | `search/query.rs` | search field, syntax help and Filters panel | done (parsed by upstream) |
| metadata matching | `search/metadata.rs` | paged metadata predicate | done |
| full-text, `body:`, `filename:` | `search/fulltext.rs` | bounded decoded-body predicate with cancellation | done (readable body) |
| free text searches body and metadata | `search/mod.rs` | sender, subject and readable body, same grammar and precedence | done (readable body) |
| partial body evidence | `search/fulltext.rs` | undecodable or cut bodies can prove a match, never a negative; `ViewInfo.truncated` is shown | done |
| invalid filter reporting | `SearchQuery::invalid` | inline error, previous committed search kept | done |
| search execution | `tui/event.rs` | metadata debounces; body and bare words run on Enter or Search; a pending hint shows the difference | done |
| replacement and cancellation | `build_index_cancelable` | only the latest accepted view is published; superseded index work is cancelled without touching preview or export | done |
| search history | `app.rs` session history | session-local bounded menu | done |

## Export

| Upstream | Source | Desktop route | Status |
|---|---|---|---|
| EML single/multiple, `--qp` | `export/eml.rs` | Action → Export → EML, quoted-printable option | done |
| CSV, separator, File column | `export/csv.rs` | Action → Export → CSV, separator field | done |
| TXT | `export/text.rs` | Action → Export → Text | done |
| HTML sanitized/raw/remote/inline | `export/html.rs` | Action → Export → HTML with warned non-default options | done |
| MBOX selection | `export/mbox.rs` | Action → Export → MBOX | done |
| Maildir | `export/maildir.rs` | Action → Export → Maildir | done |
| attachments, date/sequence naming | `export/attachment.rs` | Save Attachment(s), Action → Extract Attachments | partial |
| merge inputs, dedup, source header | `export/mbox.rs` | Action → Merge Mailboxes, ordered inputs, dedup and source-header toggles | done |
| marked/filtered/all scopes | `main.rs` `--query` | Action → Export freezes selected, marked, results or all | done |

## Tools and configuration

| Upstream | Source | Desktop route | Status |
|---|---|---|---|
| `stats [--json]` | `main.rs` `Stats` | Action → Archive Information, export JSON/CSV | done |
| `config path/show/defaults` | `main.rs` `Config` | Preferences is a separate GUI document; Help explains diagnostics | partial |
| layout/theme/sort/date/cache options | `config.rs` | Preferences plus Action → Appearance: theme family/appearance, layout, default sort/direction, date format, preview budget, cache folder, export naming/separator, recent list | done |
| cache inspection and removal | `main.rs`, `config.rs` | Archive Information and Clear Cache show bytes under the app cache only | done |
| help, search syntax, privacy | `MANUAL.md` | Help sheet: syntax, formats, read-only guarantee, truncation, shortcuts, attribution | done |
| completions, manpage | `main.rs` | excluded: terminal tooling, not an archive feature | excluded |
| JSON stdout for search/stats | `main.rs` | excluded: replaced by the GUI and statistics export | excluded |

## Toolbar action menu

The application menu strip is gone. One `ActionMenu` control at the trailing
end of the toolbar builds a `MenuModel` from the same command registry as the
shortcuts. Before/after mapping:

| Before (StandardMenus model) | After (Action menu) |
|---|---|
| App: About, Preferences | About, Preferences (same group, near Help) |
| File: Open, Close, Reopen, Open Recent, Export, Merge, Extract Attachments, Information, Rebuild, Clear Cache | Open, Open Recent, Close Archive, Reopen; Export submenu; Extract Attachments; Merge; Archive Information/Rebuild/Clear Cache group |
| Edit: Find | Find |
| View: Sidebar, Threaded, Marks, Bookmarks, Mark, Bookmark, Clear Marks, Layout commands | Show Sidebar, Threaded View, Layout submenu; marks and bookmarks group |
| Window: Minimize, Zoom, Bring All to Front, window list | Minimize, Zoom, Bring All to Front; Windows submenu for the window list |
| Help: mbox Help | Help |
| — | Appearance submenu (Aqua/Geist, Follow System/Light/Dark) |

Copy, Select All and other text editing stay on their focused shortcuts, as
before; the action menu adds no cut/delete command for the read-only archive.
Recent archives keep the ten-item cap and missing-file filtering.

## Deliberate differences

- No terminal keybindings. Shortcuts follow platform conventions and the
  Silvestris command system.
- No body or subject text in production logs.
- Search matches the readable decoded body rather than raw HTML or an
  undecoded MIME envelope. This is an intentional improvement over upstream
  full-text matching, verified by the differential fixtures; the query grammar
  and boolean precedence are unchanged.
- The legacy binary sidecar is never read by the desktop path; the cache is
  app-owned, tagged with this application's schema and validated against the
  source fingerprint.
- A truncated MIME preview can have an incomplete attachment list. The UI says
  so, and full raw/EML export remains available.

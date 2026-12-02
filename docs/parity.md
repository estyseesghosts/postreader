# Parity checklist

Keyed to the audited mboxShell 1.4.2 source (`src/main.rs`, `src/tui/app.rs`,
`src/tui/event.rs`), not to its older manual.

Status values: **done**, **partial**, **excluded** (with a reason), and
**pending**. A capability is done only when a GUI route exists and its
semantics come from the upstream backend, not from an approximation.

## Open and indexing

| Upstream | Source | Desktop route | Status |
|---|---|---|---|
| `open FILE` | `main.rs` `Open` | File → Open, Ctrl+O, drag-open, command-line path | done |
| `index FILE [--force]` | `main.rs` `Index` | implicit on open; Tools → Rebuild Index (confirmed, cache preserved until success) | done |
| index cache validation | `index/builder.rs` | own cache index with source fingerprint; legacy sidecars ignored | done |
| cancel indexing | `build_index_cancelable` | Cancel in the opening progress area | done |
| empty file vs invalid MBOX | `index/builder.rs` | distinct alert text | pending |

## Browsing

| Upstream | Source | Desktop route | Status |
|---|---|---|---|
| message list | `tui/app.rs` | paged table: attachment, From, Subject, Date, Size; optional To/labels | partial |
| layouts horizontal/vertical/list-only | `app.rs` layouts | View menu and persisted preference | done |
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
| query grammar | `search/query.rs` | search field, syntax help and filter sheet | done (parsed by upstream) |
| metadata matching | `search/metadata.rs` | paged metadata predicate | done |
| full-text, `body:`, `filename:` | `search/fulltext.rs` | bounded paged body scan with cancellation | done |
| free text searches body and metadata | `search/mod.rs` | same upstream predicate | done |
| invalid filter reporting | `SearchQuery::invalid` | inline error, query not run | done |
| search history | `app.rs` session history | session-local bounded menu | done |

## Export

| Upstream | Source | Desktop route | Status |
|---|---|---|---|
| EML single/multiple, `--qp` | `export/eml.rs` | File > Export… → EML, quoted-printable option | done |
| CSV, separator, File column | `export/csv.rs` | File > Export… → CSV, separator field | done |
| TXT | `export/text.rs` | File > Export… → Text | done |
| HTML sanitized/raw/remote/inline | `export/html.rs` | File > Export… → HTML with warned non-default options | done |
| MBOX selection | `export/mbox.rs` | File > Export… → MBOX | done |
| Maildir | `export/maildir.rs` | File > Export… → Maildir | done |
| attachments, date/sequence naming | `export/attachment.rs` | Save Attachment(s), File > Extract Attachments… | partial |
| merge inputs, dedup, source header | `export/mbox.rs` | File → Merge Mailboxes…, ordered inputs, dedup and source-header toggles | done |
| marked/filtered/all scopes | `main.rs` `--query` | export menu freezes selected, marked, results or all | done |

## Tools and configuration

| Upstream | Source | Desktop route | Status |
|---|---|---|---|
| `stats [--json]` | `main.rs` `Stats` | Tools → Archive Information, export JSON/CSV | done |
| `config path/show/defaults` | `main.rs` `Config` | Preferences is a separate GUI document; Help explains diagnostics | partial |
| layout/theme/sort/date/cache options | `config.rs` | Preferences: theme family/appearance, layout, default sort/direction, date format, preview budget, cache folder, export naming/separator, recent list | done |
| cache inspection and removal | `main.rs`, `config.rs` | Archive Information and Clear Cache show bytes under the app cache only | done |
| help, search syntax, privacy | `MANUAL.md` | Help sheet: syntax, formats, read-only guarantee, truncation, shortcuts, attribution | done |
| completions, manpage | `main.rs` | excluded: terminal tooling, not an archive feature | excluded |
| JSON stdout for search/stats | `main.rs` | excluded: replaced by the GUI and statistics export | excluded |

## Deliberate differences

- No terminal keybindings. Shortcuts follow platform conventions and the
  Silvestris command system.
- No body or subject text in production logs.
- The legacy binary sidecar is never read by the desktop path; the cache is
  app-owned, tagged with this application's schema and validated against the
  source fingerprint.
- A truncated MIME preview can have an incomplete attachment list. The UI says
  so, and full raw/EML export remains available.

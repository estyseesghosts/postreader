# Architecture

This document records the boundaries and the reasons for them. It is not a
line-by-line map of the source; the crates and rustdoc cover that.

## Crates

```text
archive ---> mboxshell backend (parser, MIME, search grammar, exporters)
   ^
   |  owned DTOs only
viewer
   ^
   |
desktop ---> Silvestris ---> GPUI
```

`archive` is headless and testable without a display. `viewer` turns archive
rows and previews into display strings and owns the interaction state machine.
`desktop` composes Silvestris windows and views and owns nothing the other two
could not test.

No crate re-implements the MBOX parser or the query language. The fork's
parser remains the single scanner; the desktop index is derived from it.

## Why the disk index exists

mboxShell's `MailEntry` is about 1.3 KB per message. A million-message archive
therefore costs over a gigabyte before the UI exists, and `build_index` returns
the whole `Vec<MailEntry>`. Rendering virtualization does not fix that: the
collection is still resident.

The desktop path stores one row per message in a redb database under the
application's cache directory. Bodies and attachment bytes are never indexed.
A page read returns bounded projected rows; the full lossless `MailEntry` is a
blob that is decoded only when a caller needs every field.

The source is opened read-only. A cache is valid only when the file's size,
nanosecond modification time and a SHA-256 prefix fingerprint match the values
recorded at build time, and when the schema version matches. Invalid, stale or
truncated caches are rebuilt; they are never trusted because they came with an
archive.

## Worker model

```text
GPUI thread --- commands/progress ---> worker service
      ^                                    |
      +--------- owned DTOs ---------------+
```

Three lanes, each on its own thread and each holding its own handle:

- the index lane owns the one writing handle: open, rebuild and view building
  (search, sorting, threading);
- the reader lane holds a read-only handle and answers pages, previews and raw
  pages, so a long search never delays the message the user selected;
- the background lane holds another read-only handle for export and
  statistics, with room for one running job and one waiting. Merging runs on
  the same lane but needs no open archive: it reads its own inputs.

The cache is opened in redb's multi-writer mode so the read-only handles can
share the file with the live writer. Every handle is created and dropped on the
thread that uses it; no open file handle is sent between threads.

Every open has a generation. Every request carries the archive generation and
a monotonically increasing revision; a result whose tag does not match the
current state is dropped. Preview requests are latest-wins, and the reader
lane coalesces the previews already queued before it decodes one. Paging
requests are bounded by what the table is missing, not by the archive size.
View requests are latest-wins too: the accepted view revision is recorded,
the index lane skips queued work strictly older than it, and only a running
view (not a preview, export or open) is cancelled to replace a search. The UI
keeps the published view until a replacement is accepted, so a busy lane never
blanks the list. Cancellation is an atomic token checked at I/O boundaries, so
a replaced or closed archive stops its jobs without waiting behind the queue.

`MboxStore` contains `Rc` and mutable seek state, so it stays on its worker
thread. The archive crate owns its own read helpers instead of sending it
across threads.

## Bounded data

- Index build streams records in bounded transactions.
- Paged reads fetch a view's rows by ordinal from the index; no deep `OFFSET`,
  no all-row copy in the process.
- Previews have an 8 MiB raw input budget and a 4 MiB decoded-text budget. The
  retained preview cache is byte-weighted, 16 MiB by default.
- Raw source display pages over the file; it never allocates the whole message.
- Full-text search reads and decodes one bounded message at a time and never
  populates the preview cache.
- Exports stream per message and report per-message failure. Conversion formats
  that need the whole message are refused above a documented bound; EML, MBOX
  and Maildir stream instead.
- A merge streams one message at a time and keeps duplicate evidence in a
  temporary redb table under the app cache, so its memory does not grow with
  the number of messages. The output is renamed into place only on success.
- Statistics stream the index tables; the result holds only fixed aggregates
  and the top senders, and is never recomputed per frame.

## Search

The query string is parsed by mboxShell's `parse_query`; no translation into
index queries is attempted. Paged execution feeds bounded batches of decoded
entries through mboxShell's metadata predicate. Body groups are evaluated
against the same readable text the reader shows (`archive::body`), so a
`body:` or bare-word term matches HTML-only mail and does not search raw
markup or an undecoded envelope. The upstream `SearchQuery` grammar and
boolean precedence are preserved: each term is evaluated against its intended
fields, and negation is applied to that evaluation, never to an OR of
substring probes. A body the scan could not decode within its budget is
unknown evidence: it can prove a positive match but can never complete a
negative one, so the view reports itself as partial. The index narrows cheap
metadata filters and orders rows; it never decides a text match.

## Readable bodies

`archive::body` turns the decoded alternatives from the bounded preview read
into display text. A usable `text/plain` part wins unchanged (line endings are
normalized to LF); only when it is absent is a decoded `text/html` part run
through `html2text`. Conversion is bounded on both input and output, keeps
paragraphs, lists, tables, quoted blocks and restrained link footnotes, drops
scripts, styles and metadata, and never fetches a resource. The retained text
and raw source are truncated on UTF-8 boundaries. The preview reports the
source it used and any error; attachments keep their MIME part identities.
Search uses the same function, so what matches is what the reader shows.

## Reads and truncation

A message over the raw budget is decoded from its head with an explicit
truncated status. Attachment lists from a truncated parse are labelled
incomplete. A search that skips unread bytes reports an incomplete result
rather than a complete no-match. Complete raw and EML export still copies the
message by checked range.

## UI

The window is a Silvestris `WindowFrame` with one standard `Toolbar`, a source
list for labels, a paged message table and a reader. There is no application
menu strip: the toolbar carries Open, Threaded, Mark and Bookmark as pictorial
items, and a pictorial Action pop-down at the trailing end builds a `MenuModel`
from the same command registry as the keyboard shortcuts, so checked, enabled
and recent states come from one source. The table talks to a
paged row source: a cache miss draws a stable placeholder and requests a range
outside render. Selection identity is the message identity (archive generation
plus sequence), never the viewport ordinal.

Tools are sheets rather than extra windows: Archive Information, Merge
Mailboxes, Preferences and Help share the modal session and the same
Silvestris controls. Destructive actions (rebuild, clear cache) ask first, and
cache removal is limited to paths under the application's cache directory.

Interface and text scale are Silvestris preferences. `AppSettings.scale` stores
a `ScalePreferences` (interface percent plus follow/independent text mode),
serialized with serde defaults so an older settings file opens at 100% with text
following the interface. Startup applies it with `scaling::set_preferences`
after `silvestris::init` and before the first window. Each render root starts
with `scaling::content_root`, text roles resolve through `scale.font_px`, and
authored geometry resolves through `scale.ui_px`. Hairlines, flex ratios,
pointer deltas and persisted window bounds stay logical.

Persisted lengths follow the component that owns them: the sidebar width is
kept in baseline units because `Shell` converts on layout and divides pointer
deltas before reporting, while split divider positions stay logical because
`SplitView` lays saved positions out as logical pixels and only scales pane
minimums. The default window size and minimum are derived from the resolved
scale; a restored frame is logical window space and is left alone. The
Preferences sheet embeds `ScaleSection`; its body scrolls while the error and
the Save/Cancel actions stay pinned below it.

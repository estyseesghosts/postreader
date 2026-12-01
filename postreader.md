# Silvestris MBOX viewer — implementation plan

## Scope and verified baseline

Build a standalone, native Rust/GPUI desktop archive reader for Windows and Linux. The application opens an existing MBOX in place, browses its messages, searches and filters it, displays headers, bodies and attachments, and exports selected data. It is not a mail client: no accounts, SMTP, synchronization, import, modification of messages, or network-dependent features. All normal operations work offline. Functionality, predictable memory consumption and responsiveness take priority over decorative polish.

Implement against these verified default-branch heads (checked December 1, 2026):

- [Silvestris dfeb3cd](https://github.com/estyseesghosts/silvestris/tree/dfeb3cde2844a7639de5c0605345c364da9658ca).
- [mboxShell 1.4.2, 3abe7dc](https://github.com/dcarrero/mboxshell/tree/3abe7dcd5ce72614c88b16da64eb3a7f63c3c7cd).
- [Rust style guide](https://github.com/estyseesghosts/style-guides/blob/e20629c942d3d29ce5301bb417f07da60ff344ca/rust-style-guide.md), [Markdown style guide](https://github.com/estyseesghosts/style-guides/blob/e20629c942d3d29ce5301bb417f07da60ff344ca/markdown-style-guide.md), and [Google Rust Style Guide](https://google.github.io/styleguide/rust/).
- [HIG-09](https://github.com/estyseesghosts/hig-09/tree/08e42df94a60ce97d56c07950ab1e8183903b3aa), particularly Windows pp. 191–246, source lists p. 208, toolbar p. 200, list views p. 333, scrolling lists p. 328, controls, menus and layout pp. 347–368.

Throughout this plan, S denotes the pinned Silvestris tree and M the pinned mboxShell tree. Paths are relative to those repositories. Proposed symbols are explicitly new interfaces, not claims that they already exist.

### Corrections to the supplied notes

- M exposes a Rust library, but its `Cargo.toml` directly depends on Ratatui and Crossterm and `src/lib.rs` unconditionally exposes the TUI. Do not confuse ignoring terminal rendering with excluding those dependencies.
- Its MBOX parser scans headers and attachment hints; the existence of `src/parser/eml.rs` does not mean standalone EML input is supported. The manual explicitly documents MBOX-only input. EML export is supported. Do not advertise PST, MSG, Maildir or individual EML import.
- M's `MailEntry` retains strings, recipients, labels, references, etc. Its own source estimates 1.3 KB/entry: roughly 1.3 GB for one million messages, before GUI overhead. `build_index_cancelable` accumulates every entry and `load_index_from_file` reads the entire sidecar before decoding entries. Streaming the source archive alone is insufficient.
- `MboxStore` caches count-limited `Rc<MailBody>` values, defaults to 50 entries and has a 256 MiB raw decode cap. Its `get_raw_message` and `get_attachment` allocate an entire message. Do not claim all exports stream or that the existing preview cap guarantees low peak memory.
- S's `TableView<T>` renders a virtualized viewport, but `ListController<T>` owns its complete collection and lookup structures. Rendering virtualization is not storage virtualization.
- M's manual identifies itself as v1.2.2. Use the current code to settle discrepancies, including the current Maildir exporter and CSV File column.

### Reference applications and intended UI

The two comparison products are [zoltanf/MboxViewer (Electron)](https://github.com/zoltanf/MboxViewer) and [Mbox Viewer Pro (WinUI)](https://mboxviewerpro.com/features/), not the older similarly named [eneam/mboxviewer](https://github.com/eneam/mboxviewer). The WinUI app's [changelog](https://mboxviewerpro.com/changelog/) documents use of WebView2 for HTML; the product's [Windows guide](https://mboxviewerpro.com/guides/how-to-open-mbox-file-on-windows/) describes large-mailbox indexing, threading and attachments. The advertised performance figures are vendor claims, not benchmarks for our application. The WinUI source was not available for inspection; use its documented behavior, not assumptions about its internals.

| Reference | Adopt | Do not copy |
|---|---|---|
| Electron MboxViewer | Single-file open, indexing feedback, searchable message list, independent reader, attachment extraction, bookmarks, individual EML and selected MBOX export; persistent disk index | Chromium/Node, PST support, browser layout, loading all list rows |
| WinUI Mbox Viewer Pro | Archive-style navigation, threaded and flat browsing, advanced search, header/attachment inspection, keyboard navigation, drag-open and local export | WebView2, paid limits, platform-specific shell, HTML as an executable document, unsupported input formats |
| Older Windows MBox Viewer (secondary reference) | Compact columns, batch export, related-message grouping | Its Windows-specific implementation, printing/PDF scope expansion |
| mboxShell | Complete archive-domain capabilities and matching search/export semantics | Terminal widget layout, terminal keybindings and process/stdout integration |

Use a normal Silvestris window with an archive title; toolbar with Open, Export, Search and appropriate view commands; optional left label source list; central resizable message table; right or lower reader with headers, body and attachment list; bottom status area showing count, active filter and progress. Default to table above reader so addresses, date and subject have room. Offer list-only and side-by-side modes. Use a single active archive initially; opening another replaces it after confirmation if work is pending. A merge operation can select multiple inputs without opening all archives in the reader.

The table columns are attachment indicator, From, Subject, Date and Size; optional To and label columns. Sort by actual values, not display strings. Use single-line elision, keyboard navigation, independent scrolling, adjustable columns and pane dividers. Do not turn list rows into large cards. The reader shows subject, full addresses, date, attachments and selectable content. Use Silvestris theme tokens, standard frame controls, active/inactive list selection and ordinary menus, not custom-painted copies of Aqua controls. Follow HIG-09 layout, keyboard focus and dialog patterns. Use open-licensed icons and the kit's font roles; no Apple assets.

## Implementation tasks

Implement sequentially unless a task explicitly permits parallel work. Each task is a reviewable change with tests. A GUI demo is not completion of the backend memory work. All tasks inherit the pinned style-guide and HIG references above. Use small crates, clear ownership, qualified module-level function calls, imported type names, explicit errors, no production panic paths, no broad glob imports or unneeded abstractions. Follow existing repository rules when changing upstream code, and put the Google and project Rust guides in the new application's AGENTS.md.

### Task 1 — Establish project boundaries, dependency pins and parity inventory

**Grounding:** M `Cargo.toml`, `src/lib.rs`, `src/main.rs`, `src/tui/app.rs`; S `Cargo.toml`, `crates/silvestris/Cargo.toml`, `AGENTS.md`.

**Instructions:**

1. Create a separate Cargo workspace (working name `mbox-desktop`). Use `crates/archive` for headless archive operations, `crates/desktop` for GPUI application/window/action wiring, and `crates/viewer` for mail-specific views and presentation state. The desktop crate depends on the other two; viewer may consume archive DTOs; archive must never depend on GPUI, Silvestris or viewer.
2. Pin S to the verified revision and use its exact GPUI and gpui_platform Zed revision `6b720973027999bae402df23d469026f4cced988`. Select `default-features = false`, `files`, `std-fs`, and only the font families required for chosen themes. Files enables views and windows transitively. Enable preferences only if using the kit's preference UI. Do not pull in document panels, workflow or tiling by default.
3. Pin M to the audited commit initially, then a documented maintained fork revision if tasks require changes. Retain MIT notice and upstream attribution. Commit Cargo.lock and note toolchain/platform requirements.
4. Create a parity checklist keyed to actual commands in M's `main.rs` and TUI actions/state in `app.rs` and `event.rs`, not just the older manual. Track open/index/rebuild/stats/search, all export modes, attachment extraction, merge, sorting, labels, threading, body search, raw/full headers, marked selections, layouts, configuration and help. Map CLI-only presentation (JSON stdout, completion generation, manpage) to appropriate GUI equivalents or documented developer-only exclusions.
5. Add scripts or CI jobs for formatting, check, Clippy and tests. Record dependency tree with features and a baseline release build.

**Deliverables:** Workspace, AGENTS.md, pinned lockfile, architecture note, parity checklist, Windows and Linux CI.

**Avoidables:** New parser crate unrelated to M, command-line subprocess wrapper, generic mail-client framework, broad Silvestris fork, unrelated UI redesign.

**Regression traps:** Two GPUI revisions create incompatible types; default features silently pull unrelated crates; a test-only dependency can hide a missing production feature. Build the actual release target on both platforms.

### Task 2 — Isolate the mboxShell backend without breaking its CLI

**Grounding:** M `src/lib.rs`, `Cargo.toml`, `src/main.rs`, `src/tui/threading.rs`, `src/tui/app.rs`; S feature-separated facade in `crates/silvestris/Cargo.toml`.

**Instructions:**

1. In a minimal M fork or upstream patch, gate TUI module and terminal dependencies behind a default-enabled `tui` feature; gate CLI-only dependencies and binary behind a `cli` feature, with the binary requiring its needed features. Preserve default cargo install behavior. Backend modules must compile with no default features. Keep locale/config facilities required by core available; do not blindly gate everything imported by main.
2. Move the JWZ threading domain algorithm out of the TUI into a headless module, leaving a compatibility re-export if useful. Similarly extract reusable statistics or query-construction functions currently embedded in main/app; leave terminal input and rendering behind.
3. Define the new adapter API around archive identity, stable message identity, paged rows, search request, message preview, attachment descriptor, export request and job progress. Use values and typed enums; expose errors with operation context, not terminal strings. Message identity must include archive instance and sequence/offset; Message-ID is not unique.
4. Keep `MboxStore` on its worker thread: it contains `Rc` and mutable seek state. Transfer owned bounded preview data across the worker boundary, or use a deliberately designed Send-safe shared representation. Do not use unsafe Send implementations.
5. Run upstream tests with default features and headless tests with no defaults. Check the GUI's release dependency graph for absence of ratatui/crossterm and CLI-only dependencies.

**Deliverables:** Small documented backend patch, core build target, archive API and fixture tests, retained working CLI/TUI.

**Avoidables:** Calling private CLI handlers through command execution; copying parser modules into the app; mechanically deleting upstream features; duplicating threading logic.

**Regression traps:** Terminal-free builds still link terminal crates through another dependency; upstream default CLI stops building; shared store read races alter file offsets.

### Task 3 — Establish bounded indexing and disk-backed metadata

**Grounding:** M `src/index/{builder,format,auth,reader}.rs`, `src/parser/mbox.rs`, `src/parser/header.rs`, `src/model/mail.rs`; S `crates/silvestris-views/src/binding.rs`.

**Instructions:**

1. Benchmark the existing `build_index_cancelable` and `load_index` on fixtures and synthetic 10k/100k/1m-message archives. Report peak private memory, reopen latency and bytes on disk. Keep the existing backend as a correctness oracle, not the final GUI storage path.
2. Introduce a streaming index-entry sink using the existing `MboxParser::parse_headers_scanned` and `parse_headers_to_entry_scanned`. Preserve all MailEntry fields, attachment hints, sequence assignment, skipped-message behavior, Google Groups naming and MBOX separator semantics. Do not write a second scanner. Check cancellation at bounded I/O intervals, including during one very long message.
3. Implement a disk-backed GUI index (SQLite with bounded connection cache is a reasonable choice here). Store archive fingerprint/schema version and one metadata record per message, keyed by sequence, with 64-bit offsets and lengths, sortable date/size/from/subject keys, and normalized label/address lookup as required by existing query semantics. Store full lossless entry data as well as projected row values. No bodies or attachment bytes in this index. Use bounded transactions (e.g. 512–2048 records) and prepared statements. Cap cache and temporary-memory usage; large sorts and joins may spill to disk.
4. Persist in an application-owned per-user cache, not a writable condition on the source's directory. Retain upstream source checks (size, mtime, prefix fingerprint) and validity/version checks; strengthen with file identity and recheck source before publish. Never implicitly trust arbitrary sidecars delivered with an archive. Preserve upstream auth/validation for any legacy sidecar consumption; do not bypass it by reading its serialized records directly. Validate offset + length with checked arithmetic against the opened file size.
5. Build into an unpublished staging index; close/flush and atomically commit the completed index only after successful scan and source identity recheck. Cancel/failure leaves previous valid cache intact and cleans the app-owned staging file. Detect invalid, truncated or stale cache and rebuild. Permit read-only source media. If cache space is exhausted, fail clearly; never silently revert to an unbounded in-memory index.
6. Expose count, bounded range reads, single-entry lookup, label counts, and query/order result cursor. Stable ordered views may materialize ordinal-to-message-ID mappings on disk; avoid repeatedly using deep SQL OFFSET for viewport jumps. Batch pages, e.g. 128–256 rows; only a few pages resident. Index construction and reopening must not construct Vec<MailEntry> for the entire corpus.
7. Keep M's legacy binary format and CLI behavior unless an upstream migration is explicitly designed. The desktop index is a separate cache derived from the same parser, not a competing mail parser. Compare results against upstream on small and medium fixtures. Test source mutation during build, corrupted cache, two same-basename archives, multi-gigabyte offsets, empty file versus invalid non-MBOX and cancellation.

**Deliverables:** Disk index schema/version, streaming builder, paged read interface, bounded page cache, cache lifecycle tests, baseline and improved benchmark reports.

**Avoidables:** mmap the entire sidecar and claim it uses no memory; serialize a giant vector to JSON; cache full decoded bodies; one DB per message; SQL search interpolated from user strings.

**Regression traps:** Loading existing binary index materializes raw bytes plus all metadata; sorting/label aggregation leaks an all-entries vector into the UI; cache reused for modified source; cancellation publishes partial index. Verify source bytes remain unchanged.

### Task 4 — Make individual reads and MIME processing memory-safe

**Grounding:** M `src/store/reader.rs`, `src/parser/mime.rs`, `src/model/{mail,attachment}.rs`, `src/config.rs`; S `crates/silvestris-controls/src/selectable_text.rs`.

**Instructions:**

1. Add explicit per-store options to M or the core adapter: raw preview budget, decoded-content budget, weighted cache plus entry count ceiling. Default low-memory profile: 8 MiB raw input per preview, 4 MiB decoded/display text, 16 MiB retained preview cache, and one active decode. Measure actual intermediate allocation and lower limits if parser expansion exceeds the working budget. Retain original CLI defaults unless explicitly changing them upstream.
2. Do not use count alone as a weight. Account for allocated capacities of strings, headers, attachment descriptors and rendered text. Include active preview handles and queued results in accounting; evicted entries may remain alive. Prefer no body cache initially over an inaccurate cache. Search reads may never populate the reader cache.
3. Replace paths that use unbounded `get_raw_message`, `get_attachment` or `read_message_at` for arbitrary lengths. For raw source display, seek and page chunks; for MIME preview, use existing parser bounded input and explicit truncated status. Never convert truncation into a successful complete attachment list or a complete negative search result.
4. Build a bounded MIME traversal/extraction path for oversized messages: read message ranges in chunks, enumerate parts and headers with limits, decode relevant transfer encoding incrementally to a sink, and spool only when required by a parser. Reuse M's MIME semantics and tests; this is a targeted addition to the backend, not a whole new RFC parser. If a specific malformed/unsupported oversized MIME structure cannot be decoded safely, preserve exact raw/EML export and report the limitation. For ordinary messages retain existing fast path.
5. Distinguish full/raw headers, text, HTML-derived text, attachment metadata, truncated preview and decode failure in result types. Preview can load progressively or display a bounded excerpt with a clear Load More action; never allocate all content just because the user scrolls to the end. Bound line length, nesting depth, attachment descriptor count, image dimensions and decode scratch space; make limits visible where they affect results.
6. Verify multiple From/To/Cc/Bcc headers and repeated address fields. M's `MailEntry.from` represents only the first sender and index has no Bcc field. Parse full headers for recipient and sender display on demand using existing header/MIME facilities. Show Bcc only if actually present in archived mail; never infer recipients from Gmail labels or thread members.

**Deliverables:** Bounded decoder policy, byte-count tests, oversized-message extraction/read path, complete address/header presentation DTO, corruption/error tests.

**Avoidables:** Raising MAX_DECODE_BYTES, spawning one worker per click, rendering entire base64 attachments, recoding MIME with string splitting, silently omitting recipients.

**Regression traps:** Truncated MIME may miss subsequent attachments; attachment selection identity changes after reparse; encoded subjects/headers and mboxrd unescaping regress; raw display requires an entire Vec. Test fixtures with multipart, escaped From lines, UTF-8 BOM, malformed encodings, repeated headers and giant attachments.

### Task 5 — Implement worker lifecycle and archive application state

**Grounding:** M `src/tui/app.rs` SearchJob/ExportJob, `src/index/builder.rs` cancellation, `src/search/mod.rs`; S `TableView` and GPUI entity model in `crates/silvestris-views/src/table_view.rs`.

**Instructions:**

1. Define explicit Empty, Opening, Ready, Failed, Closing states; each open gets a unique generation. Use a bounded command queue and a capped worker pool: one metadata/index lane and one reader lane; export/search jobs share bounded background capacity. Limit simultaneous heavy jobs on slow disks and do not starve the selected message read.
2. All file seeks, SQLite queries, header parsing, MIME, exports, statistics and thread-building execute off the GPUI thread. UI callbacks submit work and render the most recent immutable DTO. Never block GPUI on a thread join or lock held during I/O.
3. Coalesce scroll/page and selection requests. Implement latest-wins preview cancellation, monotonically increasing query/request revision, and result tags containing archive generation, query revision and message identity. Drop stale results before applying any state.
4. Send bounded progress at around 5–10 updates/s and one terminal result. Index reports bytes scanned; search reports scanned messages and partial/complete status; exports report completed/failed/skipped. Distinguish indeterminate work from known progress.
5. On archive replacement/close, cancel requests, release page and preview caches, dispose of handles and ignore delayed callbacks. On exit with export active, offer cancel/wait rather than abandoning outputs. Store only preferences/recent paths across runs.

**Deliverables:** Headless state-machine tests, worker service, bounded channels, responsive cancellation and lifecycle tests.

**Avoidables:** Unbounded task spawning, per-row database reads during render, duplicate UI/backend metadata vectors, synchronous worker joins on UI.

**Regression traps:** Rapidly switching A → B → A displays stale B content; cancelled search overwrites new scope; closing leaks an Arc to a whole archive; a progress callback re-renders every row.

### Task 6 — Add a reusable paged table source to Silvestris

**Grounding:** S `crates/silvestris-views/src/{binding,table_view,table}.rs`, `docs/table.md`, `crates/silvestris/tests/table_view.rs`; M TUI `visible_indices` in `src/tui/app.rs`. HIG pp. 328, 333.

**Instructions:**

1. Add an opt-in external row-source model to the views crate. Define row count, stable row key, cached range retrieval and external sort request; the provider is responsible for async fetching and never performs disk I/O in the cell renderer. A cache miss draws a stable placeholder and requests a range outside render. Maintain bounded visible+overscan rows.
2. Reuse TableView column headers, resizing/reordering, selection, zebra stripes, focus styling, scrolling and keyboard behavior. If the generic controller cannot be reused without owning all rows, extract its reusable presentation/interaction pieces and retain the existing ListController API unchanged. Do not make every existing consumer async.
3. Keep selection identity independent of viewport ordinal and loaded page. Single click, Shift range, Ctrl toggle, arrows, Home/End, Page Up/Down, Ctrl+A, Escape and context menus must work. Represent large selections as range/query snapshot plus exceptions or disk-backed sets, not a million strings. Selection change should not rebuild the collection.
4. Handle count/order revision changes and page invalidation atomically; restore selected key if still in result, otherwise clear selection and preview. Sort on backend using typed keys plus sequence tie-breaker. Ensure scrollbar works at million-row scale without precision/jump errors.
5. Publish the small generic addition in S, include demo with a generated million-row provider, update docs, tests and compatibility probes. Pin the new S revision in the desktop application.

**Deliverables:** Paged source API/table implementation, existing table compatibility, synthetic large-table regression test, docs and consumer pin.

**Avoidables:** App-only clone of TableView, one Entity per message, filling placeholder Vec with one element per row, storing all row keys in HashMaps, synchronous sorting on UI.

**Regression traps:** Fixed row height versus variable row content breaks virtual scrolling; selection actions export viewport indices instead of message IDs; old Keeper/file panel tables regress; total rows change while an earlier page response is pending.

### Task 7 — Build the window, open flow and archive navigation

**Grounding:** S `AGENTS.md`, `crates/silvestris-files/src/file_panel/{open,panel,native}.rs`, `crates/silvestris-views/src/source_list.rs`, `crates/silvestris-controls/src/scope_bar.rs`, `docs/table.md`; M `src/tui/app.rs` layouts/labels and `src/mailbox_naming.rs`. HIG Windows/source lists/toolbars pp. 191–214, layout pp. 347–368.

**Instructions:**

1. Start from Silvestris's demo/window composition patterns: use WindowFrame, Shell, SourceList, standard toolbar items, standard split/resizing controls, text fields, status/bottom bar and file panels. Verify actual exports and signatures at pinned S; do not invent a shadow widget hierarchy where a kit component exists.
2. Build empty welcome/open state with File → Open, Ctrl+O, recent files and drag-open, accepting regular MBOX files including extensionless archives. Validate content through backend; show file-not-found, permission, invalid-file and indexing errors in normal alerts/sheets with repair actions. Open read-only. Support command-line path and OS file association without making app the automatic default.
3. Implement default horizontal split, vertical split, list-only with Enter opening message, sidebar show/hide, persist window geometry and divider position. Enforce sensible minimum widths and heights; no controls overlapping at 100–200% DPI. Source list contains All Messages, actual Gmail labels and appropriate Google Groups names. Counts come from index, not visible rows. Do not synthesize Inbox/Sent when absent.
4. Wire table to paged backend; show count, selected count, current ordering, filter and progress. On first open, keep UI interactive and provide Cancel. For completed archive show first page and select a message only when one exists. Distinguish empty archive, no results and loading.
5. Define File, Edit, View, Search, Tools, Help actions using kit command system, platform shortcut conventions and native selection behavior. Toolbar exposes common actions only; infrequent merge/rebuild/stats belong in menus. Use textual labels with standard kit icons where available; no custom mail-themed ornament.

**Deliverables:** Working shell opening and reopening real MBOX, layout modes, label scope navigation, paged table, menu/shortcut wiring and UI tests.

**Avoidables:** Tabs/session managers, importing into a mail account, giant toolbar ribbon, hard-coded colors, duplicate custom scrollbars, placeholder folder content.

**Regression traps:** Source-list filter and search reset each other; resizing drops selection; open dialog requires a writeable source directory; table takes focus when selecting text in reader; extension filter rejects valid archive.

### Task 8 — Implement the individual-message reader and attachments

**Grounding:** M `src/tui/widgets/mail_view.rs`, `src/tui/widgets/attachment_popup.rs`, `src/model/mail.rs`, `src/parser/mime.rs`, `src/store/reader.rs`; S `crates/silvestris-controls/src/{scroll_view,selectable_text}.rs`. HIG text and user input chapters.

**Instructions:**

1. On selecting a row show compact metadata immediately, then asynchronously load the body. Display subject, actual From addresses, To, Cc, Bcc if present, Reply-To where present, parsed date/time with original in raw headers, labels, size and message ID in an expandable detail section. Long address lists wrap or expand without hiding content. Provide copy address and copy full headers.
2. Provide mutually exclusive Plain Text, Full Headers and Raw Source views. Text uses native selectable text, respects line breaks, wraps long lines by default and preserves whitespace; optional no-wrap. HTML-only messages use existing `mime::html_to_text`. Offer an explicitly selected local HTML export/view action for visual fidelity, using M's sanitized HTML path. Do not auto-launch browsers or execute mail HTML in GPUI.
3. Render subject/headers separately from body; do not build one huge formatted String each frame. Large text uses bounded chunks and virtualized paragraphs/lines; preserve selection/copy across ordinary content, and explicit Save Full Body for oversized content. Reader has independent scroll and in-message Find Next/Previous, match count and highlight. Bound match storage (page results or counts); do not confuse body-find with mailbox search.
4. Attachment section shows filename (unnamed fallback), MIME type, decoded size where known, inline status, and availability. Allow selection, Save Attachment, Save All Attachments and copy filename. Use existing MIME part identity, not filename alone. For image preview, decode only selected safe raster image with dimension and byte ceilings; use lazy decoding and release texture on change. Other types can be saved without auto-opening. Display a clear message if preview truncated before a part.
5. No remote resources, scripting, active SVG rendering, embedded webview or automatic attachment open. Optional Open Saved Attachment is an explicit user action after save. For local HTML viewing use sanitized, remote-blocked export; raw HTML option belongs to export dialog with warning, not preview.
6. Provide double-click/message window only if it reuses the same reader and bounded state; not required for first release. Support keyboard focus between table/reader/attachments and Escape to return to list. Test HTML-only, plain-only, multipart alternative, inline CID images, huge attachments and broken MIME.

**Deliverables:** Reader, full/raw views, selectable content, in-body find, attachment list/extraction actions and MIME tests.

**Avoidables:** Treating body as Markdown, browser renderer, automatic link/image network requests, rendering all attachments in thumbnail grids, inventing Bcc from envelope metadata.

**Regression traps:** MIME alternatives displayed twice, HTML fallback drops entire message, attachment name collision resolves wrong part, raw headers render escaped entities, preview of A shows after B selected.

### Task 9 — Preserve full search and filter behavior

**Grounding:** M `src/search/{query,metadata,fulltext,mod}.rs`, `src/tui/app.rs` search jobs, query construction and history; S `crates/silvestris-controls/src/scope_bar.rs`, HIG search fields/scope bars pp. 205–207.

**Instructions:**

1. Reuse M's `parse_query` and predicate semantics for free text, from/to/cc/subject/body, has:attachment and no-attachment, label, filename, id, date exact/month/year/range, before/after, size units/comparison, quoted text, AND/OR/NOT. Syntax and precedence must match upstream (OR binds within its upstream groups, not SQL's default precedence). Use upstream metadata matching where valid; do not translate to approximating LIKE clauses and claim parity.
2. Provide search field, clear, search history (session-local and bounded), syntax help and advanced filter sheet with fields from the TUI filter popup. Preserve search-within-results as a frozen scope. Combine label scope with search deliberately and show both. Enter commits body-heavy search; debounce cheap metadata queries; avoid launching an expensive free-text body scan on every character.
3. Use `needs_body_scan` and existing search modules as semantic reference. Adapt execution to iterate bounded pages, not whole Vec<MailEntry>. Evaluate metadata first only when logically sound given groups/negations. Full-text uses uncached bounded decoding and checks cancellation regularly; filename search must inspect all applicable MIME metadata. For oversized messages implement bounded incremental matching or explicitly mark incomplete results; never silently report a complete no-match for unread portions.
4. Store result IDs/order on disk and expose count/page cursor. Use immutable scope/query generations and publish results in batches where meaningful; define what partial results mean and disable irreversible batch export against changing scopes. On cancellation allow explicit retain-partial or revert previous complete results, visibly labelled.
5. Build differential tests comparing new paged execution to upstream `search::execute` on ordinary fixtures for every field/operator, Unicode case folding, date/time boundaries and mixed metadata/body clauses. Test huge message, query cancellation, label switch, stale result and search-within-results. Preserve Ctrl+F focus mailbox search vs targeted reader find through separate command.

**Deliverables:** Query bar and builder, correct paged metadata/full-text search, within-results and labels, progress/cancellation, differential tests.

**Avoidables:** Full-text corpus in RAM, regex engine replacing parser, premature permanent body indexing, silently searching truncated bodies, unbounded search history.

**Regression traps:** Plain terms search body as well as metadata in actual upstream implementation; OR and NOT regress if pushed down incorrectly; duplicate Message-ID loses matches; search results change during export selection.

### Task 10 — Implement sorting, threads, bookmarks and bulk selection

**Grounding:** M `src/tui/threading.rs`, `src/tui/app.rs` sort/marked/thread fields, `src/index/reader.rs`; S `crates/silvestris-views/src/table_view.rs`, `docs/table.md`.

**Instructions:**

1. Support date/from/subject/size ascending and descending, typed stable comparator and sequence tie-breaker. Keep query/label scope intact across sort switches and selected message identity stable. Optional To/label columns should have documented comparators if sortable.
2. Expose Threaded View toggle using upstream JWZ algorithm and references/Message-ID/in-reply-to semantics, not same-subject grouping alone. Move construction off UI. For large archives, use disk-backed containers/edges and paged flattened nodes, or adapt the existing algorithm with bounded staging and external storage. Do not load all entry strings and all graph nodes simultaneously. Display indentation/disclosure, thread count/date range and allow selection of individual message or explicit whole-thread export.
3. Preserve upstream marked-message semantics separate from current highlight: Mark/Unmark, clear marks, view marks, export marked. Add local persistent bookmarks as reference-viewer convenience, keyed to validated archive identity plus message sequence, stored only in application state. Do not edit MBOX or infer bookmarks from duplicate IDs. Represent select-all by snapshot plus exclusions; bulk jobs enumerate IDs lazily.
4. Test threads with absent/duplicate IDs, missing parents, cycles, reference order, filtered scopes and mixed grouping. Compare simple cases to M's algorithm. Expensive thread construction reports progress and can be cancelled. If unsupported data is encountered, remain in flat mode with an explicit warning.

**Deliverables:** Stable sort, threaded view, marks/bookmarks, bulk selection/export scope, large-thread benchmark and parity tests.

**Avoidables:** Building a second full archive vector for sorted view; marking all by creating a million GPUI objects; making bookmarks indistinguishable from selection; unconstrained thread graph memory.

**Regression traps:** Sort changes Message-ID identity; selecting collapsed thread silently exports more messages than indicated; expired bookmarks point at another archive revision; graph cycles hang worker.

### Task 11 — Implement all message export and attachment extraction features

**Grounding:** M `src/export/{eml,csv,text,html,maildir,mbox,attachment}.rs`, `src/main.rs` cmd_export/cmd_attachments and export options, `src/fsutil.rs`; S `crates/silvestris-files/src/file_panel/{save,panel,open}.rs`; HIG save dialogs and sheets.

**Instructions:**

1. Provide Export Selected (single or multi), Export Marked, Export Current Results and Export All. Dialog explicitly shows frozen scope/count, format, destination, options and expected output shape. Export single EML with Save As; directory for multiple EML/TXT/HTML/attachments/Maildir; file for CSV and MBOX. Reuse format-specific backend functions via streaming adapters rather than duplicating formatting.
2. Cover EML, CSV, TXT, HTML, MBOX and Maildir. Preserve EML quoted-printable option; HTML sanitized/remote-blocked default, inline images option, raw archival HTML and allow-remote-images as clearly warned non-default export options only. Never preview or execute raw export. CSV separator and sequence naming must match upstream including 1.4.2 File column semantics; preserve date/subject and zero-/one-based sequence names and width. Support per-message AttachmentMeta selection and bulk attachments with separate folders, matching names to exported messages.
3. Audit every exporter for whole-message buffers, whole-selection arrays and retained InlineImages. Introduce streaming writers and bounded batches where needed. Raw MBOX/EML export uses checked range copy with proper envelope handling and mbox escaping; EML QP conversion and MIME-derived outputs use incremental transformation or bounded spool. Do not export a truncated preview as the complete message. Maildir layout and filenames follow upstream conventions; count bytes actually written. Use fixture differential tests against upstream; preserve data byte-for-byte where format permits.
4. Validate destination against source identity (including symlink/hardlink aliases) and all merge inputs. Never overwrite source or unrelated existing files. Use upstream sanitized filenames and safe output helpers, collision-safe creation and explicit overwrite confirmation for user-named output. Prevent path traversal from attachment filenames; handle Windows reserved names, long paths, Unicode and duplicates. Use app-owned temporary outputs and commit on success. On cancel remove only uncommitted output created by this job; report completed files and failed/skipped messages.
5. Run jobs off UI, with cancelable per-chunk progress and bounded memory. Present final output path and counts; offer Open Folder, not automatic execution. Preserve original message order or explicitly documented chosen order. Do not silently export only visible page.
6. Test every format, multi-select across pages, marked and filtered scopes, collisions, full/readonly disk, cancellation, megabyte/GB-sized message, duplicate filenames and malicious path components. For oversized MIME exports that cannot be converted safely, report per-message failure and offer lossless source/EML rather than falsely successful partial output.

**Deliverables:** All six message formats, single/bulk attachment actions, appropriate option dialogs, precise progress/cancel/error handling and byte-equivalence tests.

**Avoidables:** PDF printer or external mail client; automatic opening of saved HTML/attachments; entire export collected in memory; modifying source; undocumented feature loss.

**Regression traps:** HTML sanitization or remote-blocking defaults change; CSV File column inconsistent with generated folders; export reads stale offsets after source replacement; attachment filename used as path; final artifact left incomplete on disk without notice.

### Task 12 — Add archive tools, merge, statistics, cache management and preferences

**Grounding:** M `src/main.rs` cmd_stats/cmd_index/cmd_merge/cmd_config, `src/index/reader.rs`, `src/export/mbox.rs`, `src/config.rs`; S preferences/file panels and HIG standard preferences/layout guidance.

**Instructions:**

1. Add Tools → Archive Information showing file path/size, message count, date range, index size/build time, attachment count/percentage, duplicate and missing Message-ID counts, unique IDs and top senders. Compute aggregates from disk index with bounded scratch; export JSON/CSV statistics if appropriate for CLI parity. Do not recompute on every frame.
2. Add Rebuild Index with confirmation, cancel/progress and stale-cache handling. Clear Cache affects only app-owned cached files and never original archives or user exports; show disk consumption and allow relocating cache. Preserve valid index until successful rebuild. Provide Recent Files management.
3. Add Merge Mailboxes sheet: select two or more files, order, explicit output MBOX, dedup toggle (default upstream behavior), source-header toggle. Use `merge_mbox_files` semantics; adapt to stream inputs and use disk-backed dedup identity if necessary. Do not open all input entries or raw messages in RAM. Snapshot/validate every input and reject source-as-output. Report messages written, duplicates removed, source headers and output size. Commit complete file atomically or report partial/failure.
4. Preferences: persistent layout, default sort/direction, date formatting, theme through Silvestris, sidebar, low-memory budget/cache directory, export naming/CSV separator, locale where supported. Separate GUI config from global M CLI config to avoid changing terminal behavior; document mappings. Validate/clamp settings; no hard-coded maximum that silently becomes unlimited.
5. Help includes search syntax, export format explanation, privacy/read-only guarantee, truncation limitations, shortcuts and upstream attribution. Completion scripts and terminal manpage generation remain CLI tooling, not desktop features. Offer diagnostics with redacted/archive-insensitive default logging; no body/subject logging in production.

**Deliverables:** Statistics, force rebuild, merge, cache controls, persisted preferences and help, parity checklist updated.

**Avoidables:** Mail account preferences, global settings mutations, loading all merge inputs, deleting neighboring files to clear cache, automatic sync.

**Regression traps:** Dedup drops distinct messages without IDs; source-header option mutates original; preference change invalidates ongoing request; rebuild wipes bookmarks or previous good cache without reporting.

### Task 13 — Prove performance and correctness on low-end hardware

**Grounding:** M `benches/parsing.rs`, `tests/{parser_tests,export_tests,google_groups_tests}.rs`, `tests/fixtures`, M model/store/builder memory behavior; S `docs/table.md`, `crates/silvestris/tests/{table_view,scroll_view,selectable_text}.rs` and diagnostics feature.

**Instructions:**

1. Build deterministic generated fixtures with 10k, 100k and 1m small messages, plus 10/50 GB archives, few giant messages, many tiny messages, long headers, labels, attachments and threads. Vary archive-byte size independently from message count. Use nonpersonal synthetic test data, exact expected counts and content hashes.
2. Run release builds on a representative 4–8 GB RAM, four-core or weaker PC with integrated graphics and SATA SSD; include HDD-like slower I/O if available. Record OS, RAM, storage, CPU, dataset, cold/warm cache and build hash. Windows measure private bytes plus working set; Linux measure RSS/PSS and swap where available. Report peak and steady state, not just a single screenshot of Task Manager. Measure whole process tree if applicable.
3. Adopt initial acceptance targets, explicitly engineering budgets rather than verified existing performance:

   | Metric | Target |
   |---|---|
   | Empty window idle | ≤150 MiB private/anonymous memory above platform-specific shared libraries where measurable |
   | Browsing 100k and 1m indexed messages | ≤300 MiB total private memory; growth from 100k to 1m ≤50 MiB |
   | Indexing/search/thread/export working memory | ≤400 MiB private peak for normal and large-message fixtures, no swap thrash on test machine |
   | Cached metadata pages | ≤4 MiB retained row DTOs; no all-row copy |
   | Retained decoded preview cache | ≤16 MiB including accounted active handles |
   | Warm reopen to first page | ≤2 s on SSD for 1m-message indexed archive |
   | Cached selection to display | p95 ≤100 ms |
   | Normal uncached small message selection | p95 ≤250 ms on SSD |
   | UI responsiveness during jobs | input acknowledged ≤100 ms p95; no UI-thread disk/decode stalls |
   | Scroll | target 60 Hz, p95 frame ≤33 ms on low-end target; no growth proportional to archive size |
   | Cancel | visible response ≤100 ms; ordinary worker acknowledgment ≤1 s, long I/O documented |

   If GPUI/platform baseline itself exceeds a memory ceiling, report measured breakdown and revise only with explicit evidence and approval. Do not simply raise all budgets. Cold scan and full-text search are disk/CPU-bound; report throughput against the upstream CLI on same fixture rather than inventing a universal duration. Require no major unexplained throughput regression.
4. Profile index build/reopen, page retrieval, sort, huge select-all, rapid message switching, scrolling, body search, full-text search, thread mode, export and attachment decode. Instrument live page count, preview bytes, pending requests, worker count, DB cache size and render calls. Verify repeated open/close returns near baseline after allocator warmup; inspect actual live allocations if RSS remains cached.
5. Compare results with M CLI for normal fixtures. Hash source before/after every destructive-looking workflow (open, rebuild, search, merge, export, cancel). Test malformed mail, stale index, cache corruption, removed volume, permission failure, source modification during jobs and limits on oversized content.
6. Fix measured hotspots at the owning layer: archive memory in backend, generic table cost in Silvestris, view-specific formatting in viewer. Require before/after profile, reproducible test and no unrelated refactor. Do not replace an efficient streaming parser merely because the GUI is slow.

**Deliverables:** Reproducible benchmark harness, profiling report with actual numbers and budgets, passing regression fixtures, completed memory fixes.

**Avoidables:** Claiming virtual scrolling proves constant memory; benchmarking debug builds; only benchmarking small archives; ignoring OS page cache vs process allocations; accepting a visually smooth UI while memory leaks.

**Regression traps:** Warm cache hides cold indexing peak; concurrent search/preview/export multiplies budgets; canceled jobs retain page/preview references; paging creates massive disk query overhead; enormous attachment temporarily allocates before a limit is checked.

### Task 14 — Package Windows/Linux builds and close parity gaps

**Grounding:** S workspace GPUI pins, feature probes and existing platform/file-panel tests; M `.github/workflows/{ci,release}.yml`, `Cargo.toml`, `README.md`; HIG-09 install, user input and accessibility guidance.

**Instructions:**

1. Build Windows x64 portable/installer and Linux x86_64 portable package (AppImage where compatible with Silvestris/GPUI). Test Linux X11 and Wayland, Windows high-DPI, 100–200% scale, focus, keyboard accelerators, native filesystem paths, Unicode and read-only removable volumes. Document GPU/system requirements rather than claiming all PCs support GPUI.
2. Run clean-machine tests without installed Python, Node, browser runtime, terminal CLI or an email client. Verify startup with no network and open via file association/drop. Keep distribution self-contained except documented OS graphics/system dependencies. Supply notices for upstream MIT and bundled assets/fonts.
3. Check real UI against HIG-09: sensible toolbar icons/labels, standard dialogs, disabled commands when no message, focus rings/selection, readable effective font sizes, no clipped text, consistent pane dividers, keyboard route to every command. Test light/dark themes provided by S; do not introduce private theme overrides to cover toolkit defects.
4. Review parity checklist against latest pinned M source. Every archive-facing capability must have a working GUI route or a clearly documented limitation with fallback. Do not mark shell completion/manpage generation as missing user-facing archive features. Extra Electron/WinUI capabilities (PST/EML import, PDF/printing, OS share) are not release requirements absent explicit scope change.
5. Release only when Task 13's memory/correctness gate passes. Publish reproducible build instructions, release artifacts, known limitations (including preview vs full export), benchmark results and source revisions.

**Deliverables:** Windows/Linux builds, release checklist, user guide, benchmark report, license notices and signed-off feature matrix.

**Avoidables:** Shipping an unbounded prototype as a production large-mailbox viewer, Electron/WebView fallback, mandatory internet activation, surprise file associations, scope creep into live mail clients.

**Regression traps:** Local development builds rely on uncommitted S/M checkouts; packaging enables default features again; platform path validation differs; GUI runs only with source directory writable; release strips needed fonts.

## Final acceptance checklist

- A user can open a very large existing MBOX archive in place and reopen it using a validated persistent index.
- They can navigate every message by table, keyboard, label, search, sort or thread without importing anything.
- All sender/recipient information present in the message is inspectable, including full/raw headers, decoded content and attachment details.
- They can search the archive using the upstream query language, search within results and find within a message.
- They can export individual, selected, marked, filtered or all messages as EML, CSV, TXT, HTML, MBOX or Maildir, and extract attachments, with options matching M.
- Merge, archive statistics, reindex, preferences, layouts and help work. Marks/bookmarks and selection survive sorting/filtering according to explicit semantics.
- Source data is unchanged, normal preview is entirely local, and all failures/cancellation are reported accurately.
- No all-message metadata or raw archive vector exists in the desktop hot path. Worker queues, caches, decoding and rendering stay bounded; million-message memory and responsiveness targets have measured evidence.
- Windows and Linux release builds use Silvestris for generic controls and mboxShell as the parsing/search/export foundation. Both upstream default terminal behavior and existing Silvestris consumers remain functional.

The first usable milestone is Tasks 1–8 on ordinary and large archives; the first public release requires the remaining parity, throughput and packaging gates. Do not defer the disk-backed index or bounded decoding until after public release: those are architectural requirements of this viewer.

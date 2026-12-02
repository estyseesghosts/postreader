# Known limitations

These are deliberate bounds, not defects. Every one is visible in the UI where
it affects the answer.

## Preview and decoding

- A preview reads at most 8 MiB of the message and retains at most 4 MiB of
  decoded text. Larger messages show a truncated excerpt with a Load More
  action and an explicit truncation status.
- When the raw input is truncated before a later MIME part, the attachment
  list is marked incomplete. The missing part is still reachable through raw
  source or EML export, which copy the full message.
- Image preview is limited to PNG, JPEG, GIF and WebP under a dimension and
  byte ceiling. Active content (SVG, HTML) is never rendered.
- Mail HTML is never executed in the process. Sanitized HTML export is a
  separate, explicit action; raw HTML export carries a warning.
- HTML-only mail is converted to readable text with a bounded input and output
  budget. Exceptionally large or deeply nested markup may be cut at the budget
  or fail visibly; Raw Source, Headers and original-format export remain
  available. The conversion never loads remote images or follows links.

## Search

- Search executes over bounded batches. A query that needs message bodies
  decodes each candidate without filling the preview cache.
- If a body cannot be read or decoded within its budget, the result is marked
  incomplete instead of reporting a complete no-match. Such a message can
  still match a positive term found in the text that was decoded.
- Body and bare-word searches match the readable decoded text, not raw HTML.
  A message whose HTML cannot be converted within the budget is unknown
  evidence, never a definite negative.
- Metadata searches run after a short typing pause; body and bare-word
  searches wait for Enter or Search. A pending hint distinguishes the two.
- No permanent full-text index is built. Full-text search is disk-bound and
  reports throughput accordingly.

## Threads

- Thread construction uses the upstream JWZ semantics (references,
  `In-Reply-To`, Message-ID, explicit conversation ids). Archives whose thread
  graph exceeds the worker budget remain in flat mode with a warning rather
  than exhausting memory.

## Export

- Oversized messages that cannot be converted to HTML/TXT safely fail
  individually with a report; raw and EML export remain lossless.
- CSV is UTF-8 with a BOM for spreadsheet compatibility, as upstream.
- Export never modifies or overwrites a source archive.

## Platform

- GPUI requires a working graphics stack. Windows needs its system graphics
  libraries; Linux needs X11 or Wayland with GPU drivers capable of running
  GPUI. This is not a software-rendered toolkit.

# Implementation and acceptance map

The original requirements are in `OpenCode-PDF-Organizer.md`; the application name
is **ScanPilot**. All automated checks use synthetic documents and isolated
directories. No development test processes the user's real scan inbox/archive.

| Requirement area | Implementation | Verification |
|---|---|---|
| Portable configuration, atomic save, schema validation | `config.rs`, executable-relative `main.rs` | TOML roundtrip, corrupt config preserved, invalid/resource-bound options rejected |
| Stable IDs, restart state, operation journal | `model.rs`, `store.rs`, `filing.rs` | SQLite reopen, stage reuse, finalized/ambiguous recovery, no-clobber undo |
| Existing/new inbox PDFs, settling, reconciliation, pause | `engine.rs`, native `notify` watcher | Incomplete arrivals, duplicate events, same-second changes, external rename, restart tests |
| PDF admission and fresh OCR | `pdf.rs`, `resources/pdf_worker.py` | Real bundled Tesseract OCR ignores faulty old invisible layer |
| Aggressive correction and page/line coverage | `llm.rs`, `correction.rs`, correction prompt | Numeric changes and harmless ID reordering accepted; unknown/duplicate/missing data rejected; complete fresh-OCR fallback continues processing without PDF rewrite |
| Optional image evidence | Ollama `/api/show`, `/api/chat` images | Mocked vision capability and page-3/page-7 geometry/ID preservation |
| Authoritative embedded text replacement | Conservative PyMuPDF scan-only backend | Real rewritten extraction and rendered-image equality; unsupported/signed/rotated PDFs retained |
| Metadata, dates, alternatives, long documents | Typed Ollama schemas and editable prompts | Mocked JSON, unavailable facts/date validation, full multi-batch aggregation |
| Deterministic Windows naming | `naming.rs` | German Unicode, surrogate length, dates, reserved devices, traversal, suffix collisions, empty template fields |
| Directory-only classification | `index.rs`, `llm.rs` | Exclusions, bounded lexical retrieval, duplicate leaf paths, unsafe/new paths, Windows junction tests |
| Optional local embeddings | `embedding.rs`, `/api/embed` | Path-only requests, cosine ranking, cache reuse, renamed-path/model/server invalidation |
| Explicit individual/batch filing | Engine commands, UI operation preview | Per-document no-overwrite transactions, verified copy/finalization, source-change rejection, actual C:-to-D: move and undo |
| New folder approval and undo | Index validation, `mkdir` journal | Explicit approval, only app-created empty directories removable, nonempty directory retained |
| Duplicate detection and manual recycling | SHA-256 handled-file index and optional archive hash scan | Stale/surviving duplicate validation; no automatic deletion; actual Recycle Bin deletion not exercised |
| Undo and alternate recovery path | History, `Undo`, `UndoTo` | Reopen database, occupied original path, explicit alternate path with no overwrite |
| Non-destructive test and draft comparison | GUI test view, `TestWithConfig`, `--test-pdf` | Saved config/index restored on failure/success; source bytes unchanged; no file mutations |
| Resizable three-pane desktop and preview | `ui.rs`, independent preview worker | UI selection tests, real native rendering capture, resize/maximize/portable state smoke |
| Tray, single instance, autostart | `platform.rs`, Windows mutex, bounded localhost IPC, HKCU Run | Real first/second instance and IPC tests; native menu click paths still require hands-on verification |
| Native notifications | WinRT toast, HKCU identity/protocol | Actual delivery and Notification Center history verified; diagnostic removes only its own notification |
| Logo and portable packaging | Original SVG/PNG/ICO, resource icon, PowerShell scripts | Embedded icon and actual window rendering checked; deployment/ZIP result recorded in ledger |
| Persistent summaries and document chat | Native document windows, SQLite schema 2, local Ollama | Missing-PDF tests, actual local-model Q&A, three real native HWNDs, restart history and interrupted-turn recovery |
| Copyable recognized values | `values.rs`, saved document profiles and multiline context submenu | URLs, email, German Unicode/multiline addresses, codes/IBAN, phone deduplication and exact clipboard payload tests |

## Deliberate safe boundaries

- Embedded text rewriting supports unsigned, unrotated, image-only scan PDFs with
  optional invisible OCR. Vector/digital text, forms, annotations, attachments,
  active content, unsupported metadata/features and signatures cause a clear error.
  Original bytes remain intact when validation fails. No silent rasterization.
- LLM text, including numbers, is not guaranteed accurate. Image evidence does not
  change that limitation; the visible scan remains authoritative.
- Unverified correction is never silently accepted. A persisted amber warning
  identifies fresh-OCR fallback pages. Optional text-layer replacement is skipped
  when any page uses correction fallback, while analysis and approved filing proceed.
- Directory indexes are refreshed with bounded-root rebuilds on configuration,
  manual request and the configured interval, not a fully incremental archive
  database. Archive files are never used for classification.
- Verified copy/no-clobber finalization is used on both same-volume and
  cross-volume moves. This trades an extra local copy for one consistent recovery
  strategy. The destination filesystem must support hard-link finalization
  (normally NTFS); failure retains the source and reports an error.
- Ambiguous crash-recovery situations deliberately retain files for manual review.
  Empty directories created immediately before a crash can remain unjournaled;
  they are never guessed to be app-owned and deleted.
- Exit cancels subprocesses and stage work; an active blocking Ollama HTTP call can
  take up to its configured timeout to unwind. The GUI waits for safe completion.
- Interactive tray clicks, actual Recycle Bin deletion, native toast clicking from
  Notification Center after a cold restart have not all been hands-on tested.
  Physical cross-volume movement and undo were verified with an isolated fixture.
  The underlying command, hash/recovery and IPC
  paths are tested; these are remaining platform validation items, not claims.
- Bundled third-party DLL source/notice obligations must be reviewed before public
  binary redistribution. The private local deployment is not a public release.

See `IMPLEMENTATION.md` for exact commands, counts and delivery status.

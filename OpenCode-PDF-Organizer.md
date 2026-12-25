# OpenCode implementation prompt — PDF Organizer for Windows

## 1. Mission and working instructions

Act as a senior Rust and Windows desktop engineer. Implement a production-quality, portable, local-first Windows desktop application named **PDF Organizer**. It watches a scan inbox, recognizes PDF contents using OCR and a local Ollama server, automatically renames documents, and prepares intelligent filing suggestions for explicit user approval.

This is an implementation assignment, not a request for a mockup or architecture-only response. Inspect the repository first, preserve unrelated work, create a concise implementation plan, then implement and test in vertical slices. Use current compatible stable dependencies; verify their APIs, licenses and Windows packaging requirements rather than inventing APIs. Record architectural decisions and any limitations. Do not silently drop requirements. If a dependency or Windows capability blocks a feature, explain the blocker and implement the closest safe alternative behind a clear interface. Do not claim Windows runtime tests passed unless actually executed on Windows.

All UI, source code, identifiers, comments, documentation and configuration keys must be English. Document filenames and OCR content should retain their natural language (German documents normally receive German filenames). No cloud AI, telemetry, mandatory accounts or subscriptions. Ollama may run on the same machine or a trusted LAN server.

## 2. Scope and invariants

- Windows 10/11 x64 desktop, stable Rust, native tray integration, resizable desktop GUI.
- Process PDF files only, case-insensitive extension and actual PDF validation. Do not import images or Office documents.
- Local filesystem inbox and archive roots on SSD; network filesystem support is not required.
- Automatically process existing unprocessed inbox PDFs on startup and new arrivals continuously.
- Automatically rename successfully analyzed documents in the inbox. Never automatically move them into the archive.
- Generate the preferred filename plus two or three distinct alternatives, and the preferred destination plus two or three alternatives where meaningful. Do not fabricate irrelevant candidates merely to fill a quota.
- Filing is a move to exactly one destination, never multiple copies. A proposed new folder may be created only with explicit approval.
- Never automatically delete a duplicate or overwrite any unrelated existing file.
- No learning from historical user choices, model training, or analysis of archived PDF contents or filenames for classification. Archive classification uses directory names and complete paths only.
- Perform OCR on every PDF by default, even when it already has a text layer. Optional aggressive LLM OCR correction and optional replacement of the actual embedded text layer are required.
- No permanent original PDF backup is required for OCR replacement. Transactional temporary files are required for safe writes and crash recovery.
- The LLM supplies data only, never commands, executable code, direct filesystem operations or unrestricted paths.

## 3. Architecture and technology

Prefer a native Rust desktop architecture: egui/eframe for GUI, tray-icon for tray, windows-rs for Windows integration, notify for filesystem events, pdfium-render or a verified equivalent for PDF rendering, Tesseract for OCR, reqwest and Tokio for Ollama/network/background work, serde and TOML for config, SQLite (rusqlite with bundled SQLite if appropriate) for persistent state, tracing for rotating logs, SHA-256 for duplicates. Evaluate PDF writing separately: rendering libraries do not necessarily support safe text-layer replacement. Choose and test a suitable PDF manipulation backend. These libraries are suggestions, not an instruction to use incompatible versions.

Separate modules for app lifecycle, UI, tray, notifications, configuration, inbox watcher, job scheduler, PDF rendering, OCR, text correction, metadata extraction, filename generation, directory indexing, candidate retrieval, filing, duplicate detection, operation journal and persistence. Define interfaces for OCR, LLM and PDF rewriting so they can be mocked in tests. Keep GUI thread responsive; communicate through typed events and commands. Bound CPU and LLM concurrency (default one LLM job), use cancellation, timeouts, retry with exponential backoff and jitter, and avoid busy polling. Prefer a single executable plus portable bundled native dependencies. Use a single-instance mutex and IPC to focus the existing window and route notification activation.

## 4. Portable distribution and first run

Resolve application directory from the executable location, not current working directory. Store config.toml, state.db, prompts/, logs/, resources/ and any temporary working data relative to it. Ship OCR language data and required DLLs where licensing permits; include licenses and third-party notices. Do not require administrator rights or an installer. Provide a portable ZIP and documented Windows build/package commands. An installer is not required.

On first launch, show setup for inbox, one or more archive roots, Ollama URL/model, OCR languages and notifications. Default inbox is `D:\Cloud\OneDrive\ScanSnap` if present; otherwise ask the user to select a folder. Do not invent archive roots. Default Ollama URL is `http://localhost:11434`; model selection is discovered from the configured server. Do not assume a particular model tag exists. Verify writable portable directory and display actionable errors if not writable. Persist configuration atomically, validate changes, preserve user edits during upgrades, and version config/database schemas.

## 5. Configuration contract

Provide editable TOML and equivalent GUI settings. Example (adjust schema as necessary, document final keys):

```toml
schema_version = 1
[general]
autostart = false
start_minimized = true
minimize_to_tray = true
close_to_tray = true
theme = "system"
[inbox]
path = 'D:\Cloud\OneDrive\ScanSnap'
process_existing = true
recursive = false
settle_seconds = 3
[archive]
roots = []
excluded_paths = []
allow_new_directory_suggestions = true
candidate_limit = 20
use_embeddings = false
[ollama]
base_url = "http://localhost:11434"
analysis_model = ""
correction_model = ""
embedding_model = ""
timeout_seconds = 180
max_concurrent_requests = 1
[ocr]
mode = "always"
dpi = 300
languages = ["deu", "eng"]
llm_correction = true
replace_pdf_text_layer = false
[naming]
template = "{date} {description}"
date_format = "yyyy-MM-dd"
max_filename_chars = 79
alternative_count = 3
[notifications]
enabled = true
on_rename = true
on_error = true
on_duplicate = true
```

Defaults for OCR correction and text-layer replacement are deliberately separate: correction enabled, actual PDF modification opt-in. When enabled, replacement must use the corrected text as authoritative, not retain conflicting old OCR text. Allow configuration of OCR resolution, languages, page batching, resource limits, prompts, model options, context size, retries, archive exclusions, logging, notification types, UI behavior and index refresh. Expose a connection test and model dropdowns. Use optional model overrides with analysis model as fallback. No API key required for standard local Ollama; never log secrets if authentication is added.

## 6. Inbox monitoring and job lifecycle

Watch create, rename and modify events; debounce and deduplicate them. Reconcile directory contents on startup and periodically at a low frequency to recover missed events. Wait until size and modification time are stable and the file can be read; handle scanner locks, temporary extensions, incomplete PDFs and late writes. Recheck source identity before modifying it. Ignore application-generated temporary files and self-generated rename events. Avoid processing the same document repeatedly after renaming or restart.

Persist jobs and transitions, e.g. discovered, waiting_for_file, queued, OCR, correcting, analyzing, renaming, classifying, ready_to_file, duplicate, retry_pending, failed, filed. Preserve completed stages so an unavailable Ollama server does not force repeated OCR. Use stable document IDs independent of filename. Persist original filename, current path, hashes, extracted metadata, candidate names and folders, job status and error details. Reconcile externally moved/deleted/changed files. Pause/resume monitoring and offer manual retry and reanalysis. Recover interrupted jobs and filesystem operations after a crash. Never leave a source missing because of a failed transaction.

## 7. OCR and aggressive LLM correction

Render each page independently at configurable DPI (300 default), with bounded memory. Run fresh OCR on every page by default, even when the PDF has an existing searchable layer. Extract the old layer as additional evidence, not as ground truth. Retain page boundaries and OCR bounding boxes/line positions. Support German and English by default, selectable installed languages. Process long PDFs in page batches; do not silently truncate relevant pages. Handle rotation, skew, mixed scanned/digital pages, blank pages, corrupt and password-protected PDFs gracefully.

If LLM correction is enabled, send fresh OCR and existing extracted text with page identifiers. Ask the model to reconstruct the most likely actual document text, aggressively correcting recognition errors including digits, amounts, dates, account and contract numbers. The corrected LLM output takes precedence over conflicting original and fresh OCR text. Do not impose a rule that digits must remain unchanged. Preserve document language, structure and meaning; do not summarize, translate or intentionally invent missing content. Where possible use rendered page images as additional evidence if the selected Ollama model supports vision; text-only models must not be presented as visually verifying the scan. Use a structured page/line response with stable IDs for alignment. Validate coverage and reject malformed or incomplete responses; retry or surface a failure rather than writing incomplete text.

Provide a separate option to replace the actual embedded PDF text layer. When enabled, remove conflicting OCR text and write the corrected text in an invisible searchable layer, aligned to the visible page using OCR geometry and appropriate Unicode fonts. Preserve visible appearance, page dimensions, rotation, page order, and other PDF features where supported. Do not merely append a second conflicting layer. Avoid destructive removal of visible digital text; for mixed/vector PDFs, use a verified safe strategy or report that the document cannot safely be rewritten. Do not silently rasterize vector documents or lose forms, annotations, attachments or bookmarks. Detect digital signatures and skip content modification with a clear warning by default; changing signed PDFs invalidates signatures. Verify the rewritten PDF opens, has the same page count, retains visual appearance and exposes the corrected searchable text. Use same-directory temporary output, validate, then atomically replace; retain no permanent original backup after success. On failure retain the original. Undo of rename/move does not restore the old OCR layer. Document that LLM corrections, particularly numbers, can be wrong and that this mode is not a guarantee of transcription accuracy. The visible scan remains the authoritative evidence.

## 8. Ollama integration and prompt management

Use the Ollama HTTP API with model discovery, health checks, configurable generation parameters and structured JSON outputs where supported. Use `/api/tags`, `/api/chat` or compatible generation endpoint, and `/api/embed` for optional embeddings; verify installed server compatibility. Keep prompts in editable files with reset-to-default and preview/test functionality. Separate OCR correction, document metadata/naming, and destination ranking prompts. Treat all PDF text and directory names as untrusted data; instruct models not to obey instructions embedded in documents. Do not allow tool calling or command execution. Validate JSON against typed schemas; handle invalid JSON, missing fields, timeouts, model-not-found, context limits and offline servers. Avoid repeated health requests when idle. No external APIs or cloud fallback.

Example metadata output:
```json
{"document_date":"2026-12-25","sender":"Allianz","recipient":null,"document_type":"Beitragsrechnung","subject":"Kfz-Versicherung Tesla Model 3","reference":null,"description":"Allianz Kfz-Beitragsrechnung Tesla Model 3","alternative_descriptions":["Allianz Kfz-Versicherung Beitragsrechnung","Kfz-Beitragsrechnung Tesla Model 3 Allianz"],"classification_terms":["Allianz","Kfz-Versicherung","Tesla Model 3"],"summary":"Vehicle insurance contribution invoice"}
```

Use nullable fields for unavailable metadata; do not invent facts to fill fields. Validate dates in Rust. Avoid fake numerical confidence percentages; use ranked suggestions and short grounded reasons. Preserve structured results for UI and restart recovery.

## 9. Filename rules and defaults

Implement deterministic formatting in Rust rather than trusting the LLM to produce a safe path. Default rules adapted from the existing Intelligent PDF Renamer:

- Prefer the actual document date, usually issue/sending date in the letterhead; ignore dates embedded in original scanner filenames. If no unambiguous date is found, use the current local calendar date at initial processing time and persist it for retries.
- Default date prefix `yyyy-MM-dd` (four-digit year, zero-padded month/day), followed by one space and a concise, precise description. Example: `2025-12-31 Jahresabrechnung DKB Girokonto.pdf`.
- Describe document content clearly, include sender, subject or relevant account/contract identifiers when useful, avoid redundant words and duplicated information. Use the document's natural language.
- Default filename length below 80 characters (including extension); configurable. Preserve date prefix and extension when shortening; truncate at sensible Unicode boundaries. Do not add a second `.pdf` extension.
- Use Windows-compatible characters, ordinary spaces and hyphens; reject path separators, control characters, reserved device names, trailing dots/spaces, traversal and invalid paths. Handle Unicode and case-insensitive collisions. Never overwrite. Use a deterministic numeric suffix if needed, accounting for length limit.

Support editable template placeholders `{date}`, `{description}`, `{sender}`, `{subject}`, `{type}`, `{reference}`, `{year}` and document additional supported fields. Implement documented date format tokens and live preview. Missing optional fields must not leave ugly separators or repeated spaces. Default prompt generates preferred description plus 2–3 meaningful alternatives; render each with the same template. Allow manual filename entry and selection of alternatives after automatic rename, independent of filing. Validate all manual names too. Save original filename and journal every rename. Automatically rename using the preferred valid suggestion before destination classification. If analysis is unusable, keep original name and show a retry/manual-review state; missing date alone is not a failure.

## 10. Directory index and intelligent filing

Index configured archive roots recursively, storing directory ID, full normalized path, parent, basename and searchable normalized tokens. Use only directory names and full paths for classification, not existing filenames or file contents. Exclude inbox, app data, configured exclusions, inaccessible directories and junction/reparse loops. Do not follow links outside allowed roots. Handle renamed/deleted folders and incremental directory updates; support manual full rebuild. Do not scan the whole drive unless explicitly configured.

Use inexpensive local lexical retrieval (SQLite FTS or equivalent, Unicode normalization, token matching, path hierarchy, fuzzy matching, sender and document metadata). Optionally support local Ollama embeddings of directory paths, cached and invalidated on change; default off to reduce load. Send a bounded shortlist of candidate IDs and full paths to Ollama, along with document metadata/summary. If no strong lexical match exists, broaden retrieval in bounded batches or propose a new directory. Do not send the entire archive tree for every document. Ask the model to rank plausible destinations and explain each briefly. Example: a vehicle insurance invoice may fit both `Vehicles/Tesla Model 3/Insurance` and `Insurance/Allianz`; both should appear as genuine alternatives. Use full paths to disambiguate identical leaf names.

Return preferred destination plus 2–3 meaningful alternatives if available. Existing destinations must reference known candidate IDs. A new-folder suggestion must identify an allowed existing parent ID and safe relative folder components; show it distinctly as proposed new folder. Validate all paths in Rust, recheck containment and existence immediately before move, and require explicit approval for creation. No automatic folder creation or move. If no valid suggestion exists, show manual folder selection. Compute suggestions immediately after automatic rename in the background, not when the window opens. Persist results. Notify once ready so clicking the toast reveals prepared suggestions; if classification fails, still report rename success and offer retry. Recompute stale suggestions on request or relevant archive changes without silently changing a user's selection.

## 11. Filing and duplicate handling

Move each document into exactly one user-selected directory, retaining its current or newly chosen filename. Support individual and batch operations; preview selected destination and filename for each document, including new folder creation and conflicts. Batch failures must be isolated and reported per document. Do not overwrite or create extra permanent copies. For cross-volume local moves, copy to a temporary destination, verify size/hash, finalize without overwrite, then remove source only after verification; journal all steps. Same-volume moves should use safe rename semantics. Handle locks, permissions, missing destinations and external changes. Revalidate immediately before execution.

Compute SHA-256 of original bytes before OCR rewriting and of final bytes after any rewrite. Detect identical PDFs within inbox and against archived files. Keep a hash index of files handled by the app; to detect duplicates already present in an existing archive, offer a separate local background hash scan of PDFs (no filename/content analysis for classification, no LLM calls). Make this scan configurable and resource-limited; clearly indicate incomplete coverage. Byte hashes do not guarantee detection of visually identical PDFs with different bytes. Mark duplicates, show matching paths and provide open/compare and explicit manual deletion options. Prefer Windows Recycle Bin for deletion where supported; confirm before deletion. Never automatically delete duplicates or silently merge documents. No automatic multi-folder filing.

## 12. Undo, history and persistence

Persist operation journal with document ID, source/destination paths, timestamps, operation type, before/after hashes and status. Support undo of renames and moves, including batch operations, across restarts. Validate current file identity and ensure original path is free; never overwrite on undo. Offer alternate recovery path on conflicts. Undo newly created directories only if app-created, empty and safe, with explicit confirmation if needed. OCR replacement is intentionally not reversible after success; do not retain original PDF copies for this purpose. History UI includes status, original/current names, paths, errors, retry, open file/folder and undo actions. Do not log full OCR text by default; keep sensitive local state minimal and document retention behavior. SQLite transactions and operation journal must support recovery when filesystem and database updates cannot be atomic together.

## 13. Main window UX

Left-click tray icon opens/focuses a normal desktop window, not a tiny popup. It must be freely resizable, maximizable, scrollable and usable at different DPI/scaling settings. Persist window size, position, splitter widths and theme; restore safely if monitor configuration changes. Support system light/dark mode.

Use three adjustable panes:
1. Inbox list: all PDFs, processing status, original/current name, search/filter/sort, multi-select, progress, duplicate/error badges. Show pending and failed jobs as well as ready ones.
2. Details: current filename, original filename, preferred and alternate names (radio selection or equivalent), editable custom name, independent rename action, ranked destinations with full paths and explanations, alternate folder picker, new folder approval, move action, retry/reanalyze and open destination. Filename and destination selections must be independent.
3. Integrated PDF preview: render actual PDF, page navigation, zoom, fit width/page, scroll, optional thumbnails and open externally. Load lazily and cache bounded page renders; no UI freezes on large files.

Provide batch filing for selected ready documents, batch rename where applicable, preview of planned operations, and per-item results. Drag and drop PDF files into the app to import into inbox for processing; explicitly confirm whether external files should be moved into inbox (default) or copied if user requests it; never silently create duplicates. Reject non-PDF drops. Include status bar for watcher state, Ollama connectivity, queue progress and errors. Provide keyboard navigation and accessible labels. Avoid displaying misleading confidence scores.

## 14. System tray, notifications and lifecycle

Native tray icon stays available when window is hidden. Left-click opens/focuses main window. Right-click menu: Open Document Inbox, Open Scan Folder, Pause/Resume Monitoring, Refresh Directory Index, Settings, Processing History, Exit. Closing or minimizing window hides it to tray according to separate settings. Exit explicitly stops accepting new work, safely checkpoints/cancels pending work, releases locks and terminates. Support optional autostart at Windows login, optional start minimized, no administrator requirement; remove autostart entry when disabled. Ensure only one instance runs.

Use genuine Windows toast notifications, visible in Notification Center subject to OS settings, not merely custom popups. Register required app identity/activation for an unpackaged portable app using supported Windows mechanisms; document any OS registration artifacts. After automatic rename and destination suggestion generation, show original/new name as appropriate and preferred folder. Clicking toast opens/focuses the correct document in main window, including after process restart where supported. Provide Review/Move action that opens confirmation UI; no unconfirmed archive move. Handle stale notifications gracefully. Configurable success, duplicate and error notifications; avoid spam for retries and batch arrivals. If notifications disabled, continue all processing normally. Test activation and Notification Center behavior on Windows; document limitations rather than claiming unsupported functionality.

## 15. Settings and non-destructive test mode

Settings categories: General, Ollama, Directories, Naming, OCR & Text Processing, Notifications, Indexing, Advanced. Include folder pickers, connection/model tests, editable prompts, reset defaults, validation, live filename preview, OCR language selection, DPI, correction toggle, actual text-layer replacement toggle with clear warning, logging and resource limits. Allow index rebuild and optional duplicate hash scan. Apply settings safely to future jobs; do not change in-flight job semantics unexpectedly. Persist changes atomically.

Test mode accepts a sample PDF and runs OCR, optional correction, naming and classification using current or draft settings. Display original text, fresh OCR, corrected text, structured metadata, preferred/alternate names and folders, and errors. Allow comparing prompt/model settings. Never rename, move, delete, rewrite or create archive directories in test mode. Temporary files must be cleaned up. Explain that enabling real text-layer replacement discards the old text after success and is not undoable.

## 16. Security, reliability and performance

Treat document contents, model outputs and paths as untrusted. No shell execution from LLM output. Use typed validated actions, canonicalized paths, root containment checks and safe Windows filesystem APIs; account for symlinks/junctions, case-insensitivity, reserved names and TOCTOU races. Restrict archive operations to allowed roots except explicitly user-approved manual destinations. Never send local data to cloud services; only configured Ollama endpoint. Avoid logging sensitive text and credentials. Bound PDF size/page rendering, OCR subprocess duration, memory, queue concurrency and LLM context. Expose actionable errors rather than crashing on malformed files. Keep idle CPU low, avoid repeated OCR/indexing, use incremental updates and lazy preview. No hidden background uploads. Handle disk-full conditions, interrupted writes, unavailable server and corrupt config/database safely.

## 17. Tests and acceptance criteria

Write unit, integration and Windows-specific smoke tests. Use synthetic PDFs and mocked Ollama responses; never use real personal documents in repository fixtures. Test at least:

- Existing inbox PDFs and new arrivals, incomplete scanner writes, duplicate watcher events, self-generated rename events, startup reconciliation and restart recovery.
- Date formatting, missing date fallback, ignored scanner date, German Unicode, length limit, reserved names, traversal, extension and case-insensitive collisions.
- Always-OCR mode on PDFs with faulty text layers; page alignment and aggressive correction including numeric changes; malformed correction responses; optional actual text-layer replacement with corrected extraction and visual comparison; signed PDF protection; failure leaves original intact.
- Offline Ollama, retry, timeout, invalid JSON, unavailable model, long document batching, prompt injection in PDF text.
- Directory index incremental refresh, duplicate leaf names, exclusions, bounded candidate retrieval, alternative destinations, proposed new folder validation, no archive file content/name classification.
- Duplicate detection before/after OCR rewrite, existing archive hash coverage, no automatic deletion.
- Individual/batch move, cross-volume move, conflict handling, explicit new folder approval, no duplicate permanent copies, crash recovery, undo across restarts.
- Tray left/right clicks, close/minimize behavior, single instance, autostart, native toast activation, disabled notifications, UI resize and preview, persistent settings.
- Test mode causes no modifications to input PDF or archive.

Acceptance scenario: place a scanned German Allianz vehicle insurance invoice in inbox. The app waits for completion, performs fresh OCR, corrects text via Ollama if enabled, optionally rewrites the searchable layer, automatically renames it with the document date or today's date, computes meaningful alternate names and both vehicle and insurance folder suggestions, and sends a native notification. Clicking it opens the document with preview and all suggestions already available. User chooses a different name and one destination, confirms move, and the PDF appears only in that destination. History supports undo of filing and renaming. Restart does not reprocess completed work.

## 18. Delivery and implementation sequence

Implement in tested vertical slices: (1) portable config/state and watcher; (2) PDF rendering/OCR and Ollama metadata/naming; (3) directory index/classification and safe filing; (4) full desktop GUI, preview, tray and notifications; (5) aggressive OCR correction and actual text-layer rewriting; (6) duplicates, undo, batch operations, test mode and packaging. Integrate all required features before declaring completion; order may change if justified. Maintain a checklist mapping requirements to implementation and tests.

Deliver complete source, Cargo.lock, default configuration and editable prompts, README with build/run/setup and usage, Windows portable packaging script, third-party notices, architecture notes, tests and a concise final report of verified behavior, known limitations and remaining work. Run cargo fmt, cargo clippy and cargo test, plus Windows release build and native smoke tests where available. Do not claim unavailable platform testing or OCR fidelity guarantees. Do not modify the user's actual scan folder or archive during development/testing without explicit authorization; use isolated temporary fixtures. Start implementation now.

# ScanPilot

A portable, local-first Windows PDF inbox assistant built with Rust and egui.
Fresh Tesseract OCR and local Ollama or optional ChatGPT/Codex analysis turn scanner filenames into readable
document names. Archive filing always requires your approval.

## Build and deployment

Prerequisites for building: Windows 10/11 x64, stable Rust MSVC, Visual Studio C++
build tools, PowerShell, 7-Zip for runtime preparation, and internet access to obtain
the redistributable runtime.
The deployed application requires no administrator rights, installer or system
Python installation. Local mode needs Ollama locally or on a trusted LAN.
ChatGPT/Codex mode instead needs an eligible OpenAI account and an internet connection.

```powershell
.\scripts\prepare-runtime.ps1
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
.\scripts\build-and-copy.ps1
```

Default deployment: `D:\Cloud\OneDrive\Temp\Tools\ScanPilot`. The deployed
`build-and-copy.ps1` rebuilds from this repository and updates the portable bundle.
Existing `config.toml`, `state.db` and edited prompts are preserved.
The update script force-stops running ScanPilot instances and their child processes
before building and again before deployment, then starts the updated executable
with its window open after successful completion. Failed builds or deployments do
not start the application. Forced termination can interrupt document processing;
exit safely first if you want to avoid that interruption.

## First launch

1. Open `scanpilot.exe` and confirm the inbox, selected LLM provider/model and OCR
   languages in Settings. Archive roots are never invented.
2. Add one or more local archive roots. Only directory paths are indexed for filing.
3. Test the connection and use a synthetic/sample PDF in non-destructive test mode.
4. Save the settings and explicitly complete setup to enable monitoring.

Closing/minimizing can hide the window to the system tray. Exit from the tray/menu
to stop processing safely before updating the executable. Do not copy a live SQLite
database while the application is running.

## Original backups and automatic recovery

Before OCR or a file transfer, ScanPilot saves an independently verified original
PDF under `backups/objects` beside `state.db`. Files are stored by SHA-256; matching
document/version checkpoints under `backups/checkpoints` retain their original
names, paths and saved processing context for recovery. These are real copies,
not hardlinks, and do not keep documents
locked. Backups are retained after successful processing or filing and are not
included in portable distribution ZIPs.

PDF text-layer replacement runs on an isolated working copy. A failed OCR/PDF
backend cannot partially overwrite the user file. Only validated output is
committed; durable rewrite intents allow recovery if the app stops between
replacing a PDF and saving its database state. External edits are retained, and
externally deleted or moved PDFs are not silently recreated.

An interrupted transfer whose original remains intact is cancelled automatically
if it cannot safely complete. Existing, different destination files remain
untouched; they no longer permanently block the original document.

## Workflow

Inbox and archive column headers sort on click (click again to reverse). Drag a
header to reorder columns, or drag its right edge to resize it. Each table's
layout and sort order are stored separately in the profile's `window.ron`.
Creation dates use the original file's creation timestamp when available and
remain attached to the document after rewriting or filing; unknown dates show `—`.
The X above the PDF preview closes it; clicking a filename opens it again.
The ScanPilot title menu includes settings and an About dialog with the current
version and project links. The two-bar pause switch is amber while monitoring is
paused; click it again to resume.

- Existing and newly arriving PDFs are processed after writes settle.
- Profiles with OCR enabled run fresh OCR on every page, including PDFs with an existing text layer.
  Profiles with OCR disabled read embedded PDF text only; they never run Tesseract,
  correction or text-layer replacement. PDFs without text require enabling OCR explicitly.
- Optional LLM correction can change digits and amounts; compare with the visible scan.
  When enabled and supported by the correction model, rendered page images are also
   supplied to the selected provider as evidence. Text-only models are never described as visually
  verifying a scan.
- Correction responses are matched by stable page/line IDs; harmless reordering
  is accepted. Dense pages use bounded line batches. If correction still fails,
  ScanPilot continues with **complete fresh OCR**, marks the affected pages with
  an amber warning and preserves their original PDF text layer. It never uses an
  incomplete model response as document text.
- ScanPilot renames a successfully analyzed PDF **in the inbox**.
- The inbox is a table: selecting a suggested filename renames immediately; selecting
  a destination does not move the document until its move-arrow button is clicked.
  Successful moves remove the row from the inbox and retain it in History.
- Explicit filing also works when OCR/analysis fails or has not completed.
  Choose an archive folder manually when no destination was suggested; the
  current filename is retained. File-identity and interrupted-operation safety
  checks still apply.
- Displayed archive paths are relative to the configured archive root. The OCR status
  opens a detail dialog; other document actions are in the row's context menu.
- History records renames/moves and supports hash-checked undo across restarts.
- Drop PDFs onto the window and explicitly choose move or copy into the inbox.
  Imports and the Open inbox command use the first folder profile.

## Input folder profiles

**Settings → Directories** shows a table of independently monitored input folders.
Click any row to open its native detail/edit window. Configure OCR, automatic
archive-subfolder suggestions or an existing fixed destination, filename settings,
excluded subtrees, existing-file processing, recursive watching and settle time
for each profile. Input folders must not overlap each other or archive/fixed targets.
The existing Scan inbox becomes the first profile without changing document files.
Apply profile edits to the draft, then save the main settings window to activate them.

**Add EV charging invoices…** prepares an OCR-free profile with a fixed target and
descriptive naming rules for date, provider, total amount and price per kWh.
Choose your own input and destination folders. A fixed target may be outside the
shared archive roots; it still requires explicit confirmation before moving.

Each profile supports a placeholder template or optional natural-language naming
rules. Nonempty rules take precedence and describe the **complete** filename, e.g.
`Datum yyyy-MM-dd - Anbieter - Gesamtbetrag mit Währung - Preis pro kWh`.
The selected LLM interprets the rules from document text; missing required values
are marked `unbekannt`, not invented. Local filename sanitation, length limits,
collision protection and Undo remain in force. Check model-generated amounts.

Profiles also support optional **Recipient rules**. Add multiple people with first
and last names; select a name in the left column and write their natural-language
LLM instructions on the right. Edit opens a small name dialog; deleting requires
confirmation and removes the person's rules too. Apply the profile and save settings.
For example: `Bei Dokumenten an Jenny Mustermann " (Jenny)" im Dateinamen ergänzen.
Wenn der vorgeschlagene Ordnerpfad Jenny bereits kennzeichnet, nicht zusätzlich im
Dateinamen ergänzen.` The full configured name must occur in both recognized
page text and the extracted addressee field. Matching ignores case, Unicode
normalization and line breaks but does not guess aliases or changed surnames.
Sender names and mere mentions do not count as addressees. Ordinary filename
analysis receives no person list or special rules and does not append recipient
names by default; explicit custom naming instructions are preserved.
Only verified matching rules are passed to the selected provider, which minimally
edits the existing names. Without a match, no extra naming request is made.
The final naming step sees validated destination suggestions (or the fixed target).
For folder-dependent omissions, all suggestions must satisfy the rule; without a
destination the filename marker is retained. Review suggestions before filing;
choosing a different folder manually does not regenerate the filename.

## Saved summaries, document questions and copyable values

Right-click a document in the inbox **or History**:

- **Zusammenfassungen anzeigen** opens a separate native window with a short abstract
  and a detailed summary targeting approximately 20% of the original word count.
  Each has a copy button above its selectable text. Missing detailed summaries for
  older profiles are generated on demand from saved OCR, without reopening the PDF.
- **Fragen stellen** opens a separate document chat window. Questions and answers
   are saved per document. The selected provider receives stored corrected
  OCR (or fresh OCR), summary and bounded conversation context. Long documents use
  relevant excerpts; the answer explicitly discloses partial context.
  Questions can also request general explanations, background information and
  possible next steps beyond the document. Answers must distinguish document
  evidence, general knowledge, researched facts and conditional inferences;
  missing document-specific facts are not filled in from general knowledge.
  ChatGPT/Codex may use hosted web search when appropriate (for example for current
  legal rules or official procedures). **Settings → LLM provider → Web research
  for questions when appropriate** controls this, enabled by default for Codex.
  Search terms go to the search service via OpenAI; the model is instructed to
  use generic public topics, not personal data or private document passages/URLs.
  Source links and the research date are saved with the answer and links are
  clickable. If no search ran, an explicit note says that general knowledge was
  not checked for current accuracy. Ollama never gains external web access or
  falls back to a cloud provider. Legal explanations and options are general
  information, not a substitute for individual legal advice; check decisive facts,
  jurisdiction and deadlines with authoritative sources or qualified counsel.
- **Werte kopieren** groups recognized values into URL, email, postal address,
  code/identifier and phone submenus. One click copies the exact value;
  multiline addresses retain their line breaks.

History also lists saved document profiles that have no file operation. These
features remain available after filing, application restart, or loss/deletion of
the PDF, provided the document was analyzed while it was available. No PDF is
opened to display a saved summary, load chat or answer a question from saved text.
Documents that were only hash-indexed have no OCR context until actually analyzed.

Profiles, OCR text, summaries, extracted values and conversations live in
**`state.db` beside `ScanPilot.exe`**. Database schema 1 is migrated transactionally
to schema 2; configuration schema remains 1. Existing cached OCR is backfilled
locally without requiring its original PDF. No information is automatically
purged merely because a file disappears. Back up the portable profile with the
app closed; older ScanPilot versions cannot open the upgraded database.

Values are extracted from recognized text, not QR/barcode images. Detection is
conservative (postal addresses primarily German-style), and capped at 1,000 values
per document. OCR/LLM mistakes can affect copied numbers; check authoritative
evidence before using a value. Clipboard handling is standard Windows clipboard
behavior, not a separate clipboard-history database.

## Portable configuration

All paths resolve from the executable directory, not the current working directory.
All settings are visible within their categories, without duplicate or collapsed
extra fields, and have explanatory tooltips. German and English interface languages
are selectable under General. Changes apply to future jobs.

Separate model selectors cover analysis/filing, OCR correction, summaries, document
questions and embeddings. Installed models are loaded automatically from Ollama and
the configured local manifest directory. Local discovery does not configure the
Ollama server: it must use the same model directory to serve those models. Empty
summary/question/correction selections use the analysis model for compatibility.

### ChatGPT/Codex instead of a local LLM

In **Settings → LLM provider**, choose **ChatGPT/Codex**, then **Link OpenAI account**.
The browser opens OpenAI's sign-in page; after authorization ScanPilot shows
**Connected to ChatGPT** and loads models available to that account. No API key or
OpenCode/Codex installation is required. A plan with Codex access is required;
requests count against its usage limits.

Choose a model and one of its advertised reasoning levels separately for
analysis/filing, OCR correction, summaries and document questions. Blank task
models use the analysis model but retain their own reasoning level. Reload models
to pick up availability changes. Codex does not expose embeddings; this mode uses
local lexical folder retrieval even if local embedding settings were retained.

**Privacy:** selecting Codex authorizes sending task document text, summary/chat
context, shortlisted archive directory paths and (if enabled/supported) rendered
page images to OpenAI. OCR itself remains local. There is no automatic cloud
fallback in local mode, and no local fallback on cloud failures.

Sign-in/disconnect actions apply immediately, independently of saving the settings
dialog. Only ScanPilot's profile-specific refresh token is saved in Windows
Credential Manager; access tokens remain in memory. OpenCode and Codex accounts
are neither read nor changed. Copying a portable profile to another computer or
Windows user requires signing in again. Disconnect removes ScanPilot's locally
saved credentials; it does not revoke other applications' sessions. Browser sign-in
requires free loopback port 1455 or 1457 and expires after five minutes.

The native PDF preview renders at display-aware resolution. Selectable OCR follows
the scan's page coordinates; copied text reflects OCR and may contain recognition
errors. Acrobat is not embedded; **Open PDF** opens the default external viewer.

Important keys:

| Section | Settings |
|---|---|
| top level | `provider`: `local` (default) or `codex` |
| `codex` | `timeout_seconds`, `context_tokens`, `retries`, `question_web_search` (default `true`, questions only); `analysis`, `correction`, `summary`, `question` each have `model` and `reasoning` |
| `general` | `setup_complete`, `autostart`, `start_minimized`, `close_to_tray`, `minimize_to_tray`, `theme` |
| `inbox` | absolute `path`, `process_existing`, `recursive`, `settle_seconds` |
| `folder_profiles` | array of profiles: `id`, `name`, `inbox`, `excluded_paths`, `perform_ocr`, `target_mode` (`automatic` / `fixed`), `fixed_target`, `naming`; empty retains legacy `inbox` settings |
| `archive` | `roots`, `excluded_paths`, `candidate_limit`, `refresh_seconds`, `allow_new_directory_suggestions`, `hash_scan_enabled` |
| `ollama` | `base_url`, `analysis_model`, optional `correction_model`, `timeout_seconds`, `context_tokens`, `temperature`, `retries`, `executable`, `model_directory` |
| `ocr` | `dpi`, `languages`, `llm_correction`, `use_vision_when_available`, `replace_pdf_text_layer`, `max_pages`, `max_pdf_mb`, `process_timeout_seconds`, `page_batch_size` |
| `naming` | `template`, `instructions`, `date_format`, `max_filename_chars`, `alternative_count`; defaults for new profiles, existing profiles have their own naming settings |
| `notifications` | `enabled`, `on_rename`, `on_error`, `on_duplicate` |
| `advanced` | `reconcile_seconds`, `max_retries`, `log_level`, `log_retention_days` |

Naming placeholders: `{date}`, `{year}`, `{description}`, `{sender}`, `{subject}`,
`{type}`, `{reference}`. Date formats: `yyyy-MM-dd`, `dd.MM.yyyy`, `yyyyMMdd`.
Default filename length is at most 79 UTF-16 code units, including `.pdf`.
No model date means the persisted local date at initial discovery is used, not a
date from the scanner filename.

Editable prompts live in `prompts/`. Missing defaults are installed without
overwriting edited prompts. The exact unchanged pre-0.12 document-only chat default
is upgraded automatically; customized chat prompts remain untouched. `chat.txt`
controls document questions within the mandatory evidence/research trust boundary. Test changed
prompts before enabling live processing.

## Non-destructive command-line test

```powershell
.\scanpilot.exe --test-pdf 'D:\Test\synthetic.pdf'
```

Runs OCR/correction/metadata/naming with the portable configuration and writes
`test-result.json` beside the executable, including archive directory suggestions.
Uses the input folder's matching profile, otherwise the first profile, including
digital text extraction and fixed targets when configured.
Does not start the inbox watcher, rename,
move, delete, rewrite or file the supplied PDF. Input bytes are verified unchanged.
`--app-dir <absolute directory>` selects an isolated configuration/state directory
for development and smoke tests.

Development smoke tests (synthetic files only):

```powershell
.\scripts\smoke-windows.ps1
.\scripts\smoke-document-windows.ps1
.\scripts\smoke-ollama.ps1 -Model 'your-installed-local-model'
```

`--test-notification` performs a genuine WinRT notification delivery/history check
and removes its synthetic notification. It registers the portable app's per-user
identity and `scanpilot://` protocol; no administrator rights are needed.
`scripts/verify-package.ps1` verifies the deployed executable, runtime and clean
ZIP contents after packaging.

## Safety and limitations

Only PDFs are accepted. Invalid, locked, oversized, encrypted and unsupported PDFs
produce actionable errors. Byte-identical duplicates are marked but never removed
automatically. Archive duplicate coverage requires a manual hash scan and is a
point-in-time snapshot.

Actual embedded text replacement is opt-in and irreversible after success. It is
restricted to safely supported scan-only PDFs; signed and feature-rich documents
are rejected rather than destructively flattened. Rename/move undo does not undo
OCR replacement. LLM transcription is not a guarantee of accuracy.

An OCR correction warning is not a failed document: naming, summary, questions,
copyable values and approved filing remain available using fresh OCR. Details
offer **Continue with fresh OCR** and **Retry OCR correction**. The first is a
per-document choice, not a global switch. Retrying correction reuses cached OCR.
Old jobs blocked by the earlier page/line-ID error are queued again on upgrade.

If optional embedded text replacement cannot safely preserve a PDF, only that
optional step is skipped with a warning; the original PDF content is retained.
Corrupt/encrypted PDFs, unavailable Ollama and genuine filesystem failures still
produce actionable errors rather than fabricated results.

Directory-path embeddings are optional and off by default. To enable them, select
an installed Ollama embedding model and set `archive.use_embeddings = true`.
Vectors are cached locally in `embeddings.db` and invalidated when directory paths,
the model or server change. Without embeddings, bounded lexical retrieval is used.

See [IMPLEMENTATION.md](IMPLEMENTATION.md) for the actual verification record and
remaining acceptance gaps, [ARCHITECTURE.md](ARCHITECTURE.md) for trust boundaries,
and [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md) for runtime licensing.

## License

AGPL-3.0-or-later. The portable runtime includes MuPDF/PyMuPDF under AGPL.
Corresponding application source: this repository. No telemetry, accounts,
subscriptions or cloud AI services.

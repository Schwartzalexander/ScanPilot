# Architecture and safety

ScanPilot is a portable Windows x64 Rust application. The executable directory owns
`config.toml`, `state.db`, `prompts`, `resources`, `logs`, `work`, and window state.
The deployment script preserves existing user configuration, prompts and state.

## Data flow

1. A native filesystem watcher provides hints. Periodic reconciliation recovers
    missed events. A size/mtime stability window prevents importing active scans.
   Each input folder profile has an independent native watch mode, stability time,
   startup-file policy and excluded subtrees. Overlapping inputs and output/input
   feedback loops are rejected. Documents retain their source profile ID.
2. SQLite assigns stable document IDs and persists OCR and model stages.
3. A single worker renders and OCRs the PDF, optionally corrects every OCR line,
    obtains typed metadata, and formats the filename in Rust.
   OCR-free profiles instead read only embedded PDF text, without rendering,
   Tesseract, correction or PDF rewriting. Descriptive naming rules instruct the
   selected model to supply the complete filename stem; Rust still sanitizes,
   bounds and validates it. Existing placeholder templates remain deterministic.
4. The document is automatically renamed in its inbox. Classification uses only a
   bounded shortlist of archive **directory paths**, never archived PDF contents or
   filenames.
5. The GUI displays independent filename and directory choices. A user command is
    required before filing. New folder creation requires a separate approval.
   Fixed destinations bypass model classification and allow only an exact,
   existing configured directory outside archive roots, not arbitrary descendants.

Preview rendering has its own worker, independent of the analysis queue. CPU and
Ollama work are serialized; subprocesses and HTTP calls have time limits. Exit
stops accepting new jobs and checkpoints the current stage at safe boundaries.

## Trust boundaries

- Document text, OCR text, metadata and directory names are untrusted data.
- The model has no tools, shell access, filesystem authority or executable actions.
- Existing directory suggestions must reference a locally indexed directory ID.
- Filenames are sanitized and validated independently of the LLM.
- Filing checks hashes and containment again. No operation overwrites an unrelated
  existing file. Undo also verifies identity and rejects occupied original paths.
- Filesystem operations use a persistent write-ahead journal because SQLite and
  filesystem changes cannot share a transaction.
- Local mode calls only the configured private/LAN Ollama URL, with no cloud fallback.
- Explicit ChatGPT/Codex mode uses fixed OpenAI HTTPS OAuth and Codex endpoints.
  Shared bounded document tasks/validation remain unchanged; models have no tools.
  Document text, selected directory paths and optional page images cross this
  boundary only when Codex is selected. There is no implicit provider fallback.
- Browser OAuth uses PKCE/state, a short-lived loopback listener (1455/1457),
  cancellation and expiry. Refresh tokens live in profile-specific Windows
  credentials, not portable config/database/backups; access tokens stay in memory.
  Refresh rotation and disconnect are serialized. Existing OpenCode/Codex stores
  are never accessed. Disconnect removes local credentials, not other sessions.

## PDF backend decision

MuPDF/PyMuPDF supplies real rendering and extraction, Tesseract supplies fresh OCR.
The embedded Python interpreter is an implementation dependency bundled beside the
Rust executable, not an installer or a system Python requirement.

Text replacement is deliberately conservative. Unsupported PDF features must cause
an explicit error while leaving the source intact. No rasterization of vector
documents is offered as a silent workaround. Corrected numbers can be wrong: the
visible scan remains the authoritative evidence.

Bundled MuPDF/PyMuPDF is AGPL licensed. ScanPilot is therefore distributed with
AGPL-3.0-or-later source and dependency notices. See `THIRD-PARTY-NOTICES.md`.

## State and privacy

SQLite contains file paths, hashes, document metadata, OCR text and correction text.
It is **not encrypted**. Logs omit full OCR bodies by default but can contain paths
and actionable errors. Protect the portable directory using Windows account
permissions and BitLocker as appropriate. OneDrive synchronization of the chosen
deployment directory is controlled by the user, not ScanPilot.

There is no learning from user choices. Archive hash scanning is explicit, local,
resource limited and independent of classification. SHA-256 identifies byte-exact
duplicates only, not visually equivalent scans.

### Durable document knowledge

Schema 2 adds document-scoped `chat_messages`, ordered by insertion sequence.
Existing `documents.body` JSON retains the summary and extracted text values;
new JSON fields have serde defaults for schema-1 profile compatibility. Startup
backfills values from saved corrected/fresh OCR, never by reopening a missing PDF.
Summary and chat are native deferred viewports and do not depend on file existence.

Q&A reads only persisted profile context. Its selected-provider client supplies all text
when it fits, otherwise lexically selected page excerpts plus the stored summary.
Full chat history remains in SQLite even when only recent complete turns fit in
the model request. Context/history omissions are disclosed. Failed/interrupted
requests retain the user question and a clearly marked local status entry rather
than poisoning the conversation with a permanently unmatched turn.

These records are unencrypted and retained until the profile is explicitly
managed by the user. Removing a PDF does not remove its cached information.

## Restart and cancellation

Completed OCR and metadata are committed before proceeding to later stages.
Transient failures use exponential backoff and jitter; retries do not repeat OCR.
Interrupted processing stages are queued again on startup. A missing file is shown
as missing, never treated as successfully filed without journal verification.

See `IMPLEMENTATION.md` for verified acceptance checks and remaining limitations.

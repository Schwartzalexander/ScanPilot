# Changelog

## 0.2.4 — Release moved PDFs

- Finalize Windows transfers with an atomic no-replace rename, consuming the temporary name rather than leaving a hardlink alias.
- Read PDF worker inputs as detached snapshots so preview/OCR never hold source PDFs open.
- Verify moved destinations can immediately be edited and deleted while retaining their database profiles.

## 0.2.3 — Project release discipline

- Persist project-specific versioning, verification, commit and push rules in AGENTS.md.

## Unreleased — Table review and task-specific models

- Replace inbox details with a review table, immediate filename selection and explicit move buttons.
- Move OCR detail and document actions into dialogs and context menus; group copyable values by type.
- Discover installed models automatically through Ollama and local manifests; select models separately for summaries and questions.
- Store short and detailed summaries, with independent copy buttons and on-demand backfill of older profiles.
- Add German/English interface selection, explained non-duplicated settings and a combined title/menu bar.
- Render sharper PDF previews with a selectable OCR overlay; show clean relative archive paths.

## 0.2.2 — Restore hidden windows reliably

- Restore the process-owned native main window before handling tray or notification activation.
- Explicitly wake the GUI when tray commands or single-instance activations arrive.
- Preserve maximized windows and unregister activation callbacks with the GUI lifetime.
- Exercise hidden startup, repeated hidden/minimized activation, notification document
  routing, native tray menu callbacks and close-to-tray in isolated Windows smoke tests.

## 0.2.1 — Non-blocking, verified OCR correction

- Align valid correction responses by stable IDs rather than response order.
- Split dense pages into bounded complete-line batches with exact-ID schemas.
- Discard invalid/incomplete corrections and continue using complete fresh OCR.
- Preserve successful page corrections when another page needs fresh-OCR fallback.
- Persist amber processing warnings separately from actual fatal errors.
- Never replace a PDF text layer after correction fallback; unsafe optional PDF
  rewriting no longer prevents naming/classification/manual filing.
- Add per-document fresh-OCR recovery and retry-correction actions.
- Requeue legacy jobs blocked by correction-ID errors, reusing cached OCR.

## 0.2.0 — Persistent document knowledge

- Document context menus in inbox and history, including missing PDFs.
- Separate native summary windows with selectable and copyable saved text.
- Separate native chat windows using local Ollama and durable document context.
- Document-scoped SQLite conversations, including restart/interrupted-request recovery.
- Copy menus for recognized URLs, email, multiline postal addresses, text identifiers
  and telephone numbers.
- Transactional database schema-1 to schema-2 migration and local profile backfill.
- Existing user configuration, prompts, files and operation history are preserved.

## 0.1.0 — Portable PDF organizer

- Always-fresh OCR, optional visual/text correction and conservative text-layer rewriting.
- Deterministic naming, directory-only suggestions and explicit safe filing.
- Desktop review, preview, tray, native notifications, history, duplicates and undo.
- Original ScanPilot artwork and portable Windows runtime/build/package scripts.

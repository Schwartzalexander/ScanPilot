# ScanPilot implementation ledger

## 0.13.0 independent input folder profiles

- Independent native filesystem watches and reconciliation cover all configured inputs.
  Per-profile exclusions, startup-file policy, recursion and stability times are enforced.
- Legacy Scan inbox/naming/exclusions materialize as the first profile in the settings
  draft without altering source files. Documents persist their folder profile ID.
- Digital PDFs use a bounded, read-only embedded-text worker operation without
  rendering or Tesseract. Missing embedded text is an explicit error, never an OCR fallback.
  Digital jobs disable correction and text-layer rewriting, including question text retrieval.
- Fixed destinations bypass directory retrieval/ranking; exact configured directories
  outside archive roots are allowed without authorizing arbitrary descendants.
  Moving remains explicitly confirmed, collision-safe, journaled and undoable.
- Natural-language naming rules reach extraction and aggregation for the selected
  provider. Full filename stems remain subject to local sanitation and length checks.
  Existing templates and independent summary generation remain intact.
- Directories settings provide a row-click profile table, an immediate native editor
  viewport, draft-only Apply/Cancel/removal and an OCR-free charging-invoice preset.
  Shared naming settings are defaults for newly created profiles.
- Verified: 208 Rust tests passed, eight opt-in tests skipped in the normal run;
  the new opt-in bundled-PDF extraction test passed separately. All 12 Python worker
  tests passed against the bundled runtime. Formatting, strict all-target Clippy and
  the optimized release build passed.
- UI controls, row clicks, presets and draft Apply/Cancel are covered by headless
  egui tests, not claimed as manually verified native-window behavior. No live LLM
  generation or user-document tests were performed. The user's portable installation,
  configuration, database and running application were not replaced or stopped.

## 0.10.1 release confirmation

- The user confirmed that the ChatGPT/Codex integration works.
- This is user-reported functional verification, not an additional agent-performed
  live sign-in or manual GUI test.
- Package version increased to 0.10.1 without functional changes.

## 0.10.0 optional ChatGPT/Codex provider

- Explicit local/Codex selection retains existing Ollama settings and defaults old profiles to local.
- Shared document tasks use the selected transport for correction/vision, metadata/filing,
  summaries, questions and non-destructive GUI/CLI tests.
- Browser OAuth uses PKCE/state, registered loopback ports, cancellation and timeout.
  ScanPilot-specific Windows credentials store only the refresh token. Token rotation
  and disconnect are serialized; OpenCode/Codex auth stores are untouched.
- Account model discovery supplies current model IDs, image capabilities and per-model
  reasoning levels. Separate task choices round-trip in config without credentials.
- Codex Responses requests are stateless, tool-free and zstd-compressed; only completed
  responses pass through existing strict document/line/directory validation.
- Privacy notices explain cloud inputs, plan usage and lexical folder retrieval without
  embeddings. Local mode never automatically falls back to the cloud.
- Verification: 186 automated tests passed (7 opt-in tests skipped in the normal run),
  strict Clippy and release build passed. The Windows Credential Manager opt-in test
  separately passed using synthetic credentials in two temporary profiles, including
  persistence/isolation/disconnect/cache clearing and cleanup.
- OAuth parameters/state, synthetic token-refresh/model/SSE HTTP pipeline, compression,
  per-task choices, provider isolation and bilingual egui controls are covered.
- No real OpenAI sign-in or live Codex generation, and no manual native GUI verification
  are claimed. No user PDFs or live profiles were used. This change builds the release
  executable but does not deploy over the user's running portable installation.

## 0.2.2 hidden-window activation fix
- [x] Diagnose the live root window: hidden, not minimized or off-screen.
- [x] Temporarily restore the existing window without terminating the process or resetting state.
- [x] Register a lifetime-scoped GUI wake callback and borrowed native root HWND.
- [x] Wake the GUI for every tray command and single-instance OPEN/DOC activation.
- [x] Reveal only the process-owned root HWND; preserve maximization on ordinary activation.
- [x] Add regression coverage for wake dispatch, reentrant callbacks and registration lifetime.
- [x] Strict Clippy, 111 passing tests (5 environment-dependent skips), release build.
- [x] Native lifecycle smoke: hidden startup, OPEN/DOC activation, tray Open/Settings/History/Exit,
  close-to-tray, repeated hide/minimize/restore and rendered UI.
- [x] Three distinct summary/chat/root windows, saved context without PDF, graceful close.
- [x] Deploy 0.2.2 and verify executable/ZIP and unchanged user configuration/database.
- [x] Commit and push the verified update (`04ad715`).

The user confirmed closing ScanPilot through Exit for isolated tests and installation.
No tests use the user's inbox, archive or profile.
Native smoke artifacts:
`scanpilot-ui-smoke-de27311ea3ed41a88a2ded34a7b28842` and
`scanpilot-document-windows-78d78bbf24b1481eb48ba80a9697dc5e`
under the approved OpenCode temporary directory. Tray menu tests send native
WM_COMMAND to the isolated process's registered tray menu routes; they do not
claim a physical mouse click on Explorer's tray or an actual Windows toast.

### 0.2.2 delivery verification
- Deployed executable product version: **0.2.2**.
- Release/deployed/ZIP executable SHA-256:
  `3F3D3A5DCF80F1D73953BB93D5AB50B801F1ED150D08A81A6975ED040C865AB8`.
- All four pre-update profile files, including configuration and SQLite/WAL state,
  retained their exact byte hashes.
- Portable runtime and private-state exclusion checks passed.
- The live application remains closed so the user can start the updated version.

## 0.2.1 correction reliability fix
- [x] Diagnose the user's page/line-ID correction error.
- [x] Align reordered responses by identity; still reject missing/duplicate/unknown IDs.
- [x] Bound dense-page correction to complete-line batches (at most 24 lines).
- [x] Continue with complete fresh OCR for failed correction pages; retain other verified corrections.
- [x] Persist amber warnings independently of actual job errors.
- [x] Skip PDF text replacement on correction fallback or unsafe optional rewriting.
- [x] Add per-document fresh-OCR continuation and correction retry actions.
- [x] Recover legacy blocked correction jobs from cached OCR on startup.
- [x] Regression suite: 111 passed, 5 environment-dependent tests skipped.
- [x] Final release/model smoke: actual Qwen corrected all 80 lines of a dense synthetic scan.
- [x] Native Windows window/resize/single-instance smoke passed for 0.2.1.
- [x] Deploy after the running app exits safely, preserve configuration/database, verify ZIP.
- [x] Commit/push the tested fix (`65e6b6e`).

No tests read or modify the user's actual PDFs. A running deployed ScanPilot was
detected; replacement must not force-kill it or discard pending work.
The user explicitly confirmed exiting the old application for the update.

### 0.2.1 delivery verification
- Installed `ScanPilot.exe` product version **0.2.1** in the requested portable directory.
- Release/deployed/ZIP executable hashes match:
  `F2448FDB266F7CD5898DE93A61B19CFEDC7FD878255633C061A229B5ECDFBBA0`.
- Both existing profile files (`config.toml` and `state.db`) retained their exact
  pre-update SHA-256 hashes. No user PDFs were inspected or modified for testing.
- ZIP/runtime/private-state verification passed.
- Legacy correction failures are requeued when the user next starts ScanPilot;
  the application was deliberately left closed after replacement.
- Genuine encrypted/corrupt-file, model availability and filesystem errors remain
  actionable errors; this update removes the correction-response blocker rather
  than pretending every possible malformed input is readable.

## Milestones
- [x] Inspect specification, repository and reference deployment script.
- [x] Define module boundaries and portable application layout.
- [x] M1: Configuration, persistent state, naming, filesystem safety and tests.
- [x] M2: PDF/OCR, local Ollama, watcher/scheduler, classification.
- [x] M3: Desktop UI, preview, tray, notifications, history and test mode.
- [x] M4: Windows dependency bundle, release build, isolated smoke tests and deployment.

## Working agreements
- Product name: ScanPilot. Code/documentation and original UI are English; new
  document menus/windows use the user's explicitly requested German wording.
- Never test against the user's live inbox/archive.
- Persist user Ollama settings only in the deployed local configuration.
- Commit and push at tested milestones.
- Do not replace or discard existing user changes.

## Module contracts
- `config`: Config (serde TOML), load/save relative to executable; defaults.
- `model`: Document, Metadata, Destination, OcrPage, OcrLine, Operation.
- `store`: SQLite documents and journal.
- `naming`: deterministic Windows-safe filename generation.
- `filing`: verified, no-clobber journaled moves and undo.
- `index`: archive directories only, lexical retrieval, containment validation.
- `pdf`: PdfBackend trait and portable process-backed implementation.
- `llm`: Ollama discovery, correction, metadata and ranking.
- `engine`: single worker, watcher reconciliation and persisted stages.
- `ui`, `platform`: desktop window and Windows integration.

## Known risks to verify
- Safe authoritative PDF text-layer replacement must reject unsupported PDF features.
- Native dependency licenses must be shipped with portable runtime.
- Toast activation and visual OCR fidelity require actual Windows checks; no invented claims.
- Image service failed authentication; original vector logo will be created locally.

## Verification log
- Windows `cargo test --all-targets`: 32 tests passed (28 unit, 4 integration).
- Covered TOML atomic roundtrip/corruption preservation, naming/date/Unicode/path
  safety, SQLite restart, journal recovery, collision and external-change safety,
  move/undo, directory exclusions/containment, mock Ollama JSON/numeric correction,
  private endpoint enforcement, prompt preservation and independent UI selections.
- Native OCR runtime and interactive release smoke checks are still pending.

## Subsequent verification
- `cargo clippy --all-targets -- -D warnings` passed.
- Full suite reached 64 passing tests, with 3 opt-in runtime/model tests excluded
  from the default run. Two actual bundled PDF/OCR tests were separately run and passed.
- The synthetic Python worker suite passed 9 tests.
- Native Windows smoke passed: real window, resize/maximize, single instance,
  graceful close and executable-relative `window.ron`.
- Actual egui GPU screenshot inspected: real inbox, detail/preview panes and setup
  controls render correctly. Win32 PrintWindow alone cannot capture the OpenGL
  surface reliably; `--screenshot-output` captures rendered pixels.
- Native WinRT delivery and matching Notification Center history passed; the
  diagnostic notification was removed.
- Actual qwen3.5 smoke caught optional-alternative normalization and test-fixture
  archive exclusion issues. Model normalization is fixed; fixture now uses archive
  roots outside the app directory. Final live-model rerun and deployment pending.

## Local user configuration
- Written only to `D:\Cloud\OneDrive\Temp\Tools\ScanPilot\config.toml`.
- Ollama: `http://127.0.0.1:11434`, model `qwen3.5:9b-32k`, 30000 context tokens,
  180-second timeout, supplied executable and `D:\AI\models`.
- Finora-specific partner counts and spreadsheet cell suggestions have no
  ScanPilot equivalent and are intentionally not invented as organizer settings.
- Archive roots remain empty; `setup_complete = false`. No real inbox processing
  is enabled by packaging or tests.

## Remaining delivery work
- [x] Final real OCR + vision + Ollama metadata/naming/directory ranking smoke.
- [x] Final format/Clippy/test/release verification after integration freeze.
- [x] Deploy complete runtime and rebuilt executable; verify configuration preserved.
- [x] Produce portable ZIP without personal config/database/OCR/logs.
- [x] Commit/push tested implementation milestones.

Detailed requirement mapping and conservative limitations: `ACCEPTANCE.md`.

## Extension milestone: persistent document knowledge (0.2)
- [x] Add per-document context menus in inbox and history.
- [x] Native summary window with selectable/copyable stored text.
- [x] Native document chat window using only local Ollama and saved context.
- [x] SQLite schema 2 migration and durable, document-scoped conversations.
- [x] Local extraction and persistence of URLs, emails, addresses, text codes and phones.
- [x] Backfill existing saved profiles without requiring the original PDF.
- [x] Finish native summary/chat window and real-model checks.
- [x] Rebuild/deploy updated binary and clean portable ZIP; preserve user config/state.
- [x] Commit/push the tested extension.

The three new context menu names intentionally use the exact German wording
requested by the user; earlier UI remains English. Chat/summary/OCR data remain in
the portable SQLite profile and are not deleted when the source PDF disappears.

### Extension verification
- Final default suite: **95 passed**, 5 opt-in environment-dependent tests skipped.
- `cargo fmt --check`, strict Clippy and Windows release build passed.
- Schema-1 migration preserves legacy document JSON and creates schema-2 chat tables.
- Full mocked engine integration verifies archived summary/values/chat with no PDF,
  restart persistence, exact source context and interrupted-question recovery.
- Actual `qwen3.5:9b-32k` answered a document question from synthetic saved context
  with an intentionally missing PDF (`actual_local_document_questions_work_without_pdf`).
- Native Windows smoke found three separate HWNDs (root, summary, chat), inspected
  both child screenshots, and confirmed graceful close and unchanged saved data.
- Native fixture artifacts:
  `C:\Users\Alex\AppData\Local\Temp\opencode\scanpilot-document-windows-12621d0b150049fd9bb67a87af82ccb7`.
- The same native summary/chat smoke also passed against the final **release**
  executable: `scanpilot-document-windows-572b8598c2724764bd03d156dff18efd`.
- `scripts/verify-package.ps1` checks matching deployed/ZIP executable hashes,
  complete runtime, preserved configuration and absence of private ZIP state.

## Final delivery
- Application version **0.2.0**, deployed to
  `D:\Cloud\OneDrive\Temp\Tools\ScanPilot\ScanPilot.exe`.
- `config.toml`, complete OCR runtime, logo, editable prompts, documentation and
  `build-and-copy.ps1` are beside the executable. Existing configuration SHA-256
  was preserved by the upgrade.
- ZIP: `D:\Cloud\OneDrive\Temp\Tools\ScanPilot-portable.zip`; contains generic
  first-run configuration and corresponding source, never personal profile data.
- EXE SHA-256:
  `8E7B41432B60E2B1233EF5730DEE8B64024174FE9D7645898D6F43650609A65B`.
- Package verification passed: deployed/ZIP executable hashes match, runtime
  complete, user configuration unchanged, no private state in ZIP.
- Native summary/chat smoke also passed against the **deployed executable**:
  `scanpilot-document-windows-f4a0661d2c44485bbe0a907330b7c78a`.
- Final opt-in checks passed again: actual fresh OCR, authoritative searchable
  text replacement with visual comparison, C:-to-D: move/undo, local-model Q&A.
- Write-failure regression confirms a failed chat-status save releases loading
  state and retains the committed question; cached UI history is not discarded.
- Canonical repository: `https://github.com/Schwartzalexander/ScanPilot`.
- Remaining manual/platform validation items and deliberate PDF restrictions are
  documented in `ACCEPTANCE.md`; no requested feature is left as a placeholder.

## Integration freeze verification
- 68 default automated tests passed; 4 environment-dependent tests are opt-in.
- Strict Clippy passed after the final new-folder parent-path regression fix.
- Actual C:-to-D: move/undo test passed.
- Actual `qwen3.5:9b-32k` OCR + page-image correction + metadata + ranking smoke
  passed without changing the source PDF.
- Preferred name: `2026-12-25 Allianz Kfz-Beitragsrechnung Tesla Model 3.pdf`.
- Both `Insurance/Allianz` and `Vehicles/Tesla Model 3/Insurance` were retained as
  independent genuine destinations. Specific choices suppress redundant ancestors;
  an exact sender-directory name is retained as a grounded local alternative.
- Explicit unambiguous labelled header dates from fresh/corrected OCR can recover
  a date omitted by the model. Old text layers and scanner filenames are excluded.
- The final GUI status correctly reports that monitoring is disabled during setup.

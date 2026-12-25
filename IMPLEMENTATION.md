# ScanPilot implementation ledger

## Milestones
- [x] Inspect specification, repository and reference deployment script.
- [x] Define module boundaries and portable application layout.
- [x] M1: Configuration, persistent state, naming, filesystem safety and tests.
- [x] M2: PDF/OCR, local Ollama, watcher/scheduler, classification.
- [x] M3: Desktop UI, preview, tray, notifications, history and test mode.
- [ ] M4: Windows dependency bundle, release build, isolated smoke tests and deployment.

## Working agreements
- Product name: ScanPilot. UI, code and documentation are English.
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
- [ ] Deploy complete runtime and rebuilt executable; verify configuration preserved.
- [ ] Produce portable ZIP without personal config/database/OCR/logs.
- [ ] Commit/push final tested milestones.

Detailed requirement mapping and conservative limitations: `ACCEPTANCE.md`.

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

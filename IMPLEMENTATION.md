# ScanPilot implementation ledger

## Milestones
- [x] Inspect specification, repository and reference deployment script.
- [x] Define module boundaries and portable application layout.
- [x] M1: Configuration, persistent state, naming, filesystem safety and tests.
- [ ] M2: PDF/OCR, local Ollama, watcher/scheduler, classification.
- [ ] M3: Desktop UI, preview, tray, notifications, history and test mode.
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

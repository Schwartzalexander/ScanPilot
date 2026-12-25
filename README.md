# ScanPilot

A portable, local-first Windows PDF inbox assistant built with Rust and egui.
Fresh Tesseract OCR and local Ollama analysis turn scanner filenames into readable
document names. Archive filing always requires your approval.

## Build and deployment

Prerequisites for building: Windows 10/11 x64, stable Rust MSVC, Visual Studio C++
build tools, PowerShell and internet access to obtain the redistributable runtime.
The deployed application requires no administrator rights, installer or system
Python installation. Ollama must be installed locally or available on a trusted LAN.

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

## First launch

1. Open `scanpilot.exe` and confirm the inbox, installed Ollama model and OCR
   languages in Settings. Archive roots are never invented.
2. Add one or more local archive roots. Only directory paths are indexed for filing.
3. Test the connection and use a synthetic/sample PDF in non-destructive test mode.
4. Save the settings and explicitly complete setup to enable monitoring.

Closing/minimizing can hide the window to the system tray. Exit from the tray/menu
to stop processing safely before updating the executable. Do not copy a live SQLite
database while the application is running.

## Workflow

- Existing and newly arriving PDFs are processed after writes settle.
- OCR runs on every page, including PDFs with an existing text layer.
- Optional LLM correction can change digits and amounts; compare with the visible scan.
  When enabled and supported by the correction model, rendered page images are also
  supplied locally as evidence. Text-only models are never described as visually
  verifying a scan.
- ScanPilot renames a successfully analyzed PDF **in the inbox**.
- Select a filename independently of the destination. Review the full destination
  path and explicitly confirm filing. No automatic archive moves or duplicate deletion.
- History records renames/moves and supports hash-checked undo across restarts.
- Drop PDFs onto the window and explicitly choose move or copy into the inbox.

## Portable configuration

All paths resolve from the executable directory, not the current working directory.
The TOML settings editor exposes the complete configuration. Normal settings
controls cover frequently changed fields. Changes apply to future jobs.

Important keys:

| Section | Settings |
|---|---|
| `general` | `setup_complete`, `autostart`, `start_minimized`, `close_to_tray`, `minimize_to_tray`, `theme` |
| `inbox` | absolute `path`, `process_existing`, `recursive`, `settle_seconds` |
| `archive` | `roots`, `excluded_paths`, `candidate_limit`, `refresh_seconds`, `allow_new_directory_suggestions`, `hash_scan_enabled` |
| `ollama` | `base_url`, `analysis_model`, optional `correction_model`, `timeout_seconds`, `context_tokens`, `temperature`, `retries`, `executable`, `model_directory` |
| `ocr` | `dpi`, `languages`, `llm_correction`, `use_vision_when_available`, `replace_pdf_text_layer`, `max_pages`, `max_pdf_mb`, `process_timeout_seconds`, `page_batch_size` |
| `naming` | `template`, `date_format`, `max_filename_chars`, `alternative_count` |
| `notifications` | `enabled`, `on_rename`, `on_error`, `on_duplicate` |
| `advanced` | `reconcile_seconds`, `max_retries`, `log_level`, `log_retention_days` |

Naming placeholders: `{date}`, `{year}`, `{description}`, `{sender}`, `{subject}`,
`{type}`, `{reference}`. Date formats: `yyyy-MM-dd`, `dd.MM.yyyy`, `yyyyMMdd`.
Default filename length is at most 79 UTF-16 code units, including `.pdf`.
No model date means the persisted local date at initial discovery is used, not a
date from the scanner filename.

Editable prompts live in `prompts/`. Missing defaults are installed without
overwriting edited prompts. Test changed prompts before enabling live processing.

## Non-destructive command-line test

```powershell
.\scanpilot.exe --test-pdf 'D:\Test\synthetic.pdf'
```

Runs OCR/correction/metadata/naming with the portable configuration and writes
`test-result.json` beside the executable, including archive directory suggestions.
Does not start the inbox watcher, rename,
move, delete, rewrite or file the supplied PDF. Input bytes are verified unchanged.
`--app-dir <absolute directory>` selects an isolated configuration/state directory
for development and smoke tests.

Development smoke tests (synthetic files only):

```powershell
.\scripts\smoke-windows.ps1
.\scripts\smoke-ollama.ps1 -Model 'your-installed-local-model'
```

`--test-notification` performs a genuine WinRT notification delivery/history check
and removes its synthetic notification. It registers the portable app's per-user
identity and `scanpilot://` protocol; no administrator rights are needed.

## Safety and limitations

Only PDFs are accepted. Invalid, locked, oversized, encrypted and unsupported PDFs
produce actionable errors. Byte-identical duplicates are marked but never removed
automatically. Archive duplicate coverage requires a manual hash scan and is a
point-in-time snapshot.

Actual embedded text replacement is opt-in and irreversible after success. It is
restricted to safely supported scan-only PDFs; signed and feature-rich documents
are rejected rather than destructively flattened. Rename/move undo does not undo
OCR replacement. LLM transcription is not a guarantee of accuracy.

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

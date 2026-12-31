# Changelog

## 0.17.2 — Ground recipient rules in recognized addressees

- Keep all configured person identities and rules out of ordinary filename analysis to avoid priming recipient names into descriptions.
- Apply a person's rule only when the complete name is present in both recognized page text and extracted addressees; never infer aliases, changed surnames or substring matches.
- Return normal filename suggestions directly when no rule matches. For verified matches, edit existing names minimally instead of reanalyzing and rewriting the whole document.
- Remove unsolicited addressee suffixes from default descriptions while preserving factual metadata and explicit custom naming instructions.
- Validate the count, uniqueness, length and Windows safety of all rule-edited alternatives; add synthetic regressions for absent recipients, mere mentions, joint addressees and folder-dependent omissions.

## 0.17.1 — Fixed folder-profile actions

- Keep the apply/cancel actions and profile-removal controls at the bottom of the folder-profile window while the profile form scrolls independently.

## 0.17.0 — Per-profile recipient rules

- Add optional, independent recipient lists to folder profiles, with first/last-name dialogs, a two-column rule editor and confirmed deletion.
- Pass recipient rules to the selected local or ChatGPT LLM during analysis and destination ranking; distinguish addressees from senders and other mentioned people.
- Generate final filenames after validated destination suggestions, supporting instructions such as adding “(Jenny)” only when the suggested folder paths do not already identify her.
- Preserve existing profiles without recipient rules, document contents, filing confirmation, filename validation and Undo.

## 0.16.0 — Compact document-question header

- Show only the new/current filename in document-question windows, including their window titles.
- Add a web-research checkbox synchronized with settings and other question windows; persist changes immediately without overwriting unrelated settings.
- Move research explanations into an inline info-button tooltip and document-context/history notices into a dialog opened beside the filename.

## 0.15.4 — Finish document-question research turns

- Continue ChatGPT question turns that complete with research/reasoning but no answer text, instead of immediately failing with “ChatGPT returned no text”.
- Replay the original context and completed research in one bounded, tool-free follow-up; preserve sources and only disclose web research when a search actually completed.
- Keep rejecting failed searches, refusals, incomplete responses and unexpected tools; add local HTTP regression tests without accessing real accounts or documents.

## 0.15.3 — Responsive inbox deletion

- Let confirmed deletions interrupt background OCR/AI work safely instead of waiting for a long-running job; retain completed stages without consuming a retry.
- Cancel waiting Ollama and ChatGPT model HTTP requests, including response streams, rather than waiting for their network timeout.
- Process all queued user actions before starting another background job, so multi-file deletion is not interleaved with OCR.
- Preserve confirmation, file-identity, input-folder and interrupted-operation checks, Recycle Bin recovery, and saved document history.
- Add regression coverage for deletion dialogs, processing states, cancellation and command scheduling.

## 0.15.2 — Readable hints and clearer naming defaults

- Rename the filename settings category to “Dateinamen – Standardwerte für neue Profile” and provide the matching English label without changing the profile-table heading.
- Display small hint text at normal body-text size throughout the interface in both light and dark themes.
- Add regression tests for hint typography and the localized settings label.

## 0.15.0 — Preview sizing and text copying

- Reset the zoom multiplier when clicking Actual, Fit width or Fit page, including the already selected mode, so each action restores its intended sizing.
- Add a localized Copy all text button for all document pages, preferring corrected text with original-page fallback.
- Add a Copy context menu for selected preview text using the same multi-line selection as Ctrl+C.

## 0.14.3 — Prevent PDF preview click-through

- Restrict table-row selection and context menus to the visible interaction area so clicks in the PDF preview cannot activate clipped inbox or archive rows.
- Add regression coverage for left/right preview clicks and visible-row selection in both tables.

## 0.14.2 — Release notes since 0.11.2

- Add Ctrl+Enter to send document questions while keeping Enter available for multiline input.
- Expand document questions with optional general explanations and on-demand web research for ChatGPT/Codex, including saved clickable sources and clear disclosure; Ollama remains local-only.
- Add independent input-folder profiles with per-profile OCR, exclusions, watch behavior, naming rules and destinations. Digital PDFs can use embedded text without OCR or PDF rewriting.
- Show inline inbox processing phases and completion status, with localized details and preserved table preferences.
- Improve confirmation readability, Windows path display, completion checkmark rendering and mutually exclusive provider selection.

## 0.14.1 — Clearer confirmation and settings controls

- Show the backup-retention notice at normal text size and display readable Windows paths without extended-length prefixes in deletion confirmations.
- Draw the green completion checkmark as a vector graphic, independent of installed font glyphs.
- Use radio buttons for the mutually exclusive Local LLM and ChatGPT/Codex provider choices.

## 0.14.0 — Inbox processing status

- Add an inbox Status column between OCR and Move, with an inline spinner and short, localized processing phase.
- Explain each phase in a tooltip and show a green checkmark with “fertig” when processing succeeds; distinguish queued, retry and error states.
- Preserve saved table preferences when adding the new column; keep the history table unchanged.

## 0.13.0 — Independent input folder profiles

- Monitor multiple independent PDF input folders with per-profile exclusions, existing-file handling, recursive watching and file-settle times.
- Add per-profile OCR selection; digital PDFs use embedded text extraction without Tesseract, AI correction, rendering or text-layer rewriting.
- Configure automatic archive-subfolder suggestions or a fixed destination, including destinations outside shared archive roots. Moving retains explicit confirmation, journaling, collision protection and Undo.
- Support per-profile filename templates and natural-language naming rules evaluated by the selected LLM, with local Windows filename validation.
- Replace the Directories settings with a profile table and a separate native detail/edit window; include a preset for EV charging invoices.
- Preserve legacy scan settings, user files and saved document knowledge; retain profile identity with each document.

## 0.12.0 — Contextual explanations and optional web research

- Let document questions use clearly distinguished general knowledge and derive explanations, conditional options and practical next steps beyond the document.
- Enable optional, on-demand hosted web search for ChatGPT/Codex questions, with saved source links, a research date and clickable links; retain tool-free OCR, analysis and summaries.
- Add a provider setting to disable web research, explicitly disclose answers without live research and keep Ollama local-only.
- Instruct legal answers to identify jurisdiction, missing facts, prerequisites, risks and deadlines without inventing document facts or promising outcomes.
- Preserve prompt-injection boundaries and reject all non-search actions; instruct searches to use generic public terms without private document data.
- Upgrade only the exact former factory chat prompt while preserving customized prompts and existing document/conversation data.

## 0.11.3 — Keyboard shortcut for document questions

- Send the current question with Ctrl+Enter and keep ordinary Enter available for multiline text.
- Show the shortcut beside the question field.

## 0.11.2 — Windows PowerShell release compatibility

- Handle GitHub CLI's expected “release not found” stderr as a normal release-creation check under Windows PowerShell 5.1.
- Include the independently delivered chat-answer and status fix from 0.11.1.

## 0.11.1 — Deliver chat results independently of the main window

- Fix completed answers and status updates remaining invisible while the main window is occluded, minimized or hidden in the tray.
- Deliver chat events directly to document-window state on a dedicated event thread and wake the affected viewport immediately.
- Preserve ordered delivery and normal main-window events without waiting for the root repaint/polling loop.

## 0.11.0 — Responsive document questions

- Allow submitting questions immediately while saved conversation history loads.
- Process questions independently of inbox OCR, analysis and summary jobs; reuse the model client and its ChatGPT model cache.
- Use saved OCR text without reading or uploading the PDF; run and persist local OCR only when recognized text is missing.
- Add a persistent chat status bar with work phases and elapsed time.

## 0.10.2 — Automated portable releases

- Add a PowerShell release script that builds, verifies, packages and publishes the portable Windows ZIP to GitHub Releases.
- Include the offline-vendored Rust source and required runtime/license files while excluding local application profiles and state.

## 0.10.1 — User-confirmed ChatGPT/Codex release

- Record the user's successful functional test of the ChatGPT/Codex integration.
- Bump the package/release version; no functional changes.

## 0.10.0 — Optional ChatGPT/Codex provider

- Switch between unchanged local Ollama processing and an explicitly selected ChatGPT account.
- Link accounts through browser OAuth with PKCE/state, cancellable loopback callback, token refresh and Windows credential storage; disconnect without changing OpenCode/Codex credentials.
- Load available account models and supported reasoning levels; configure analysis/filing, OCR correction, summaries and questions independently.
- Reuse existing bounded prompts, vision correction and strict output/identity validation. No automatic cloud fallback; Codex uses lexical directory retrieval instead of local embeddings.
- Retain local configuration and existing profiles, and disclose which document data is sent to OpenAI.

## 0.9.1 — Balanced title-bar sizing

- Enlarge title-bar text to 18 points and align navigation, pause and window buttons at a shared compact 26-point height.
- Reduce pause and minimize/maximize/close button widths while preserving window actions and drag behavior.

## 0.9.0 — Refined title bar and application menu

- Replace text-glyph window controls with uniform vector icons in equally sized buttons near the right edge.
- Move File commands into the ScanPilot application menu and add an About dialog with version, GitHub and aSchwartz.de links.
- Rename the document History navigation and heading to Archive.
- Replace the text pause action with a two-bar toggle; amber indicates paused monitoring.

## 0.8.0 — Collapsible PDF preview

- Close the PDF preview with the top-right X button to free space for the document table.
- Reopen it by clicking an original/current filename in either table or the read-only test details.
- Retain preview visibility in the profile and ignore late image uploads while the preview is closed.

## 0.7.0 — Sortable, customizable document tables

- Sort inbox and archive tables by clicking any column header, with ascending/descending indicators.
- Add persistent original file creation dates, including backward-compatible profile migration.
- Reorder columns by dragging headers and retain independent widths, order and sorting in each profile.
- Highlight table headers and display a short message beneath them when no rows are visible.

## 0.6.0 — Durable originals and isolated PDF rewriting

- Save independently verified, content-addressed original PDFs under backups before OCR and file transfers.
- Run text-layer changes only on isolated working copies; failed backends cannot partially overwrite the user's PDF.
- Keep original and validated output snapshots plus a durable rewrite intent before replacing a PDF.
- Recover interrupted replacement/SQLite commit windows automatically while retaining externally changed PDFs and never resurrecting externally deleted files.

## 0.5.1 — Automatically cancel interrupted transfers

- Cancel stuck transfers automatically when the original still matches its recorded hash, retaining different destination files untouched.
- Commit document paths, terminal journal outcomes and hash indexes in one SQLite transaction.
- Resolve failed transfer attempts immediately; staging cleanup no longer turns an already completed move into a failed document.

## 0.5.0 — File documents independently of OCR

- Allow explicit and batch filing without successful OCR, metadata, suggested names or completed analysis.
- Keep original filenames when no generated name exists; manual destination selection remains available.
- Retain hash verification, inbox containment, no-overwrite behavior, folder approval and pending-journal protections.
- Explain interrupted-operation blockers separately from OCR outcomes.

## 0.4.5 — Retry directly from OCR details

- Add Retry for failed processing and Retry OCR correction for fresh-OCR fallback directly above the saved page text.
- Refresh open OCR details from worker snapshots and display retry progress and errors in the dialog.
- Explicit retries check only the selected document's interrupted journal operations, using existing verified recovery rules; ambiguous operations remain blocked without overwriting files.
- Never reprocess a document whose interrupted move has already been safely finalized into the archive.

## 0.4.4 — Separate structured metadata windows

- Open structured metadata from the document context menu in a separate native window instead of a submenu.
- Display selectable, read-only formatted JSON with a persistent top-right Copy button that copies all metadata exactly.
- Reuse a window per document, refresh it with saved profile changes and support missing PDFs without opening the file.

## 0.4.3 — Automatic update restart

- Force-stop running ScanPilot process trees before building and again before deployment.
- Start the deployed application with --open only after the entire build/copy/package operation succeeds.
- Preserve configuration, database and edited prompts; warn that forced termination may interrupt active processing.

## 0.4.2 — Explain disabled move buttons

- Show disabled-hover tooltips with all active blockers: processing state, error recovery, missing destination, missing new-folder approval or application shutdown.
- Explain exactly where to approve proposed folders instead of leaving a disabled icon unexplained.

## 0.4.1 — Continuous GPU preview zoom

- Keep the current PDF texture visible and scale it immediately with a short smooth transition.
- Debounce sharper renders until zoom settles; reuse sharper textures when zooming out.
- Decode PNGs off the GUI thread and coalesce queued preview requests to the latest target.
- Cap render pixel budgets and accept useful in-flight results only for the current page; never show an old document on page switches.

## 0.4.0 — Confirmed table deletion and batch actions

- Add confirmed inbox-file recycling and separate database-only removal of history profiles, including batch deletion.
- Put row checkboxes in their own column with a filtered-visible master checkbox in both tables.
- Remove select/clear and batch-rename buttons; retain immediate dropdown renaming.
- Add a confirmed Move all action for ready inbox documents, independent of the current selection.
- Revalidate confirmed file identity and inbox membership before recycling; never delete PDFs when forgetting history.

## 0.3.0 — Responsive inbox and retained history

- Keep inbox membership tied to existing files in the configured input folder; retain other profiles in history.
- Share proportional, persistent table columns with read-only, selectable history rows.
- Add full-row context menus, populated-only value categories and manual folder selection inside New path.
- Use a single-line title/menu bar, immediate native dragging, edge resizing and File-menu index refresh.
- Persist PDF preview height and support Ctrl+wheel zoom.
- Retain the detailed automatic summary in SQLite; backfill older analyzed profiles automatically.
- Replace the plain move button with original archive artwork.
- Include the table-review foundation: immediate filename selection, explicit move actions, OCR dialogs and grouped copyable values.
- Discover installed models through Ollama and local manifests; select summary and question models independently.
- Store short and detailed summaries with independent copy buttons.
- Include German/English UI settings, explained settings and sharper PDF previews with selectable OCR overlays.
- Add bounded detached PDF snapshots and synthetic regression tests for table gestures, history, summaries and file freedom.

## 0.2.4 — Release moved PDFs

- Finalize Windows transfers with an atomic no-replace rename, consuming the temporary name rather than leaving a hardlink alias.
- Read PDF worker inputs as detached snapshots so preview/OCR never hold source PDFs open.
- Verify moved destinations can immediately be edited and deleted while retaining their database profiles.

## 0.2.3 — Project release discipline

- Persist project-specific versioning, verification, commit and push rules in AGENTS.md.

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

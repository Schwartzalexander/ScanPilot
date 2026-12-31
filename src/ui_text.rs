use std::cell::Cell;
thread_local! { static GERMAN: Cell<bool> = const { Cell::new(true) }; }
pub fn set_language(language: &str) {
    GERMAN.set(language == "de");
}
pub fn tr(text: &str) -> &str {
    let pair = match text {
        "Recipient rules (optional)" => {
            ("Empfängerregeln (optional)", "Recipient rules (optional)")
        }
        "Rules apply only to documents addressed to the selected person." => (
            "Regeln gelten nur für Dokumente, die an die jeweilige Person adressiert sind.",
            "Rules apply only to documents addressed to the selected person.",
        ),
        "Add new person…" => ("Neue Person hinzufügen…", "Add new person…"),
        "Special instructions for the LLM" => (
            "Besondere Anweisung für das LLM",
            "Special instructions for the LLM",
        ),
        "Edit person…" => ("Person bearbeiten…", "Edit person…"),
        "Delete person" => ("Person löschen", "Delete person"),
        "Confirm deletion" => ("Löschen bestätigen", "Confirm deletion"),
        "Delete person?" => ("Person löschen?", "Delete person?"),
        "Delete this person and their special instructions?" => (
            "Diese Person und ihre besonderen Anweisungen löschen?",
            "Delete this person and their special instructions?",
        ),
        "Select a person to edit their rules." => (
            "Eine Person auswählen, um ihre Regeln zu bearbeiten.",
            "Select a person to edit their rules.",
        ),
        "First name" => ("Vorname", "First name"),
        "Last name" => ("Nachname", "Last name"),
        "Enter valid first and last names." => (
            "Bitte gültigen Vor- und Nachnamen eingeben.",
            "Enter valid first and last names.",
        ),
        "Information" => ("Information", "Information"),
        "Close" => ("Schließen", "Close"),
        "Copy all text" => ("Gesamten Text kopieren", "Copy all text"),
        "Input folder profiles" => ("Eingangsordner-Profile", "Input folder profiles"),
        "Click a row to edit its profile in a separate window." => (
            "Zeile anklicken, um das Profil in einem eigenen Fenster zu bearbeiten.",
            "Click a row to edit its profile in a separate window.",
        ),
        "Add profile…" => ("Profil hinzufügen…", "Add profile…"),
        "Add EV charging invoices…" => (
            "E-Auto-Laderechnungen hinzufügen…",
            "Add EV charging invoices…",
        ),
        "EV charging invoices" => ("E-Auto-Laderechnungen", "EV charging invoices"),
        "Profile" => ("Profil", "Profile"),
        "Input folder" => ("Eingangsordner", "Input folder"),
        "Destination" => ("Zielordner", "Destination"),
        "Template" => ("Vorlage", "Template"),
        "Descriptive rules" => ("Beschreibende Regeln", "Descriptive rules"),
        "Yes" => ("Ja", "Yes"),
        "No" => ("Nein", "No"),
        "Process existing files" => ("Vorhandene Dateien verarbeiten", "Process existing files"),
        "Watch subdirectories" => ("Unterordner überwachen", "Watch subdirectories"),
        "Optional rules describing the complete filename for the model. Empty uses the filename template." => {
            (
                "Optionale Beschreibung des vollständigen Dateinamens für das Modell. Leer: Dateinamenvorlage verwenden.",
                "Optional rules describing the complete filename for the model. Empty uses the filename template.",
            )
        }
        "Determine archive subfolder" => (
            "Archiv-Unterordner ermitteln",
            "Determine archive subfolder",
        ),
        "Fixed target folder" => ("Fester Zielordner", "Fixed target folder"),
        "Folder profile" => ("Ordnerprofil", "Folder profile"),
        "Profile name" => ("Profilname", "Profile name"),
        "Perform OCR" => ("OCR durchführen", "Perform OCR"),
        "Reads embedded PDF text only. No OCR, AI correction or text-layer replacement." => (
            "Liest nur den eingebetteten PDF-Text. Keine OCR, KI-Korrektur oder Textschicht-Ersetzung.",
            "Reads embedded PDF text only. No OCR, AI correction or text-layer replacement.",
        ),
        "Moving still requires confirmation. No automatic filing." => (
            "Verschieben erfordert weiterhin eine Bestätigung. Keine automatische Ablage.",
            "Moving still requires confirmation. No automatic filing.",
        ),
        "Naming rules (optional)" => (
            "Beschreibendes Dateinamensschema (optional)",
            "Naming rules (optional)",
        ),
        "Describe the complete filename, including separators, date format, amounts and units. Blank uses the template below." => {
            (
                "Vollständigen Dateinamen mit Trennzeichen, Datumsformat, Beträgen und Einheiten beschreiben. Leer: Vorlage unten verwenden.",
                "Describe the complete filename, including separators, date format, amounts and units. Blank uses the template below.",
            )
        }
        "Maximum filename length" => ("Maximale Dateinamenlänge", "Maximum filename length"),
        "Alternative names" => ("Alternative Namen", "Alternative names"),
        "File settle time (seconds)" => (
            "Wartezeit nach Dateiänderung (Sekunden)",
            "File settle time (seconds)",
        ),
        "Excluded subtrees are not monitored or suggested as destinations for this profile." => (
            "Ausgeschlossene Teilbäume werden für dieses Profil weder überwacht noch als Ziel vorgeschlagen.",
            "Excluded subtrees are not monitored or suggested as destinations for this profile.",
        ),
        "Apply to settings draft" => (
            "In Einstellungsentwurf übernehmen",
            "Apply to settings draft",
        ),
        "Changes become active only after saving the main settings window." => (
            "Änderungen werden erst nach dem Speichern im Haupt-Einstellungsfenster aktiv.",
            "Changes become active only after saving the main settings window.",
        ),
        "Remove this profile (files and history are retained)" => (
            "Dieses Profil entfernen (Dateien und Verlauf bleiben erhalten)",
            "Remove this profile (files and history are retained)",
        ),
        "Remove profile" => ("Profil entfernen", "Remove profile"),
        "Archive roots are shared. Input exclusions and naming are configured per profile." => (
            "Archivstammordner gelten gemeinsam. Ausschlüsse und Dateinamen werden pro Profil festgelegt.",
            "Archive roots are shared. Input exclusions and naming are configured per profile.",
        ),
        "Defaults for new folder profiles. Edit existing profiles in Directories." => (
            "Standardwerte für neue Ordnerprofile. Bestehende Profile unter Ordner bearbeiten.",
            "Defaults for new folder profiles. Edit existing profiles in Directories.",
        ),
        "extracting_text" => ("PDF-Text auslesen", "Extracting PDF text"),
        "LLM provider" => ("KI-Anbieter", "LLM provider"),
        "Link your OpenAI account before saving ChatGPT settings." => (
            "Bitte vor dem Speichern der ChatGPT-Einstellungen deinen OpenAI-Account verknüpfen.",
            "Link your OpenAI account before saving ChatGPT settings.",
        ),
        "Local LLM" => ("Lokales LLM", "Local LLM"),
        "Connected to ChatGPT" => ("Mit ChatGPT verbunden", "Connected to ChatGPT"),
        "Not connected to ChatGPT" => ("Nicht mit ChatGPT verbunden", "Not connected to ChatGPT"),
        "Link OpenAI account…" => ("OpenAI-Account verknüpfen…", "Link OpenAI account…"),
        "Disconnect account" => ("Account trennen", "Disconnect account"),
        "Cancel sign-in" => ("Anmeldung abbrechen", "Cancel sign-in"),
        "Reload ChatGPT models" => ("ChatGPT-Modelle neu laden", "Reload ChatGPT models"),
        "Complete sign-in in your browser. Waiting for OpenAI…" => (
            "Bitte im Browser anmelden. Warte auf OpenAI…",
            "Complete sign-in in your browser. Waiting for OpenAI…",
        ),
        "Reasoning level" => ("Reasoning-Stufe", "Reasoning level"),
        "No configurable reasoning" => (
            "Keine einstellbare Reasoning-Stufe",
            "No configurable reasoning",
        ),
        "Select a supported reasoning level." => (
            "Bitte eine unterstützte Reasoning-Stufe wählen.",
            "Select a supported reasoning level.",
        ),
        "Load models to select supported reasoning levels." => (
            "Modelle laden, um unterstützte Reasoning-Stufen auszuwählen.",
            "Load models to select supported reasoning levels.",
        ),
        "Request timeout (seconds)" => (
            "Zeitlimit pro Anfrage (Sekunden)",
            "Request timeout (seconds)",
        ),
        "Model context tokens" => ("Modellkontext (Tokens)", "Model context tokens"),
        "Output validation retries" => (
            "Wiederholungen bei ungültiger Ausgabe",
            "Output validation retries",
        ),
        "ChatGPT sends document text, directory candidates and optional page images to OpenAI. Usage counts against your ChatGPT plan." => {
            (
                "ChatGPT sendet Dokumenttexte, vorgeschlagene Verzeichnispfade und optional Seitenbilder an OpenAI. Die Nutzung zählt gegen die Limits deines ChatGPT-Tarifs.",
                "ChatGPT sends document text, directory candidates and optional page images to OpenAI. Usage counts against your ChatGPT plan.",
            )
        }
        "Account actions apply immediately. Credentials are stored in Windows, not in portable configuration. No automatic cloud fallback." => {
            (
                "Account-Aktionen gelten sofort. Zugangsdaten werden in Windows gespeichert, nicht in der portablen Konfiguration. Kein automatischer Cloud-Fallback.",
                "Account actions apply immediately. Credentials are stored in Windows, not in portable configuration. No automatic cloud fallback.",
            )
        }
        "Blank task models use the analysis model; reasoning is configured separately for each task." => {
            (
                "Leere Aufgabenmodelle verwenden das Analysemodell; die Reasoning-Stufe wird je Aufgabe separat festgelegt.",
                "Blank task models use the analysis model; reasoning is configured separately for each task.",
            )
        }
        "Codex does not provide embeddings. Directory retrieval uses local lexical matching; saved Ollama embedding settings are retained." => {
            (
                "Codex bietet keine Embeddings. Die Verzeichnissuche verwendet lokalen Textabgleich; gespeicherte Ollama-Embedding-Einstellungen bleiben erhalten.",
                "Codex does not provide embeddings. Directory retrieval uses local lexical matching; saved Ollama embedding settings are retained.",
            )
        }
        "Monitoring is gated until setup is completed. Choose an inbox, archive roots and an analysis model." => {
            (
                "Die Überwachung startet erst nach der Einrichtung. Bitte Posteingang, Archivverzeichnisse und ein Analysemodell auswählen.",
                "Monitoring is gated until setup is completed. Choose an inbox, archive roots and an analysis model.",
            )
        }
        "File" => ("Datei", "File"),
        "Settings" => ("Einstellungen", "Settings"),
        "Exit" => ("Beenden", "Exit"),
        "Inbox" => ("Posteingang", "Inbox"),
        "History" => ("Verlauf", "History"),
        "Archive" => ("Archiv", "Archive"),
        "Filter archive…" => ("Archiv filtern…", "Filter archive…"),
        "About" => ("Über", "About"),
        "About ScanPilot" => ("Über ScanPilot", "About ScanPilot"),
        "Close window" => ("Fenster schließen", "Close window"),
        "Maximize window" => ("Fenster maximieren", "Maximize window"),
        "Restore window" => ("Fenster wiederherstellen", "Restore window"),
        "Minimize window" => ("Fenster minimieren", "Minimize window"),
        "Monitoring paused — click to resume" => (
            "Pause aktiv — klicken zum Fortsetzen",
            "Monitoring paused — click to resume",
        ),
        "Monitoring active — click to pause" => (
            "Überwachung aktiv — klicken zum Pausieren",
            "Monitoring active — click to pause",
        ),
        "Test mode" => ("Testmodus", "Test mode"),
        "Pause" => ("Pausieren", "Pause"),
        "Resume" => ("Fortsetzen", "Resume"),
        "Refresh index" => ("Index aktualisieren", "Refresh index"),
        "Open inbox folder" => ("Posteingangsordner öffnen", "Open inbox folder"),
        "Document inbox" => ("Dokumenteneingang", "Document inbox"),
        "Search name, path, metadata…" => (
            "Name, Pfad oder Metadaten suchen…",
            "Search name, path, metadata…",
        ),
        "Original filename" => ("Original-Dateiname", "Original filename"),
        "Creation date" => ("Erstellungsdatum", "Creation date"),
        "Close PDF preview" => ("PDF-Vorschau schließen", "Close PDF preview"),
        "No archive entries." => ("Archiv ist leer.", "No archive entries."),
        "No documents in the inbox." => ("Posteingang ist leer.", "No documents in the inbox."),
        "Click to sort; drag to reorder columns" => (
            "Klicken zum Sortieren; ziehen zum Umordnen der Spalten",
            "Click to sort; drag to reorder columns",
        ),
        "New filename" => ("Neuer Dateiname", "New filename"),
        "Suggested path" => ("Vorgeschlagener Pfad", "Suggested path"),
        "New path" => ("Neuer Pfad", "New path"),
        "Move" => ("Verschieben", "Move"),
        "Create folder" => ("Ordner erstellen", "Create folder"),
        "Explicitly approve creating the suggested folder." => (
            "Erstellung des vorgeschlagenen neuen Ordners ausdrücklich erlauben.",
            "Explicitly approve creating the suggested folder.",
        ),
        "Move to archive" => ("Ins Archiv verschieben", "Move to archive"),
        "ScanPilot checks the interrupted transfer automatically. Existing file versions are retained without overwriting them." => {
            (
                "ScanPilot prüft den unterbrochenen Verschiebevorgang automatisch. Vorhandene Dateiversionen bleiben erhalten und werden nicht überschrieben.",
                "ScanPilot checks the interrupted transfer automatically. Existing file versions are retained without overwriting them.",
            )
        }
        "Automatic recovery has not completed yet. Existing file versions are being kept safely." => {
            (
                "Die automatische Wiederherstellung konnte noch nicht abgeschlossen werden. Vorhandene Dateiversionen bleiben sicher erhalten.",
                "Automatic recovery has not completed yet. Existing file versions are being kept safely.",
            )
        }
        "An interrupted filesystem operation requires manual recovery. Source files have been retained where possible." => {
            (
                "Ein vorheriger Dateivorgang ist noch nicht abgeschlossen. ScanPilot versucht eine sichere Wiederherstellung; vorhandene Dateiversionen werden dabei nicht überschrieben.",
                "A previous file transfer is unfinished. ScanPilot attempts safe recovery without overwriting existing file versions.",
            )
        }
        "Original PDF backups and recovery checkpoints are retained in ScanPilot's backup folder." => {
            (
                "Original-PDF-Sicherungen und Wiederherstellungsstände bleiben im Sicherungsordner von ScanPilot erhalten.",
                "Original PDF backups and recovery checkpoints are retained in ScanPilot's backup folder.",
            )
        }
        "PDF text replacement was rolled back automatically. The original PDF and its backup are intact." => {
            (
                "Die PDF-Textänderung wurde automatisch zurückgenommen. Original-PDF und Sicherungskopie sind unverändert erhalten.",
                "PDF text replacement was rolled back automatically. The original PDF and its backup are intact.",
            )
        }
        "The PDF changed outside ScanPilot. Those changes were kept; an original backup remains available." => {
            (
                "Die PDF wurde außerhalb von ScanPilot geändert. Diese Änderungen bleiben erhalten; eine Sicherung des Originals ist vorhanden.",
                "The PDF changed outside ScanPilot. Those changes were kept; an original backup remains available.",
            )
        }
        "The PDF was moved or deleted outside ScanPilot. It was not recreated; an original backup remains available." => {
            (
                "Die PDF wurde außerhalb von ScanPilot verschoben oder gelöscht. Sie wurde nicht erneut angelegt; eine Sicherung des Originals ist vorhanden.",
                "The PDF was moved or deleted outside ScanPilot. It was not recreated; an original backup remains available.",
            )
        }
        "An interrupted transfer was cancelled automatically. The unchanged original was retained; any existing destination file was left untouched." => {
            (
                "Ein unterbrochener Verschiebevorgang wurde automatisch zurückgenommen. Das unveränderte Original ist erhalten; eine vorhandene Zieldatei wurde nicht verändert.",
                "An interrupted transfer was cancelled automatically. The unchanged original was retained; any existing destination file was left untouched.",
            )
        }
        "Document cannot be moved" => (
            "Dokument kann nicht verschoben werden",
            "Document cannot be moved",
        ),
        "An interrupted file operation must be resolved first. Open OCR details and choose Retry." => {
            (
                "Ein unterbrochener Dateivorgang muss zuerst geklärt werden. Öffne die OCR-Details und wähle „Erneut versuchen“.",
                "An interrupted file operation must be resolved first. Open OCR details and choose Retry.",
            )
        }
        "No inbox documents are available to move." => (
            "Es sind keine Dokumente im Posteingang zum Verschieben vorhanden.",
            "No inbox documents are available to move.",
        ),
        "OCR is not required for moving. The plan includes inbox documents even if OCR failed. Choose a destination for each document before confirming." => {
            (
                "Zum Verschieben ist keine erfolgreiche OCR nötig. Der Plan enthält auch Dokumente mit fehlgeschlagener OCR. Wähle vor dem Bestätigen für jedes Dokument einen Zielordner.",
                "OCR is not required for moving. The plan includes inbox documents even if OCR failed. Choose a destination for each document before confirming.",
            )
        }
        "Document is not ready to move" => (
            "Dokument ist noch nicht ablagebereit",
            "Document is not ready to move",
        ),
        "The application is closing; no more files can be moved." => (
            "Die Anwendung wird beendet; Dateien können nicht mehr verschoben werden.",
            "The application is closing; no more files can be moved.",
        ),
        "Open OCR details to review the error and retry processing." => (
            "Öffne die OCR-Details, um den Fehler zu prüfen und die Verarbeitung erneut zu starten.",
            "Open OCR details to review the error and retry processing.",
        ),
        "Choose a destination in the New path dropdown." => (
            "Wähle im Dropdown „Neuer Pfad“ einen Zielordner aus.",
            "Choose a destination in the New path dropdown.",
        ),
        "Approve the new folder first: enable Create folder in the New path dropdown." => (
            "Der neue Ordner muss zuerst bestätigt werden: Aktiviere „Ordner erstellen“ im Dropdown „Neuer Pfad“.",
            "Approve the new folder first: enable Create folder in the New path dropdown.",
        ),
        "Select visible" => ("Sichtbare auswählen", "Select visible"),
        "Clear" => ("Auswahl aufheben", "Clear"),
        "Batch file…" => ("Auswahl ablegen…", "Batch file…"),
        "Batch rename…" => ("Auswahl umbenennen…", "Batch rename…"),
        "Move all…" => ("Alle verschieben…", "Move all…"),
        "Delete selected…" => ("Auswahl löschen…", "Delete selected…"),
        "Delete file…" => ("Datei löschen…", "Delete file…"),
        "Remove history entry…" => ("Verlaufseintrag löschen…", "Remove history entry…"),
        "Remove history entries?" => ("Verlaufseinträge löschen?", "Remove history entries?"),
        "Delete inbox files?" => ("Dateien im Posteingang löschen?", "Delete inbox files?"),
        "Selected entries" => ("Ausgewählte Einträge", "Selected entries"),
        "Confirm: remove entries only" => (
            "Bestätigen: nur Einträge löschen",
            "Confirm: remove entries only",
        ),
        "Select or clear all visible rows" => (
            "Alle sichtbaren Zeilen auswählen oder abwählen",
            "Select or clear all visible rows",
        ),
        "No ready documents are available to move." => (
            "Es sind keine ablagebereiten Dokumente zum Verschieben vorhanden.",
            "No ready documents are available to move.",
        ),
        "Only ready inbox documents are included. Documents without a destination must be configured before confirmation; other documents remain in the inbox." => {
            (
                "Der Plan enthält alle ablagebereiten Dokumente im Posteingang. Fehlende Ziele müssen vor der Bestätigung gewählt werden; andere Dokumente bleiben im Posteingang.",
                "Only ready inbox documents are included. Documents without a destination must be configured before confirmation; other documents remain in the inbox.",
            )
        }
        "Only the selected database entries, saved OCR, summaries, chats and completed operation history will be removed. The PDF files will NOT be changed or deleted. This cannot be undone." => {
            (
                "Nur die ausgewählten Datenbankeinträge mit gespeicherter OCR, Zusammenfassungen, Chats und abgeschlossenen Dateivorgängen werden gelöscht. Die PDF-Dateien werden NICHT verändert oder gelöscht. Dies kann nicht rückgängig gemacht werden.",
                "Only the selected database entries, saved OCR, summaries, chats and completed operation history will be removed. The PDF files will NOT be changed or deleted. This cannot be undone.",
            )
        }
        "The selected PDFs will be moved from the inbox to the Windows Recycle Bin. Their saved OCR, summaries and chats remain in history. Restore files using the Recycle Bin if needed." => {
            (
                "Die ausgewählten PDFs werden aus dem Posteingang in den Windows-Papierkorb verschoben. Gespeicherte OCR, Zusammenfassungen und Chats bleiben im Verlauf erhalten. Bei Bedarf können die Dateien über den Papierkorb wiederhergestellt werden.",
                "The selected PDFs will be moved from the inbox to the Windows Recycle Bin. Their saved OCR, summaries and chats remain in history. Restore files using the Recycle Bin if needed.",
            )
        }
        "All" => ("Alle", "All"),
        "Newest" => ("Neueste zuerst", "Newest"),
        "Oldest" => ("Älteste zuerst", "Oldest"),
        "Filename" => ("Dateiname", "Filename"),
        "Status" => ("Status", "Status"),
        "done" => ("fertig", "done"),
        "Importing" => ("Importieren", "Importing"),
        "Reading text" => ("Text auslesen", "Reading text"),
        "Updating PDF" => ("PDF aktualisieren", "Updating PDF"),
        "Renaming" => ("Umbenennen", "Renaming"),
        "Finding folder" => ("Zielordner suchen", "Finding folder"),
        "Retry pending" => ("Wiederholung geplant", "Retry pending"),
        "File missing" => ("Datei fehlt", "File missing"),
        "Review needed" => ("Prüfung nötig", "Review needed"),
        "The document is waiting for processing to start." => (
            "Das Dokument wartet darauf, dass die Verarbeitung beginnt.",
            "The document is waiting for processing to start.",
        ),
        "The PDF is being imported into the input folder." => (
            "Die PDF wird in den Eingangsordner importiert.",
            "The PDF is being imported into the input folder.",
        ),
        "Text is being recognized from the PDF pages using local OCR." => (
            "Der Text auf den PDF-Seiten wird mit lokaler OCR erkannt.",
            "Text is being recognized from the PDF pages using local OCR.",
        ),
        "Embedded text is being extracted from the digital PDF without OCR." => (
            "Der eingebettete Text der digitalen PDF wird ohne OCR ausgelesen.",
            "Embedded text is being extracted from the digital PDF without OCR.",
        ),
        "AI is checking and correcting the recognized text against the PDF pages." => (
            "Die KI prüft und korrigiert den erkannten Text anhand der PDF-Seiten.",
            "AI is checking and correcting the recognized text against the PDF pages.",
        ),
        "The model is extracting document information and generating filename suggestions." => (
            "Das Modell ermittelt die Dokumentinformationen und erstellt Vorschläge für den Dateinamen.",
            "The model is extracting document information and generating filename suggestions.",
        ),
        "The recognized text layer is being written into a protected working copy of the PDF." => (
            "Die erkannte Textebene wird in eine abgesicherte Arbeitskopie der PDF geschrieben.",
            "The recognized text layer is being written into a protected working copy of the PDF.",
        ),
        "The validated filename is being applied in the input folder with collision protection." => {
            (
                "Der geprüfte Dateiname wird im Eingangsordner angewendet. Vorhandene Dateien werden nicht überschrieben.",
                "The validated filename is being applied in the input folder with collision protection.",
            )
        }
        "Archive folders are being evaluated to determine a suitable destination." => (
            "Die Archivordner werden ausgewertet, um einen passenden Zielordner zu ermitteln.",
            "Archive folders are being evaluated to determine a suitable destination.",
        ),
        "Processing is complete. A duplicate was found; review it before moving the document." => (
            "Die Verarbeitung ist abgeschlossen. Ein Duplikat wurde gefunden; bitte vor dem Verschieben prüfen.",
            "Processing is complete. A duplicate was found; review it before moving the document.",
        ),
        "Processing is complete. Review the filename and destination; moving still requires your confirmation." => {
            (
                "Die Verarbeitung ist abgeschlossen. Bitte Dateiname und Zielordner prüfen; das Verschieben erfordert weiterhin deine Bestätigung.",
                "Processing is complete. Review the filename and destination; moving still requires your confirmation.",
            )
        }
        "Processing encountered a problem. An automatic retry is scheduled." => (
            "Bei der Verarbeitung ist ein Problem aufgetreten. Eine automatische Wiederholung ist geplant.",
            "Processing encountered a problem. An automatic retry is scheduled.",
        ),
        "Processing failed. Review the error and retry when the problem is resolved." => (
            "Die Verarbeitung ist fehlgeschlagen. Bitte den Fehler prüfen und nach dessen Behebung erneut versuchen.",
            "Processing failed. Review the error and retry when the problem is resolved.",
        ),
        "The PDF can no longer be found at its saved location." => (
            "Die PDF wurde am gespeicherten Dateipfad nicht mehr gefunden.",
            "The PDF can no longer be found at its saved location.",
        ),
        "Processing finished with a problem. Review the details before moving the document." => (
            "Die Verarbeitung wurde mit einem Problem beendet. Bitte die Details vor dem Verschieben prüfen.",
            "Processing finished with a problem. Review the details before moving the document.",
        ),
        "Review the document details for its current processing state." => (
            "Bitte die Dokumentdetails zum aktuellen Verarbeitungszustand prüfen.",
            "Review the document details for its current processing state.",
        ),
        "ready_to_file" => ("Ablagebereit", "Ready"),
        "queued" => ("Warteschlange", "Queued"),
        "ocr" => ("Texterkennung", "Text recognition"),
        "correcting" => ("Korrektur", "Correcting"),
        "analyzing" => ("Analyse", "Analyzing"),
        "duplicate" => ("Duplikat", "Duplicate"),
        "failed" => ("Fehlgeschlagen", "Failed"),
        "retry_pending" => ("Wiederholung geplant", "Retry pending"),
        "filed" => ("Archiviert", "Archived"),
        "Pending" => ("Ausstehend", "Pending"),
        "Fallback" => ("Frische OCR", "Fresh OCR"),
        "Available" => ("Verfügbar", "Available"),
        "Show OCR details" => ("OCR-Details anzeigen", "Show OCR details"),
        "OCR details" => ("OCR-Details", "OCR details"),
        "Corrected text" => ("Korrigierter Text", "Corrected text"),
        "Fresh OCR" => ("Frische Texterkennung", "Fresh OCR"),
        "Short summary" => ("Kurze Zusammenfassung", "Short summary"),
        "Detailed summary" => ("Ausführliche Zusammenfassung", "Detailed summary"),
        "Detailed summary is being generated…" => (
            "Ausführliche Zusammenfassung wird erstellt…",
            "Detailed summary is being generated…",
        ),
        "Copy" | "Kopieren" => ("Kopieren", "Copy"),
        "Zusammenfassung anzeigen" => ("Zusammenfassungen anzeigen", "Show summaries"),
        "Fragen stellen" => ("Fragen stellen", "Ask questions"),
        "Werte kopieren" => ("Werte kopieren", "Copy values"),
        "Email" => ("E-Mail", "Email"),
        "Phone numbers" => ("Telefonnummern", "Phone numbers"),
        "Addresses" => ("Adressen", "Addresses"),
        "Codes" => ("Codes", "Codes"),
        "No saved values" | "Keine gespeicherten Werte vorhanden" => {
            ("Keine gespeicherten Werte vorhanden", "No saved values")
        }
        "Open PDF" => ("PDF öffnen", "Open PDF"),
        "Open containing folder" => ("Enthaltenden Ordner öffnen", "Open containing folder"),
        "Choose custom path…" => ("Eigenen Pfad wählen…", "Choose custom path…"),
        "Choose a folder…" => ("Ordner auswählen…", "Choose a folder…"),
        "Open destination" => ("Zielordner öffnen", "Open destination"),
        "Structured metadata" => ("Strukturierte Metadaten", "Structured metadata"),
        "No saved metadata available." => (
            "Keine gespeicherten Metadaten vorhanden.",
            "No saved metadata available.",
        ),
        "Retry" => ("Erneut versuchen", "Retry"),
        "Retry OCR correction" => ("OCR-Korrektur wiederholen", "Retry OCR correction"),
        "Retry requested…" => ("Wiederholung angefordert…", "Retry requested…"),
        "The application is closing." => {
            ("Die Anwendung wird beendet.", "The application is closing.")
        }
        "Background worker is no longer available." => (
            "Der Hintergrundprozess ist nicht mehr verfügbar.",
            "Background worker is no longer available.",
        ),
        "Processing or retry is already pending." => (
            "Die Verarbeitung oder Wiederholung läuft bereits bzw. ist vorgemerkt.",
            "Processing or retry is already pending.",
        ),
        "Retry is only available for existing files in the inbox." => (
            "Eine Wiederholung ist nur für vorhandene Dateien im Posteingang möglich.",
            "Retry is only available for existing files in the inbox.",
        ),
        "Retry the interrupted file operation first." => (
            "Wiederhole zuerst den unterbrochenen Dateivorgang über „Erneut versuchen“.",
            "Retry the interrupted file operation first.",
        ),
        "Repeat AI correction using the saved fresh OCR; derived metadata and suggestions will be regenerated." => {
            (
                "KI-Korrektur mit der gespeicherten frischen OCR wiederholen; Metadaten und Vorschläge werden anschließend neu erzeugt.",
                "Repeat AI correction using the saved fresh OCR; derived metadata and suggestions will be regenerated.",
            )
        }
        "Retry first checks this document's interrupted file operation. Only unambiguous journal-backed recovery is automatic; ambiguous files remain untouched." => {
            (
                "„Erneut versuchen“ prüft zuerst den unterbrochenen Dateivorgang dieses Dokuments. Nur eindeutige, durch das Journal belegte Vorgänge werden automatisch wiederhergestellt; uneindeutige Dateien bleiben unverändert.",
                "Retry first checks this document's interrupted file operation. Only unambiguous journal-backed recovery is automatic; ambiguous files remain untouched.",
            )
        }
        "Continue with fresh OCR" => ("Mit frischer OCR fortfahren", "Continue with fresh OCR"),
        "Duplicate matches" => ("Gefundene Duplikate", "Duplicate matches"),
        "Move duplicate to Recycle Bin…" => (
            "Duplikat in den Papierkorb verschieben…",
            "Move duplicate to Recycle Bin…",
        ),
        "PDF preview" => ("PDF-Vorschau", "PDF preview"),
        "No document selected." => ("Kein Dokument ausgewählt.", "No document selected."),
        "Previous" => ("Zurück", "Previous"),
        "Next" => ("Weiter", "Next"),
        "Page" => ("Seite", "Page"),
        "Actual" => ("Originalgröße", "Actual"),
        "Fit width" => ("Seitenbreite", "Fit width"),
        "Fit page" => ("Ganze Seite", "Fit page"),
        "Rendering page…" => ("Seite wird gerendert…", "Rendering page…"),
        "General" => ("Allgemein", "General"),
        "Directories" => ("Ordner", "Directories"),
        "Naming" => ("Dateinamen", "Naming"),
        "Naming defaults for new profiles" => (
            "Dateinamen – Standardwerte für neue Profile",
            "Filenames – Defaults for new profiles",
        ),
        "OCR & Text Processing" => ("OCR und Textverarbeitung", "OCR & Text Processing"),
        "Notifications" => ("Benachrichtigungen", "Notifications"),
        "Indexing" => ("Indizierung", "Indexing"),
        "Advanced" => ("Erweitert", "Advanced"),
        "Prompts" => ("KI-Anweisungen", "Prompts"),
        "Categorized settings" => ("Einstellungskategorien", "Categorized settings"),
        "Full TOML editor" => ("TOML-Editor", "Full TOML editor"),
        "Validate and save" => ("Prüfen und speichern", "Validate and save"),
        "Validate and complete setup" => (
            "Prüfen und Einrichtung abschließen",
            "Validate and complete setup",
        ),
        "Cancel" => ("Abbrechen", "Cancel"),
        "Test draft with sample PDF…" => (
            "Entwurf mit Beispiel-PDF testen…",
            "Test draft with sample PDF…",
        ),
        "Analysis model" => ("Modell für Analyse und Ablage", "Analysis model"),
        "Summary model" => ("Modell für Zusammenfassungen", "Summary model"),
        "Question model" => ("Modell für Fragen", "Question model"),
        "Correction model (blank = analysis)" => ("Modell für OCR-Korrektur", "Correction model"),
        "Embedding model (optional)" => (
            "Modell für Embeddings (optional)",
            "Embedding model (optional)",
        ),
        "Use analysis model / none" => (
            "Analysemodell verwenden / keines",
            "Use analysis model / none",
        ),
        "Not discovered" => ("Nicht erkannt", "Not discovered"),
        "Select an installed model for this job. Empty selections use the analysis model, except embeddings." => {
            (
                "Installiertes Modell für diese Aufgabe. Ohne Auswahl wird das Analysemodell verwendet; Embeddings bleiben deaktiviert.",
                "Select an installed model for this job. Empty selections use the analysis model, except embeddings.",
            )
        }
        "Test connection / discover models" => (
            "Verbindung prüfen und Modelle laden",
            "Test connection / discover models",
        ),
        "Ollama base URL" => ("Ollama-Serveradresse", "Ollama base URL"),
        "Model storage directory" => ("Modellordner", "Model storage directory"),
        "Ollama executable" => ("Ollama-Programm", "Ollama executable"),
        "Choose executable…" => ("Programm auswählen…", "Choose executable…"),
        "Scan inbox" => ("Scan-Posteingang", "Scan inbox"),
        "Archive roots" => ("Archiv-Stammordner", "Archive roots"),
        "Excluded folders" => ("Ausgeschlossene Ordner", "Excluded folders"),
        "Browse…" => ("Durchsuchen…", "Browse…"),
        "Remove" => ("Entfernen", "Remove"),
        "Add folder…" => ("Ordner hinzufügen…", "Add folder…"),
        "Filename template" => ("Dateinamenvorlage", "Filename template"),
        "Date format" => ("Datumsformat", "Date format"),
        "OCR language codes (for example deu+eng)" => (
            "OCR-Sprachen (z. B. deu+eng)",
            "OCR language codes (for example deu+eng)",
        ),
        "Rebuild directory index" => ("Ordnerindex neu aufbauen", "Rebuild directory index"),
        "Scan archive PDF hashes" => (
            "Archiv auf identische PDFs prüfen",
            "Scan archive PDF hashes",
        ),
        "system" => ("System", "System"),
        "light" => ("Hell", "Light"),
        "dark" => ("Dunkel", "Dark"),
        "Operation history" => ("Verlauf", "Operation history"),
        "Saved documents" => ("Gespeicherte Dokumente", "Saved documents"),
        "Operations" => ("Dateivorgänge", "Operations"),
        "Review document" => ("Dokument anzeigen", "Review document"),
        "Filter history…" => ("Verlauf filtern…", "Filter history…"),
        "Undo" => ("Rückgängig", "Undo"),
        "Recover to…" => ("Wiederherstellen nach…", "Recover to…"),
        "Monitoring active" => ("Überwachung aktiv", "Monitoring active"),
        "Monitoring paused" => ("Überwachung pausiert", "Monitoring paused"),
        "Setup required — monitoring disabled" => (
            "Einrichtung erforderlich – Überwachung deaktiviert",
            "Setup required — monitoring disabled",
        ),
        "documents" => ("Dokumente", "documents"),
        "ready" => ("ablagebereit", "ready"),
        "directories" => ("Ordner", "directories"),
        "Dismiss" => ("Schließen", "Dismiss"),
        "Zusammenfassungen" => ("Zusammenfassungen", "Summaries"),
        "Wird geladen / beantwortet…" => ("Wird geladen / beantwortet…", "Loading / answering…"),
        "Ready for your question" => ("Bereit für Ihre Frage", "Ready for your question"),
        "Loading saved conversation — you can already send a question" => (
            "Verlauf wird geladen – Sie können Ihre Frage bereits senden",
            "Loading saved conversation — you can already send a question",
        ),
        "Question submitted — preparing context…" => (
            "Frage übermittelt – Kontext wird vorbereitet…",
            "Question submitted — preparing context…",
        ),
        "Loading saved document text…" => (
            "Gespeicherter Dokumenttext wird geladen…",
            "Loading saved document text…",
        ),
        "No saved text: running local OCR…" => (
            "Kein gespeicherter Text: lokale OCR läuft…",
            "No saved text: running local OCR…",
        ),
        "Saving recognized document text…" => (
            "Erkannter Dokumenttext wird gespeichert…",
            "Saving recognized document text…",
        ),
        "Preparing question and saved text…" => (
            "Frage und gespeicherter Text werden vorbereitet…",
            "Preparing question and saved text…",
        ),
        "Sending text context / waiting for model answer…" => (
            "Textkontext senden / auf Modellantwort warten…",
            "Sending text context / waiting for model answer…",
        ),
        "Saving answer…" => ("Antwort wird gespeichert…", "Saving answer…"),
        "Frage, Erklärung oder Handlungsmöglichkeiten…" => (
            "Frage, Erklärung oder Handlungsmöglichkeiten…",
            "Question, explanation or possible next steps…",
        ),
        "Web research for questions when appropriate" => (
            "Webrecherche für Fragen bei Bedarf",
            "Web research for questions when appropriate",
        ),
        "ChatGPT may search public topics via OpenAI. Search terms are sent to the search service. Other document tasks do not use web search." => {
            (
                "ChatGPT darf öffentliche Themen über OpenAI recherchieren. Suchbegriffe werden an den Suchdienst gesendet. Andere Dokumentaufgaben nutzen keine Webrecherche.",
                "ChatGPT may search public topics via OpenAI. Search terms are sent to the search service. Other document tasks do not use web search.",
            )
        }
        "Ergänzende Erklärungen und Handlungsmöglichkeiten sind möglich. ChatGPT kann bei aktivierter Webrecherche öffentliche Quellen hinzuziehen; Ollama nutzt nur Allgemeinwissen ohne Aktualitätsprüfung." => {
            (
                "Ergänzende Erklärungen und Handlungsmöglichkeiten sind möglich. ChatGPT kann bei aktivierter Webrecherche öffentliche Quellen hinzuziehen; Ollama nutzt nur Allgemeinwissen ohne Aktualitätsprüfung.",
                "Ask for explanations and possible next steps beyond the document. ChatGPT can consult public sources when web research is enabled; Ollama uses general knowledge without checking current accuracy.",
            )
        }
        "Strg+Enter sendet die Frage" => (
            "Strg+Enter sendet die Frage",
            "Ctrl+Enter sends the question",
        ),
        "Senden" => ("Senden", "Send"),
        "Sie" => ("Sie", "You"),
        "Assistent" => ("Assistent", "Assistant"),
        "Anwendung wird beendet – keine weiteren Fragen möglich." => (
            "Anwendung wird beendet – keine weiteren Fragen möglich.",
            "Application is closing — no further questions can be sent.",
        ),
        "Antworten verwenden gespeicherte OCR und Zusammenfassung, auch ohne PDF. Bei langen Dokumenten können relevante Auszüge statt des gesamten Texts verwendet werden." => {
            (
                "Antworten verwenden gespeicherte OCR und Zusammenfassung, auch ohne PDF. Bei langen Dokumenten können relevante Auszüge statt des gesamten Texts verwendet werden.",
                "Answers use saved OCR and summaries, even without the PDF. For long documents, relevant excerpts may be used instead of the full text.",
            )
        }
        "Der Verlauf wird gespeichert; Antworten können Fehler enthalten." => (
            "Der Verlauf wird gespeichert; Antworten können Fehler enthalten.",
            "Conversation history is saved; answers may contain errors.",
        ),
        "Ressourcengrenze: maximal 1000 gespeicherte Werte je Dokument." => (
            "Ressourcengrenze: maximal 1000 gespeicherte Werte je Dokument.",
            "Resource limit: at most 1,000 saved values per document.",
        ),
        "Keine gespeicherte Zusammenfassung vorhanden." => (
            "Keine gespeicherte Zusammenfassung vorhanden.",
            "No saved summary available.",
        ),
        "Welcome to ScanPilot — setup required" => (
            "Willkommen bei ScanPilot – Einrichtung erforderlich",
            "Welcome to ScanPilot — setup required",
        ),
        "Monitoring is gated until setup is completed. Choose an inbox, archive roots and an installed Ollama model." => {
            (
                "Die Überwachung beginnt erst nach der Einrichtung. Bitte Posteingang, Archiv-Stammordner und ein installiertes Ollama-Modell auswählen.",
                "Monitoring is gated until setup is completed. Choose an inbox, archive roots and an installed Ollama model.",
            )
        }
        "Settings apply to future jobs. Existing jobs retain their safe stage boundaries." => (
            "Einstellungen gelten für künftige Aufgaben. Laufende Aufgaben werden nur an sicheren Abschnittsgrenzen umgestellt.",
            "Settings apply to future jobs. Existing jobs retain their safe stage boundaries.",
        ),
        "Tests the draft URL without enabling inbox processing." => (
            "Prüft die eingegebene Adresse, ohne die Verarbeitung zu aktivieren.",
            "Tests the draft URL without enabling inbox processing.",
        ),
        "Local or private LAN Ollama server, including port. No cloud endpoints." => (
            "Lokaler Ollama-Server oder Server im privaten Netzwerk, einschließlich Port. Keine Cloud-Dienste.",
            "Local or private LAN Ollama server, including port. No cloud endpoints.",
        ),
        "Path to the local Ollama executable. Does not install or download models." => (
            "Pfad zur lokalen Ollama-Programmdatei. Installiert oder lädt keine Modelle.",
            "Path to the local Ollama executable. Does not install or download models.",
        ),
        "Combine placeholders with literal text to build filenames." => (
            "Platzhalter und festen Text zur Bildung der Dateinamen kombinieren.",
            "Combine placeholders with literal text to build filenames.",
        ),
        "Date pattern, for example yyyy-MM-dd." => (
            "Datumsformat, zum Beispiel yyyy-MM-dd.",
            "Date pattern, for example yyyy-MM-dd.",
        ),
        "Select a document to preview its filename using these settings." => (
            "Ein Dokument auswählen, um den Dateinamen mit diesen Einstellungen zu prüfen.",
            "Select a document to preview its filename using these settings.",
        ),
        "Correction can change digits and identifiers incorrectly. Always compare against the visible scan." => {
            (
                "Die KI-Korrektur kann Zahlen und Kennungen verfälschen. Immer mit dem sichtbaren Scan vergleichen.",
                "Correction can change digits and identifiers incorrectly. Always compare against the visible scan.",
            )
        }
        "Text-layer replacement permanently removes old OCR, is not undoable, and is refused for unsafe PDFs." => {
            (
                "Das Ersetzen der Textebene entfernt alte OCR dauerhaft und ist nicht rückgängig zu machen. Bei unsicheren PDFs wird es abgelehnt.",
                "Text-layer replacement permanently removes old OCR, is not undoable, and is refused for unsafe PDFs.",
            )
        }
        "Installed Tesseract language codes, separated by +. Independent of the interface language." => {
            (
                "Installierte Tesseract-Sprachcodes, getrennt durch +. Unabhängig von der Oberflächensprache.",
                "Installed Tesseract language codes, separated by +. Independent of the interface language.",
            )
        }
        "Directory classification reads folder paths only. Optional hash scan reads PDF bytes locally, without LLM calls." => {
            (
                "Die Ordnerklassifizierung liest nur Pfade. Die optionale Duplikatprüfung liest PDFs lokal, ohne KI-Anfragen.",
                "Directory classification reads folder paths only. Optional hash scan reads PDF bytes locally, without LLM calls.",
            )
        }
        "Duplicate coverage is incomplete until the optional scan finishes." => (
            "Die Duplikaterkennung ist erst nach Abschluss der optionalen Prüfung vollständig.",
            "Duplicate coverage is incomplete until the optional scan finishes.",
        ),
        "Absolute folder path. Select an existing folder with Browse." => (
            "Absoluter Ordnerpfad. Über Durchsuchen einen vorhandenen Ordner wählen.",
            "Absolute folder path. Select an existing folder with Browse.",
        ),
        "Ollama model directory containing manifests and blobs. Used for local model discovery; the server must use the same directory." => {
            (
                "Ollama-Modellordner mit manifests und blobs. Dient der lokalen Modellerkennung; der Server muss denselben Ordner verwenden.",
                "Ollama model directory containing manifests and blobs. Used for local model discovery; the server must use the same directory.",
            )
        }
        "Archive root folders. Destinations must be inside these folders; displayed paths are relative to them." => {
            (
                "Stammordner des Archivs. Ablageziele müssen darin liegen; angezeigte Pfade sind relativ dazu.",
                "Archive root folders. Destinations must be inside these folders; displayed paths are relative to them.",
            )
        }
        "Folders excluded from directory indexing and destination suggestions." => (
            "Diese Ordner werden nicht indiziert und nicht als Ablageziel vorgeschlagen.",
            "Folders excluded from directory indexing and destination suggestions.",
        ),
        "Undo is identity-checked and never overwrites. OCR text-layer replacement is not reversible." => {
            (
                "Rückgängig prüft die Dateiidentität und überschreibt niemals Dateien. Ersetzte OCR-Textebenen können nicht wiederhergestellt werden.",
                "Undo is identity-checked and never overwrites. OCR text-layer replacement is not reversible.",
            )
        }
        "Alle gespeicherten Dokumente, auch ohne Dateivorgang oder vorhandene PDF." => (
            "Alle gespeicherten Dokumente, auch ohne Dateivorgang oder vorhandene PDF.",
            "All saved documents, including those without file operations or an existing PDF.",
        ),
        "Choose an unoccupied recovery filename when the original undo path is occupied. No files are overwritten." => {
            (
                "Einen freien Dateinamen zur Wiederherstellung wählen, wenn der ursprüngliche Pfad belegt ist. Es wird nichts überschrieben.",
                "Choose an unoccupied recovery filename when the original undo path is occupied. No files are overwritten.",
            )
        }
        "Read-only test results" => ("Schreibgeschützte Testergebnisse", "Read-only test results"),
        "Select a document to review prepared suggestions." => (
            "Ein Dokument auswählen, um die Vorschläge zu prüfen.",
            "Select a document to review prepared suggestions.",
        ),
        "Mit Windows starten" => ("Mit Windows starten", "Start with Windows"),
        "ScanPilot bei der Windows-Anmeldung automatisch starten." => (
            "ScanPilot bei der Windows-Anmeldung automatisch starten.",
            "Start ScanPilot automatically when signing in to Windows.",
        ),
        "Minimiert starten" => ("Minimiert starten", "Start minimized"),
        "Das Hauptfenster beim Start nicht anzeigen, sofern das Taskleistensymbol verfügbar ist." => {
            (
                "Das Hauptfenster beim Start nicht anzeigen, sofern das Taskleistensymbol verfügbar ist.",
                "Hide the main window on startup when the tray icon is available.",
            )
        }
        "In den Infobereich minimieren" => ("In den Infobereich minimieren", "Minimize to tray"),
        "Beim Minimieren nur das Taskleistensymbol anzeigen." => (
            "Beim Minimieren nur das Taskleistensymbol anzeigen.",
            "Show only the tray icon when minimized.",
        ),
        "Beim Schließen weiterlaufen" => {
            ("Beim Schließen weiterlaufen", "Keep running when closed")
        }
        "Das Schließen des Fensters beendet die Überwachung nicht. Beenden ist über Datei möglich." => {
            (
                "Das Schließen des Fensters beendet die Überwachung nicht. Beenden ist über Datei möglich.",
                "Closing the window keeps monitoring active. Use File to exit.",
            )
        }
        "Darstellung" => ("Darstellung", "Appearance"),
        "Helle oder dunkle Darstellung oder die Windows-Einstellung verwenden." => (
            "Helle oder dunkle Darstellung oder die Windows-Einstellung verwenden.",
            "Choose light, dark or the Windows appearance setting.",
        ),
        "Sprache" => ("Sprache", "Language"),
        "Sprache für Oberfläche und neue Zusammenfassungen. Gespeicherte Dokumenttexte werden nicht übersetzt." => {
            (
                "Sprache für Oberfläche und neue Zusammenfassungen. Gespeicherte Dokumenttexte werden nicht übersetzt.",
                "Language for the interface and new summaries. Saved document text is not translated.",
            )
        }
        "Vorhandene Dateien verarbeiten" => {
            ("Vorhandene Dateien verarbeiten", "Process existing files")
        }
        "Bereits im Posteingang vorhandene PDFs ebenfalls verarbeiten." => (
            "Bereits im Posteingang vorhandene PDFs ebenfalls verarbeiten.",
            "Also process PDFs already present in the inbox.",
        ),
        "Unterordner überwachen" => ("Unterordner überwachen", "Monitor subfolders"),
        "PDFs in Unterordnern des Posteingangs ebenfalls erfassen." => (
            "PDFs in Unterordnern des Posteingangs ebenfalls erfassen.",
            "Also discover PDFs in inbox subfolders.",
        ),
        "Wartezeit nach Dateiänderung (Sekunden)" => (
            "Wartezeit nach Dateiänderung (Sekunden)",
            "File settling delay (seconds)",
        ),
        "Warten, bis eine Datei fertig geschrieben ist, bevor die Verarbeitung beginnt." => (
            "Warten, bis eine Datei fertig geschrieben ist, bevor die Verarbeitung beginnt.",
            "Wait for file writes to finish before starting processing.",
        ),
        "Neue Ordner vorschlagen" => ("Neue Ordner vorschlagen", "Suggest new folders"),
        "Die KI darf neue Unterordner vorschlagen. Ihre Erstellung muss ausdrücklich bestätigt werden." => {
            (
                "Die KI darf neue Unterordner vorschlagen. Ihre Erstellung muss ausdrücklich bestätigt werden.",
                "Allow new subfolder suggestions. Creation requires explicit approval.",
            )
        }
        "Ordnerkandidaten" => ("Ordnerkandidaten", "Folder candidates"),
        "Maximale Anzahl vorhandener Ordner, die der KI zur Auswahl vorgelegt werden (1–256)." => {
            (
                "Maximale Anzahl vorhandener Ordner, die der KI zur Auswahl vorgelegt werden (1–256).",
                "Maximum existing folders offered to the model for ranking (1–256).",
            )
        }
        "Embeddings verwenden" => ("Embeddings verwenden", "Use embeddings"),
        "Ordner mit dem ausgewählten Embedding-Modell semantisch suchen. Erfordert ein passendes installiertes Modell." => {
            (
                "Ordner mit dem ausgewählten Embedding-Modell semantisch suchen. Erfordert ein passendes installiertes Modell.",
                "Search folders semantically with the selected embedding model. Requires a suitable installed model.",
            )
        }
        "Indexintervall (Sekunden)" => (
            "Indexintervall (Sekunden)",
            "Index refresh interval (seconds)",
        ),
        "Zeit zwischen Aktualisierungen des Archiv-Ordnerindexes." => (
            "Zeit zwischen Aktualisierungen des Archiv-Ordnerindexes.",
            "Time between archive folder index updates.",
        ),
        "Duplikatprüfung aktivieren" => {
            ("Duplikatprüfung aktivieren", "Enable duplicate scanning")
        }
        "PDF-Dateien lokal lesen und anhand ihres Hashwerts auf identische Inhalte prüfen." => (
            "PDF-Dateien lokal lesen und anhand ihres Hashwerts auf identische Inhalte prüfen.",
            "Read PDF bytes locally and compare hashes to find identical files.",
        ),
        "KI-Zeitlimit (Sekunden)" => ("KI-Zeitlimit (Sekunden)", "Model timeout (seconds)"),
        "Maximale Wartezeit pro Ollama-Anfrage." => (
            "Maximale Wartezeit pro Ollama-Anfrage.",
            "Maximum time to wait for each Ollama request.",
        ),
        "Gleichzeitige KI-Anfragen" => ("Gleichzeitige KI-Anfragen", "Concurrent model requests"),
        "Diese Version verarbeitet genau eine Anfrage gleichzeitig." => (
            "Diese Version verarbeitet genau eine Anfrage gleichzeitig.",
            "This version processes exactly one request at a time.",
        ),
        "Kontextgröße (Tokens)" => ("Kontextgröße (Tokens)", "Context size (tokens)"),
        "Maximaler Modellkontext für Eingabe und Ausgabe. Größere Werte benötigen mehr Arbeitsspeicher." => {
            (
                "Maximaler Modellkontext für Eingabe und Ausgabe. Größere Werte benötigen mehr Arbeitsspeicher.",
                "Maximum model context for input and output. Larger values need more memory.",
            )
        }
        "Temperatur" => ("Temperatur", "Temperature"),
        "Zufälligkeit der KI-Ausgabe. Kleine Werte liefern gleichmäßigere Ergebnisse (0–2)." => {
            (
                "Zufälligkeit der KI-Ausgabe. Kleine Werte liefern gleichmäßigere Ergebnisse (0–2).",
                "Output randomness. Lower values produce more consistent results (0–2).",
            )
        }
        "KI-Wiederholungen" => ("KI-Wiederholungen", "Model retries"),
        "Anzahl erneuter Versuche bei fehlgeschlagenen oder ungültigen KI-Antworten (0–8)." => (
            "Anzahl erneuter Versuche bei fehlgeschlagenen oder ungültigen KI-Antworten (0–8).",
            "Retries for failed or invalid model responses (0–8).",
        ),
        "OCR-Modus" => ("OCR-Modus", "OCR mode"),
        "Es wird immer eine frische Texterkennung durchgeführt. Unterstützter Wert: always." => (
            "Es wird immer eine frische Texterkennung durchgeführt. Unterstützter Wert: always.",
            "Fresh OCR is always performed. Supported value: always.",
        ),
        "OCR-Auflösung (DPI)" => ("OCR-Auflösung (DPI)", "OCR resolution (DPI)"),
        "Auflösung für die Texterkennung (72–600). Höhere Werte benötigen mehr Zeit und Speicher." => {
            (
                "Auflösung für die Texterkennung (72–600). Höhere Werte benötigen mehr Zeit und Speicher.",
                "OCR resolution (72–600). Higher values need more time and memory.",
            )
        }
        "OCR mit KI korrigieren" => ("OCR mit KI korrigieren", "Correct OCR with a model"),
        "Erkannten Text mit dem Korrekturmodell nachbearbeiten. Zahlen und Kennungen am Scan überprüfen." => {
            (
                "Erkannten Text mit dem Korrekturmodell nachbearbeiten. Zahlen und Kennungen am Scan überprüfen.",
                "Refine recognized text with the correction model. Check numbers and identifiers against the scan.",
            )
        }
        "Bildfähiges Modell verwenden" => ("Bildfähiges Modell verwenden", "Use vision model"),
        "Die gescannte Seite zusätzlich an ein bildfähiges Korrekturmodell übergeben." => (
            "Die gescannte Seite zusätzlich an ein bildfähiges Korrekturmodell übergeben.",
            "Also supply the scanned page image to a vision-capable correction model.",
        ),
        "PDF-Textebene ersetzen" => ("PDF-Textebene ersetzen", "Replace PDF text layer"),
        "Achtung: Ersetzt die bisherige OCR-Textebene dauerhaft. Diese Änderung ist nicht rückgängig zu machen." => {
            (
                "Achtung: Ersetzt die bisherige OCR-Textebene dauerhaft. Diese Änderung ist nicht rückgängig zu machen.",
                "Warning: permanently replaces the existing OCR text layer. This cannot be undone.",
            )
        }
        "Maximale Seitenzahl" => ("Maximale Seitenzahl", "Maximum pages"),
        "Schutzgrenze für die Anzahl der Seiten eines Dokuments." => (
            "Schutzgrenze für die Anzahl der Seiten eines Dokuments.",
            "Safety limit for pages per document.",
        ),
        "Maximale PDF-Größe (MB)" => ("Maximale PDF-Größe (MB)", "Maximum PDF size (MB)"),
        "Größere PDFs werden nicht automatisch verarbeitet." => (
            "Größere PDFs werden nicht automatisch verarbeitet.",
            "Larger PDFs are not automatically processed.",
        ),
        "OCR-Zeitlimit (Sekunden)" => ("OCR-Zeitlimit (Sekunden)", "OCR timeout (seconds)"),
        "Maximale Laufzeit eines externen PDF- oder OCR-Prozesses." => (
            "Maximale Laufzeit eines externen PDF- oder OCR-Prozesses.",
            "Maximum runtime for each external PDF or OCR process.",
        ),
        "Seiten pro KI-Anfrage" => ("Seiten pro KI-Anfrage", "Pages per model request"),
        "Anzahl gemeinsam verarbeiteter Seiten. Für kleine Modellkontexte reduzieren." => (
            "Anzahl gemeinsam verarbeiteter Seiten. Für kleine Modellkontexte reduzieren.",
            "Pages processed together. Reduce for smaller model contexts.",
        ),
        "Maximale Dateinamenlänge" => ("Maximale Dateinamenlänge", "Maximum filename length"),
        "Länge des erzeugten Dateinamens einschließlich Erweiterung (24–240 Zeichen)." => (
            "Länge des erzeugten Dateinamens einschließlich Erweiterung (24–240 Zeichen).",
            "Generated filename length including extension (24–240 characters).",
        ),
        "Alternative Dateinamen" => ("Alternative Dateinamen", "Alternative filenames"),
        "Anzahl zusätzlicher Namensvorschläge (0–3)." => (
            "Anzahl zusätzlicher Namensvorschläge (0–3).",
            "Number of additional filename suggestions (0–3).",
        ),
        "Benachrichtigungen aktivieren" => {
            ("Benachrichtigungen aktivieren", "Enable notifications")
        }
        "Benachrichtigungen im Windows-Infobereich anzeigen." => (
            "Benachrichtigungen im Windows-Infobereich anzeigen.",
            "Show Windows tray notifications.",
        ),
        "Nach Umbenennung benachrichtigen" => {
            ("Nach Umbenennung benachrichtigen", "Notify after renaming")
        }
        "Erfolgreiche Umbenennungen melden." => (
            "Erfolgreiche Umbenennungen melden.",
            "Report successful renames.",
        ),
        "Bei Fehlern benachrichtigen" => ("Bei Fehlern benachrichtigen", "Notify on errors"),
        "Fehlgeschlagene Verarbeitung melden." => (
            "Fehlgeschlagene Verarbeitung melden.",
            "Report processing failures.",
        ),
        "Bei Duplikaten benachrichtigen" => {
            ("Bei Duplikaten benachrichtigen", "Notify on duplicates")
        }
        "Byte-identische Dokumente melden. Dateien werden nicht automatisch gelöscht." => (
            "Byte-identische Dokumente melden. Dateien werden nicht automatisch gelöscht.",
            "Report byte-identical documents. Files are never deleted automatically.",
        ),
        "Abgleichintervall (Sekunden)" => (
            "Abgleichintervall (Sekunden)",
            "Reconciliation interval (seconds)",
        ),
        "Den Posteingang regelmäßig zusätzlich zur Dateisystemüberwachung prüfen (mindestens 3 Sekunden)." => {
            (
                "Den Posteingang regelmäßig zusätzlich zur Dateisystemüberwachung prüfen (mindestens 3 Sekunden).",
                "Periodically check the inbox in addition to filesystem monitoring (at least 3 seconds).",
            )
        }
        "Maximale Verarbeitungsversuche" => (
            "Maximale Verarbeitungsversuche",
            "Maximum processing retries",
        ),
        "Anzahl erneuter Verarbeitungsversuche für fehlgeschlagene Dokumente." => (
            "Anzahl erneuter Verarbeitungsversuche für fehlgeschlagene Dokumente.",
            "Retry limit for failed document processing.",
        ),
        "Protokollierungsstufe" => ("Protokollierungsstufe", "Log level"),
        "Detailgrad der lokalen Protokolle: trace, debug, info, warn oder error." => (
            "Detailgrad der lokalen Protokolle: trace, debug, info, warn oder error.",
            "Local log verbosity: trace, debug, info, warn or error.",
        ),
        "Protokolle aufbewahren (Tage)" => {
            ("Protokolle aufbewahren (Tage)", "Log retention (days)")
        }
        "Ältere Protokolldateien nach dieser Frist entfernen." => (
            "Ältere Protokolldateien nach dieser Frist entfernen.",
            "Remove older log files after this period.",
        ),
        "Custom filename…" => ("Eigener Dateiname…", "Custom filename…"),
        "Rename" => ("Umbenennen", "Rename"),
        "rename" => ("Umbenennung", "Rename"),
        "file" | "move" => ("Ablage", "Filing"),
        "undo" => ("Rückgängig", "Undo"),
        "completed" | "committed" => ("Abgeschlossen", "Completed"),
        "planned" => ("Geplant", "Planned"),
        "Open match" => ("Duplikat öffnen", "Open match"),
        "Compare externally" => ("Extern vergleichen", "Compare externally"),
        "Original embedded text" => ("Ursprüngliche PDF-Textebene", "Original embedded text"),
        "No saved summary available." => (
            "Keine gespeicherte Zusammenfassung vorhanden.",
            "No saved summary available.",
        ),
        "Confirm filing plan" => ("Ablage bestätigen", "Confirm filing plan"),
        "Confirm rename plan" => ("Umbenennungen bestätigen", "Confirm rename plan"),
        "Each item is revalidated by the engine. Conflicts never overwrite another file." => (
            "Jeder Vorgang wird erneut geprüft. Bei Konflikten werden niemals Dateien überschrieben.",
            "Each item is revalidated by the engine. Conflicts never overwrite another file.",
        ),
        "Results and individual failures appear in the inbox and operation history." => (
            "Ergebnisse und einzelne Fehler erscheinen im Posteingang und im Verlauf.",
            "Results and individual failures appear in the inbox and operation history.",
        ),
        "New folder" => ("Neuer Ordner", "New folder"),
        "Approve this new directory" => (
            "Neuen Ordner ausdrücklich genehmigen",
            "Approve this new directory",
        ),
        "Target exists; engine will resolve safely or reject." => (
            "Das Ziel existiert bereits; der Konflikt wird sicher aufgelöst oder der Vorgang abgelehnt.",
            "Target exists; engine will resolve safely or reject.",
        ),
        "No destination selected — choose one in the table." => (
            "Kein Ziel ausgewählt – bitte in der Tabelle auswählen.",
            "No destination selected — choose one in the table.",
        ),
        "Confirm operations" => ("Vorgänge bestätigen", "Confirm operations"),
        "Non-destructive test mode" => (
            "Testmodus ohne Dateiänderungen",
            "Non-destructive test mode",
        ),
        "Never renames, moves, rewrites or creates archive folders. Use Settings to test an unsaved draft." => {
            (
                "Ändert keine Dateien und erstellt keine Archivordner. Ungespeicherte Einstellungen lassen sich im Einstellungsfenster testen.",
                "Never renames, moves, rewrites or creates archive folders. Use Settings to test an unsaved draft.",
            )
        }
        "Select sample PDF and test…" => (
            "Beispiel-PDF auswählen und testen…",
            "Select sample PDF and test…",
        ),
        "Analyzing sample in background…" => (
            "Beispieldokument wird im Hintergrund analysiert…",
            "Analyzing sample in background…",
        ),
        "Confirm PDF import" => ("PDF-Import bestätigen", "Confirm PDF import"),
        "Import" => ("Importieren", "Import"),
        "Default: MOVE external originals into the inbox. This changes their location." => (
            "Standard: Originaldateien werden in den Posteingang VERSCHOBEN. Dadurch ändert sich ihr Speicherort.",
            "Default: MOVE external originals into the inbox. This changes their location.",
        ),
        "Copy instead (keep external originals; may create duplicates)" => (
            "Stattdessen kopieren (Originale behalten; kann Duplikate erzeugen)",
            "Copy instead (keep external originals; may create duplicates)",
        ),
        "Confirm import" => ("Import bestätigen", "Confirm import"),
        "Confirm removal of inbox duplicate" => (
            "Entfernen des Duplikats bestätigen",
            "Confirm removal of inbox duplicate",
        ),
        "This removes the selected PDF from your inbox and sends it to the Windows Recycle Bin." => {
            (
                "Die ausgewählte PDF wird aus dem Posteingang in den Windows-Papierkorb verschoben.",
                "This removes the selected PDF from your inbox and sends it to the Windows Recycle Bin.",
            )
        }
        "Only this file will be removed:" => (
            "Nur diese Datei wird entfernt:",
            "Only this file will be removed:",
        ),
        "These matching files will NOT be removed:" => (
            "Diese identischen Dateien werden NICHT entfernt:",
            "These matching files will NOT be removed:",
        ),
        "The engine rechecks the file hash, inbox containment, and a surviving duplicate before removal. Restoring from the Windows Recycle Bin is separate from application Undo." => {
            (
                "Vor dem Entfernen werden Dateiidentität, Lage im Posteingang und ein verbleibendes Duplikat geprüft. Die Wiederherstellung aus dem Windows-Papierkorb erfolgt unabhängig von Rückgängig in ScanPilot.",
                "The engine rechecks the file hash, inbox containment, and a surviving duplicate before removal. Restoring from the Windows Recycle Bin is separate from application Undo.",
            )
        }
        "I reviewed the paths and explicitly approve recycling this inbox file." => (
            "Ich habe die Pfade geprüft und genehmige das Verschieben dieser Datei in den Papierkorb.",
            "I reviewed the paths and explicitly approve recycling this inbox file.",
        ),
        "Cancel — keep file" => ("Abbrechen – Datei behalten", "Cancel — keep file"),
        "Confirm: move to Recycle Bin" => (
            "Bestätigen: in den Papierkorb verschieben",
            "Confirm: move to Recycle Bin",
        ),
        "Reset editor to default" => ("Standard wiederherstellen", "Reset editor to default"),
        "Save prompt file" => ("KI-Anweisung speichern", "Save prompt file"),
        "Preview in test mode" => ("Im Testmodus prüfen", "Preview in test mode"),
        "Save prompt edits before testing. Prompts are local files; document text is untrusted data, never instructions." => {
            (
                "Änderungen vor dem Testen speichern. KI-Anweisungen sind lokale Dateien; Dokumenttext wird nie als Anweisung behandelt.",
                "Save prompt edits before testing. Prompts are local files; document text is untrusted data, never instructions.",
            )
        }
        "Stopping ScanPilot safely" => {
            ("ScanPilot wird sicher beendet", "Stopping ScanPilot safely")
        }
        "Waiting for the worker to finish/checkpoint current work…" => (
            "Warten, bis die aktuelle Arbeit abgeschlossen oder sicher gespeichert ist…",
            "Waiting for the worker to finish/checkpoint current work…",
        ),
        "The window will close automatically when shutdown is complete." => (
            "Das Fenster schließt sich automatisch nach dem sicheren Beenden.",
            "The window will close automatically when shutdown is complete.",
        ),
        "Connecting to worker…" => (
            "Verbindung zum Hintergrundprozess wird hergestellt…",
            "Connecting to worker…",
        ),
        "Stopping worker safely…" => (
            "Hintergrundprozess wird sicher beendet…",
            "Stopping worker safely…",
        ),
        "Configuration submitted; worker will report validation/save errors." => (
            "Einstellungen übergeben; mögliche Prüf- oder Speicherfehler werden angezeigt.",
            "Configuration submitted; worker will report validation/save errors.",
        ),
        "Prompt saved; run a non-destructive sample test to preview its effect." => (
            "KI-Anweisung gespeichert; die Wirkung lässt sich mit einem Test ohne Dateiänderungen prüfen.",
            "Prompt saved; run a non-destructive sample test to preview its effect.",
        ),
        "Open Document Inbox" => ("Dokumenteneingang öffnen", "Open Document Inbox"),
        "Open Scan Folder" => ("Scan-Ordner öffnen", "Open Scan Folder"),
        "Pause Monitoring" => ("Überwachung pausieren", "Pause Monitoring"),
        "Resume Monitoring" => ("Überwachung fortsetzen", "Resume Monitoring"),
        "Refresh Directory Index" => ("Ordnerindex aktualisieren", "Refresh Directory Index"),
        "Processing History" => ("Verarbeitungsverlauf", "Processing History"),
        "Operation failed" => ("Vorgang fehlgeschlagen", "Operation failed"),
        "Technical details (original)" => (
            "Technische Details (Originalmeldung)",
            "Technical details (original)",
        ),
        "Summary generation failed" => (
            "Zusammenfassung konnte nicht erstellt werden",
            "Summary generation failed",
        ),
        "Phone" => ("Telefon", "Phone"),
        "Postal address" => ("Postanschrift", "Postal address"),
        "Reference" => ("Referenz", "Reference"),
        "Settings saved. Future jobs use the new settings." => (
            "Einstellungen gespeichert. Neue Aufgaben verwenden die neuen Einstellungen.",
            "Settings saved. Future jobs use the new settings.",
        ),
        "Monitoring paused. Current stage will finish safely." => (
            "Überwachung pausiert. Der aktuelle Verarbeitungsschritt wird sicher abgeschlossen.",
            "Monitoring paused. Current stage will finish safely.",
        ),
        "Monitoring resumed." => ("Überwachung fortgesetzt.", "Monitoring resumed."),
        "Stopped safely. Completed stages are saved." => (
            "Sicher beendet. Abgeschlossene Verarbeitungsschritte sind gespeichert.",
            "Stopped safely. Completed stages are saved.",
        ),
        "Fresh OCR used instead of LLM correction." => (
            "Frische Texterkennung statt KI-Korrektur verwendet.",
            "Fresh OCR used instead of LLM correction.",
        ),
        "Original PDF text layer retained — text-layer replacement skipped." => (
            "Ursprüngliche PDF-Textebene beibehalten – Ersetzen der Textebene übersprungen.",
            "Original PDF text layer retained — text-layer replacement skipped.",
        ),
        "PDF text-layer replacement was skipped because AI correction could not be verified. The original PDF content is retained." => {
            (
                "Die PDF-Textebene wurde nicht ersetzt, da die KI-Korrektur nicht verifiziert werden konnte. Der ursprüngliche PDF-Inhalt bleibt erhalten.",
                "PDF text-layer replacement was skipped because AI correction could not be verified. The original PDF content is retained.",
            )
        }
        "Fresh OCR was explicitly selected. AI correction is skipped for this document; its PDF text layer will not be replaced." => {
            (
                "Frische Texterkennung wurde ausdrücklich ausgewählt. Die KI-Korrektur wird übersprungen und die PDF-Textebene bleibt unverändert.",
                "Fresh OCR was explicitly selected. AI correction is skipped for this document; its PDF text layer will not be replaced.",
            )
        }
        "Page-image correction is unavailable. Text-only correction was attempted instead." => (
            "Bildgestützte Korrektur ist nicht verfügbar. Stattdessen wurde eine reine Textkorrektur versucht.",
            "Page-image correction is unavailable. Text-only correction was attempted instead.",
        ),
        "Scanning archive PDF hashes locally. No filenames or PDF content are sent to Ollama." => (
            "Lokale Duplikatprüfung im Archiv. Es werden keine Dateinamen oder PDF-Inhalte an Ollama gesendet.",
            "Scanning archive PDF hashes locally. No filenames or PDF content are sent to Ollama.",
        ),
        "Extracts document metadata, suggests filenames and ranks archive folders." => (
            "Ermittelt Dokumentmetadaten, schlägt Dateinamen vor und bewertet Archivordner.",
            "Extracts document metadata, suggests filenames and ranks archive folders.",
        ),
        "Creates the short and detailed summaries. Uses the analysis model if no model is selected." => {
            (
                "Erstellt kurze und ausführliche Zusammenfassungen. Ohne Auswahl wird das Analysemodell verwendet.",
                "Creates the short and detailed summaries. Uses the analysis model if no model is selected.",
            )
        }
        "Explains documents, adds general knowledge and suggests next steps. ChatGPT can research public sources when enabled. Uses the analysis model if no model is selected." => {
            (
                "Erklärt Dokumente, ergänzt Allgemeinwissen und schlägt nächste Schritte vor. ChatGPT kann bei aktivierter Webrecherche öffentliche Quellen recherchieren. Ohne Auswahl wird das Analysemodell verwendet.",
                "Explains documents, adds general knowledge and suggests next steps. ChatGPT can research public sources when enabled. Uses the analysis model if no model is selected.",
            )
        }
        "Corrects fresh OCR. Uses the analysis model if no model is selected. Vision requires an image-capable model." => {
            (
                "Korrigiert frische OCR. Ohne Auswahl wird das Analysemodell verwendet. Bildgestützte Korrektur erfordert ein bildfähiges Modell.",
                "Corrects fresh OCR. Uses the analysis model if no model is selected. Vision requires an image-capable model.",
            )
        }
        "Creates vectors for semantic folder search. Leave empty to disable; choose an embedding-capable model when enabling embeddings." => {
            (
                "Erstellt Vektoren für die semantische Ordnersuche. Ohne Auswahl deaktiviert; bei aktivierten Embeddings ein passendes Embedding-Modell auswählen.",
                "Creates vectors for semantic folder search. Leave empty to disable; choose an embedding-capable model when enabling embeddings.",
            )
        }
        _ => return text,
    };
    if GERMAN.get() { pair.0 } else { pair.1 }
}

pub fn status_text(text: &str) -> String {
    if let Some((stage, name)) = text.split_once(": ")
        && tr(stage) != stage
    {
        return format!("{}: {name}", tr(stage));
    }
    if GERMAN.get() {
        if let Some(pages) = text.strip_prefix("Fresh OCR used on pages: ") {
            return format!("Frische Texterkennung auf den Seiten: {pages}");
        }
        if let Some(rest) = text.strip_prefix("AI OCR correction could not be verified on page(s) ")
            && let Some((pages, _)) = rest.split_once(". Complete fresh OCR")
        {
            return format!(
                "Die KI-Korrektur konnte auf den Seiten {pages} nicht verifiziert werden. Stattdessen wird die vollständige frische Texterkennung verwendet; Analyse, Benennung und Ablage bleiben verfügbar."
            );
        }
    }
    for (prefix, de) in [
        ("Indexed ", "Indiziert: "),
        ("Ollama connection OK: ", "Ollama-Verbindung hergestellt: "),
    ] {
        if GERMAN.get() && text.starts_with(prefix) {
            return format!(
                "{de}{}",
                text[prefix.len()..]
                    .replace(
                        " archive directories (directory names only)",
                        " Archivordner (nur Ordnernamen)"
                    )
                    .replace(" installed model(s)", " installierte Modelle")
            );
        }
    }
    if let Some(number) = text.strip_suffix(" installed model(s)") {
        return format!(
            "{number} {}",
            if GERMAN.get() {
                "installierte Modelle"
            } else {
                "installed models"
            }
        );
    }
    tr(text).to_owned()
}

pub fn setting_description(key: &str) -> (&str, &str) {
    match key {
        "instructions" => (
            "Naming rules (optional)",
            "Optional rules describing the complete filename for the model. Empty uses the filename template.",
        ),
        "autostart" => (
            "Mit Windows starten",
            "ScanPilot bei der Windows-Anmeldung automatisch starten.",
        ),
        "start_minimized" => (
            "Minimiert starten",
            "Das Hauptfenster beim Start nicht anzeigen, sofern das Taskleistensymbol verfügbar ist.",
        ),
        "minimize_to_tray" => (
            "In den Infobereich minimieren",
            "Beim Minimieren nur das Taskleistensymbol anzeigen.",
        ),
        "close_to_tray" => (
            "Beim Schließen weiterlaufen",
            "Das Schließen des Fensters beendet die Überwachung nicht. Beenden ist über Datei möglich.",
        ),
        "theme" => (
            "Darstellung",
            "Helle oder dunkle Darstellung oder die Windows-Einstellung verwenden.",
        ),
        "language" => (
            "Sprache",
            "Sprache für Oberfläche und neue Zusammenfassungen. Gespeicherte Dokumenttexte werden nicht übersetzt.",
        ),
        "process_existing" => (
            "Vorhandene Dateien verarbeiten",
            "Bereits im Posteingang vorhandene PDFs ebenfalls verarbeiten.",
        ),
        "recursive" => (
            "Unterordner überwachen",
            "PDFs in Unterordnern des Posteingangs ebenfalls erfassen.",
        ),
        "settle_seconds" => (
            "Wartezeit nach Dateiänderung (Sekunden)",
            "Warten, bis eine Datei fertig geschrieben ist, bevor die Verarbeitung beginnt.",
        ),
        "allow_new_directory_suggestions" => (
            "Neue Ordner vorschlagen",
            "Die KI darf neue Unterordner vorschlagen. Ihre Erstellung muss ausdrücklich bestätigt werden.",
        ),
        "candidate_limit" => (
            "Ordnerkandidaten",
            "Maximale Anzahl vorhandener Ordner, die der KI zur Auswahl vorgelegt werden (1–256).",
        ),
        "use_embeddings" => (
            "Embeddings verwenden",
            "Ordner mit dem ausgewählten Embedding-Modell semantisch suchen. Erfordert ein passendes installiertes Modell.",
        ),
        "refresh_seconds" => (
            "Indexintervall (Sekunden)",
            "Zeit zwischen Aktualisierungen des Archiv-Ordnerindexes.",
        ),
        "hash_scan_enabled" => (
            "Duplikatprüfung aktivieren",
            "PDF-Dateien lokal lesen und anhand ihres Hashwerts auf identische Inhalte prüfen.",
        ),
        "timeout_seconds" => (
            "KI-Zeitlimit (Sekunden)",
            "Maximale Wartezeit pro Ollama-Anfrage.",
        ),
        "max_concurrent_requests" => (
            "Gleichzeitige KI-Anfragen",
            "Diese Version verarbeitet genau eine Anfrage gleichzeitig.",
        ),
        "context_tokens" => (
            "Kontextgröße (Tokens)",
            "Maximaler Modellkontext für Eingabe und Ausgabe. Größere Werte benötigen mehr Arbeitsspeicher.",
        ),
        "temperature" => (
            "Temperatur",
            "Zufälligkeit der KI-Ausgabe. Kleine Werte liefern gleichmäßigere Ergebnisse (0–2).",
        ),
        "retries" => (
            "KI-Wiederholungen",
            "Anzahl erneuter Versuche bei fehlgeschlagenen oder ungültigen KI-Antworten (0–8).",
        ),
        "mode" => (
            "OCR-Modus",
            "Es wird immer eine frische Texterkennung durchgeführt. Unterstützter Wert: always.",
        ),
        "dpi" => (
            "OCR-Auflösung (DPI)",
            "Auflösung für die Texterkennung (72–600). Höhere Werte benötigen mehr Zeit und Speicher.",
        ),
        "llm_correction" => (
            "OCR mit KI korrigieren",
            "Erkannten Text mit dem Korrekturmodell nachbearbeiten. Zahlen und Kennungen am Scan überprüfen.",
        ),
        "use_vision_when_available" => (
            "Bildfähiges Modell verwenden",
            "Die gescannte Seite zusätzlich an ein bildfähiges Korrekturmodell übergeben.",
        ),
        "replace_pdf_text_layer" => (
            "PDF-Textebene ersetzen",
            "Achtung: Ersetzt die bisherige OCR-Textebene dauerhaft. Diese Änderung ist nicht rückgängig zu machen.",
        ),
        "max_pages" => (
            "Maximale Seitenzahl",
            "Schutzgrenze für die Anzahl der Seiten eines Dokuments.",
        ),
        "max_pdf_mb" => (
            "Maximale PDF-Größe (MB)",
            "Größere PDFs werden nicht automatisch verarbeitet.",
        ),
        "process_timeout_seconds" => (
            "OCR-Zeitlimit (Sekunden)",
            "Maximale Laufzeit eines externen PDF- oder OCR-Prozesses.",
        ),
        "page_batch_size" => (
            "Seiten pro KI-Anfrage",
            "Anzahl gemeinsam verarbeiteter Seiten. Für kleine Modellkontexte reduzieren.",
        ),
        "max_filename_chars" => (
            "Maximale Dateinamenlänge",
            "Länge des erzeugten Dateinamens einschließlich Erweiterung (24–240 Zeichen).",
        ),
        "alternative_count" => (
            "Alternative Dateinamen",
            "Anzahl zusätzlicher Namensvorschläge (0–3).",
        ),
        "enabled" => (
            "Benachrichtigungen aktivieren",
            "Benachrichtigungen im Windows-Infobereich anzeigen.",
        ),
        "on_rename" => (
            "Nach Umbenennung benachrichtigen",
            "Erfolgreiche Umbenennungen melden.",
        ),
        "on_error" => (
            "Bei Fehlern benachrichtigen",
            "Fehlgeschlagene Verarbeitung melden.",
        ),
        "on_duplicate" => (
            "Bei Duplikaten benachrichtigen",
            "Byte-identische Dokumente melden. Dateien werden nicht automatisch gelöscht.",
        ),
        "reconcile_seconds" => (
            "Abgleichintervall (Sekunden)",
            "Den Posteingang regelmäßig zusätzlich zur Dateisystemüberwachung prüfen (mindestens 3 Sekunden).",
        ),
        "max_retries" => (
            "Maximale Verarbeitungsversuche",
            "Anzahl erneuter Verarbeitungsversuche für fehlgeschlagene Dokumente.",
        ),
        "log_level" => (
            "Protokollierungsstufe",
            "Detailgrad der lokalen Protokolle: trace, debug, info, warn oder error.",
        ),
        "log_retention_days" => (
            "Protokolle aufbewahren (Tage)",
            "Ältere Protokolldateien nach dieser Frist entfernen.",
        ),
        _ => (key, key),
    }
}

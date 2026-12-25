use crate::{
    config::Config, filing, index, llm::Ollama, model::{Destination, Document, Operation},
    naming, pdf::{PdfBackend, PortablePdf}, store::Store,
};
use anyhow::{Context, Result, bail};
use notify::Watcher;
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, atomic::{AtomicBool, Ordering}, mpsc::{self, Receiver, Sender}},
    time::{Duration, Instant, SystemTime},
};

#[derive(Debug)]
pub enum Command {
    Configure(Config), Pause(bool), Refresh, Retry(String), Reanalyze(String),
    Rename { id: String, name: String },
    File { id: String, destination: Destination, approve_new: bool },
    Undo(String), Test(PathBuf), DiscoverModels, HashScan,
    Import { paths: Vec<PathBuf>, copy: bool },
    Preview { path: PathBuf, page: usize, zoom: f32 }, Exit,
}
#[derive(Debug)]
pub enum Event {
    Snapshot { documents: Vec<Document>, operations: Vec<Operation>, directories: usize, paused: bool },
    Status(String), Error(String), Models(Vec<String>), TestResult(Document),
    PreviewReady { path: PathBuf, page: usize, image: PathBuf }, Finished,
}
pub struct EngineHandle {
    pub sender: Sender<Command>,
    pub receiver: Receiver<Event>,
}

pub fn spawn(app_dir: PathBuf, config: Config) -> Result<EngineHandle> {
    let store = Store::open(&app_dir.join("state.db"))?;
    let (sender, commands) = mpsc::channel();
    let (events, receiver) = mpsc::channel();
    let (jobs, job_rx) = mpsc::channel();
    let stopped = Arc::new(AtomicBool::new(false));
    let stop_router = stopped.clone();
    let preview_dir = app_dir.clone();
    let preview_events = events.clone();
    let (previews, preview_rx) = mpsc::channel::<(PathBuf, usize, f32)>();
    std::thread::Builder::new().name("scanpilot-preview".into()).spawn(move || {
        let pdf = PortablePdf::new(&preview_dir);
        for (path, page, zoom) in preview_rx {
            if stop_router.load(Ordering::Relaxed) { break; }
            let result = (|| -> Result<PathBuf> {
                let dir = preview_dir.join("work").join("preview");
                std::fs::create_dir_all(&dir)?;
                let output = dir.join(format!("{}.png", uuid::Uuid::new_v4()));
                pdf.preview(&path, page, zoom, &output)?;
                let mut old: Vec<_> = std::fs::read_dir(&dir)?.filter_map(Result::ok)
                    .filter(|e| e.path().extension().is_some_and(|x| x == "png"))
                    .collect();
                old.sort_by_key(|e| e.metadata().and_then(|m| m.modified()).ok());
                let remove = old.len().saturating_sub(8);
                for entry in old.into_iter().take(remove) {
                    if entry.path() != output { let _ = std::fs::remove_file(entry.path()); }
                }
                Ok(output)
            })();
            match result {
                Ok(image) => { let _ = preview_events.send(Event::PreviewReady { path, page, image }); }
                Err(e) => { let _ = preview_events.send(Event::Error(format!("Preview: {e:#}"))); }
            }
        }
    })?;
    let exit_flag = stopped.clone();
    std::thread::Builder::new().name("scanpilot-router".into()).spawn(move || {
        for command in commands {
            match command {
                Command::Preview { path, page, zoom } => { let _ = previews.send((path, page, zoom)); }
                Command::Exit => {
                    exit_flag.store(true, Ordering::Relaxed);
                    let _ = jobs.send(Command::Exit);
                    break;
                }
                other => { if jobs.send(other).is_err() { break; } }
            }
        }
    })?;
    std::thread::Builder::new().name("scanpilot-worker".into()).spawn(move || {
        let mut worker = Worker {
            app_dir, config, store, events, stopped,
            paused: false, directories: vec![], stable: HashMap::new(), skipped: HashSet::new(),
            last_scan: Instant::now() - Duration::from_secs(3600),
            last_index: Instant::now() - Duration::from_secs(3600),
        };
        if let Err(e) = worker.run(job_rx) { worker.error(format!("Worker stopped: {e:#}")); }
        let _ = worker.events.send(Event::Finished);
    })?;
    Ok(EngineHandle { sender, receiver })
}

struct Worker {
    app_dir: PathBuf, config: Config, store: Store, events: Sender<Event>,
    stopped: Arc<AtomicBool>, paused: bool, directories: Vec<index::Directory>,
    stable: HashMap<PathBuf, (u64, SystemTime, Instant)>, skipped: HashSet<PathBuf>,
    last_scan: Instant, last_index: Instant,
}
impl Worker {
    fn status(&self, message: impl Into<String>) { let _ = self.events.send(Event::Status(message.into())); }
    fn error(&self, message: impl Into<String>) {
        let message = message.into();
        tracing::warn!("{message}");
        let _ = self.events.send(Event::Error(message));
    }
    fn snapshot(&self) -> Result<()> {
        let _ = self.events.send(Event::Snapshot {
            documents: self.store.documents()?, operations: self.store.operations()?,
            directories: self.directories.len(), paused: self.paused,
        });
        Ok(())
    }
    fn run(&mut self, commands: Receiver<Command>) -> Result<()> {
        // Recover using the journal, never infer success from a missing source alone.
        filing::recover(&self.store)?;
        for mut doc in self.store.documents()? {
            if !["ready_to_file", "filed", "duplicate", "failed", "missing", "queued", "retry_pending"].contains(&doc.status.as_str()) {
                doc.status = "queued".into();
                self.store.save(&doc)?;
            }
        }
        self.refresh_index();
        if !self.config.inbox.process_existing {
            self.skipped.extend(self.inbox_files());
        }
        let (watch_tx, watch_rx) = mpsc::channel();
        let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
            if let Ok(event) = event {
                // Access events generated by reading OCR inputs must not cause hot loops.
                if !matches!(event.kind, notify::EventKind::Access(_)) {
                    let _ = watch_tx.send(());
                }
            }
        })?;
        let mut watched = PathBuf::new();
        self.snapshot()?;
        loop {
            if self.stopped.load(Ordering::Relaxed) { break; }
            match commands.recv_timeout(Duration::from_millis(500)) {
                Ok(Command::Exit) => break,
                Ok(command) => {
                    if let Err(e) = self.command(command) { self.error(format!("{e:#}")); }
                    self.snapshot()?;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            if self.config.inbox.path != watched && self.config.inbox.path.is_dir() {
                if !watched.as_os_str().is_empty() { let _ = watcher.unwatch(&watched); }
                watcher.watch(&self.config.inbox.path, if self.config.inbox.recursive {
                    notify::RecursiveMode::Recursive
                } else { notify::RecursiveMode::NonRecursive })?;
                watched = self.config.inbox.path.clone();
            }
            let changed = watch_rx.try_iter().count() > 0;
            if self.config.general.setup_complete && !self.paused {
                if changed || self.last_scan.elapsed().as_secs() >= self.config.advanced.reconcile_seconds
                    || !self.stable.is_empty() {
                    self.reconcile()?;
                    self.last_scan = Instant::now();
                }
                if self.last_index.elapsed().as_secs() >= self.config.archive.refresh_seconds.max(10) {
                    self.refresh_index();
                }
                if let Some(mut doc) = self.store.documents()?.into_iter().find(|d|
                    (d.status == "queued" || d.status == "retry_pending") &&
                    d.retry_after <= chrono::Utc::now().timestamp()) {
                    if let Err(e) = self.process(&mut doc, false) {
                        doc.attempts += 1;
                        let transient = doc.attempts <= self.config.advanced.max_retries;
                        doc.status = if transient { "retry_pending" } else { "failed" }.into();
                        doc.retry_after = chrono::Utc::now().timestamp() +
                            (10_i64 * 2_i64.pow(doc.attempts.min(8))) + i64::from(rand::random::<u8>() % 7);
                        doc.error = Some(format!("{e:#}"));
                        self.store.save(&doc)?;
                        self.error(format!("{}: {e:#}", doc.original_name));
                        if !transient && self.config.notifications.enabled && self.config.notifications.on_error {
                            let _ = crate::platform::notify(&self.app_dir, &doc.id, "ScanPilot: review needed", &format!("{}: {e}", doc.original_name));
                        }
                    }
                    self.snapshot()?;
                }
            }
        }
        self.status("Stopped safely. Completed stages are saved.");
        Ok(())
    }
    fn inbox_files(&self) -> Vec<PathBuf> {
        if !self.config.inbox.path.is_dir() { return vec![]; }
        walkdir::WalkDir::new(&self.config.inbox.path).follow_links(false)
            .max_depth(if self.config.inbox.recursive { usize::MAX } else { 1 })
            .into_iter().filter_map(Result::ok)
            .filter(|e| e.file_type().is_file() && e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("pdf")))
            .map(|e| e.into_path()).collect()
    }
    fn reconcile(&mut self) -> Result<()> {
        let mut docs = self.store.documents()?;
        let files = self.inbox_files();
        self.stable.retain(|p,_| files.contains(p));
        for path in files {
            if self.skipped.contains(&path) { continue; }
            let metadata = match path.metadata() { Ok(m) => m, Err(_) => continue };
            let modified = metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            let signature = (metadata.len(), modified);
            let known = docs.iter().position(|d| Path::new(&d.path) == path);
            if let Some(i) = known {
                let d = &docs[i];
                // Size/mtime alone is not authoritative, but avoid rehashing idle files continuously.
                if d.modified_at == modified.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_secs() as i64 {
                    continue;
                }
            }
            let entry = self.stable.entry(path.clone()).or_insert((signature.0, signature.1, Instant::now()));
            if (entry.0,entry.1) != signature { *entry = (signature.0,signature.1,Instant::now()); continue; }
            if entry.2.elapsed().as_secs() < self.config.inbox.settle_seconds { continue; }
            if std::fs::File::open(&path).is_err() { continue; }
            if let Err(e) = filing::validate_pdf(&path) {
                self.status(format!("Waiting for a complete readable PDF: {} ({e})", path.display()));
                continue;
            }
            let hash = filing::hash_file(&path)?;
            if let Some(i) = known {
                if docs[i].current_hash == hash {
                    docs[i].modified_at = modified.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
                    self.store.save(&docs[i])?;
                } else {
                    let mut doc = Document::new(&path, hash);
                    doc.id = docs[i].id.clone();
                    doc.original_name = docs[i].original_name.clone();
                    self.store.save(&doc)?;
                    docs[i] = doc;
                }
            } else {
                // A user moved/renamed an existing tracked document: retain stable identity.
                if let Some(old) = docs.iter_mut().find(|d| d.current_hash == hash && !Path::new(&d.path).exists()) {
                    old.path = path.to_string_lossy().into();
                    if old.status == "missing" { old.status = "ready_to_file".into(); }
                    self.store.save(old)?;
                } else {
                    let doc = Document::new(&path, hash);
                    self.store.save(&doc)?;
                    docs.push(doc);
                }
            }
            self.stable.remove(&path);
        }
        for mut doc in self.store.documents()? {
            if !Path::new(&doc.path).exists() && doc.status != "missing" {
                doc.status = "missing".into();
                doc.error = Some("File was externally moved or deleted. Reconciliation will recover a matching inbox file.".into());
                self.store.save(&doc)?;
            }
        }
        self.snapshot()
    }
    fn refresh_index(&mut self) {
        match index::build(&self.config, &self.app_dir) {
            Ok(dirs) => {
                self.status(format!("Indexed {} archive directories (directory names only)", dirs.len()));
                self.directories = dirs;
            }
            Err(e) => self.error(format!("Directory index: {e:#}")),
        }
        self.last_index = Instant::now();
    }
    fn transition(&self, doc: &mut Document, status: &str, test: bool) -> Result<()> {
        doc.status = status.into();
        self.status(format!("{status}: {}", doc.original_name));
        if !test { self.store.save(doc)?; self.snapshot()?; }
        Ok(())
    }
    fn check_cancel(&self) -> Result<()> {
        if self.stopped.load(Ordering::Relaxed) { bail!("Processing cancelled; stage retained"); }
        Ok(())
    }
    fn process(&mut self, doc: &mut Document, test: bool) -> Result<()> {
        let path = PathBuf::from(&doc.path);
        filing::validate_pdf(&path)?;
        if filing::hash_file(&path)? != doc.current_hash { bail!("Source changed; reconcile before retry"); }
        let pdf = PortablePdf::new(&self.app_dir);
        let llm = Ollama::new(&self.config, &self.app_dir)?;
        if doc.pages.is_empty() {
            self.transition(doc, "OCR", test)?;
            doc.pages = pdf.ocr(&path, &self.config)?;
            if !test { self.store.save(doc)?; }
        }
        self.check_cancel()?;
        if self.config.ocr.llm_correction && doc.corrected_pages.is_empty() {
            self.transition(doc, "correcting", test)?;
            doc.corrected_pages = llm.correct(&doc.pages)?;
            if !test { self.store.save(doc)?; }
        }
        self.check_cancel()?;
        let pages = if self.config.ocr.llm_correction { &doc.corrected_pages } else { &doc.pages };
        if doc.metadata.is_none() {
            let pages = pages.clone();
            self.transition(doc, "analyzing", test)?;
            let metadata = llm.analyze(&pages)?;
            doc.names = naming::generate(&metadata, &doc.fallback_date, &self.config.naming)?;
            doc.metadata = Some(metadata);
            if !test { self.store.save(doc)?; }
        }
        self.check_cancel()?;
        if self.config.ocr.replace_pdf_text_layer && !test && doc.original_hash == doc.current_hash {
            self.transition(doc, "rewriting", test)?;
            let corrected = if self.config.ocr.llm_correction { &doc.corrected_pages } else { &doc.pages };
            pdf.rewrite(&path, corrected, &self.config)?;
            doc.current_hash = filing::hash_file(&path)?;
            self.store.save(doc)?;
        }
        if !test {
            doc.duplicate_paths = self.store.hash_matches(&doc.original_hash, &doc.id)?;
            if doc.current_hash != doc.original_hash {
                doc.duplicate_paths.extend(self.store.hash_matches(&doc.current_hash, &doc.id)?);
            }
            doc.duplicate_paths.retain(|p| Path::new(p).exists() && p != &doc.path);
            doc.duplicate_paths.sort(); doc.duplicate_paths.dedup();
            self.transition(doc, "renaming", false)?;
            let source = PathBuf::from(&doc.path);
            let desired = naming::available_path(source.parent().context("No parent folder")?,
                doc.names.first().context("No valid filename")?, self.config.naming.max_filename_chars, Some(&source))?;
            if desired != source { filing::move_document(&self.store, doc, &desired, "rename")?; }
        }
        self.check_cancel()?;
        self.transition(doc, "classifying", test)?;
        let metadata = doc.metadata.as_ref().context("No metadata")?;
        let candidates = index::retrieve(&self.directories, metadata, self.config.archive.candidate_limit);
        doc.destinations = if candidates.is_empty() { vec![] } else { llm.rank(metadata, &candidates)? };
        // Model-provided identifiers are never filesystem authority.
        doc.destinations.retain(|d| self.directories.iter().any(|known|
            known.id == d.directory_id && known.path.to_string_lossy() == d.path));
        doc.status = if doc.duplicate_paths.is_empty() { "ready_to_file" } else { "duplicate" }.into();
        doc.error = None; doc.attempts = 0;
        if !test {
            self.store.save(doc)?;
            if self.config.notifications.enabled &&
                ((doc.status == "duplicate" && self.config.notifications.on_duplicate) ||
                 (doc.status != "duplicate" && self.config.notifications.on_rename)) {
                let name = Path::new(&doc.path).file_name().unwrap_or_default().to_string_lossy();
                let folder = doc.destinations.first().map(|d| d.path.as_str()).unwrap_or("Choose a destination in ScanPilot");
                let _ = crate::platform::notify(&self.app_dir, &doc.id, "ScanPilot: ready for review", &format!("{name}\n{folder}"));
            }
        }
        Ok(())
    }
    fn find(&self, id: &str) -> Result<Document> {
        self.store.documents()?.into_iter().find(|d| d.id == id).context("Document no longer exists")
    }
    fn command(&mut self, command: Command) -> Result<()> {
        match command {
            Command::Configure(config) => {
                config.validate()?;
                if config.general.setup_complete {
                    if !config.inbox.path.is_dir() { bail!("Choose an existing inbox directory"); }
                    if config.ollama.analysis_model.is_empty() { bail!("Select an installed Ollama model"); }
                }
                crate::platform::set_autostart(config.general.autostart, &std::env::current_exe()?)?;
                config.save(&self.app_dir)?;
                self.config = config;
                self.stable.clear(); self.refresh_index();
                self.last_scan = Instant::now() - Duration::from_secs(3600);
                self.status("Settings saved. Future jobs use the new settings.");
            }
            Command::Pause(value) => { self.paused = value; self.status(if value { "Monitoring paused" } else { "Monitoring resumed" }); }
            Command::Refresh => self.refresh_index(),
            Command::DiscoverModels => {
                let models = Ollama::new(&self.config,&self.app_dir)?.models()?;
                let _ = self.events.send(Event::Models(models));
            }
            Command::Retry(id) => {
                let mut doc = self.find(&id)?;
                doc.status = "queued".into(); doc.error = None; doc.attempts = 0; doc.retry_after = 0;
                self.store.save(&doc)?;
            }
            Command::Reanalyze(id) => {
                let mut doc = self.find(&id)?;
                // Preserve OCR; explicit reanalysis discards only model-derived stages.
                doc.corrected_pages.clear(); doc.metadata = None; doc.names.clear(); doc.destinations.clear();
                doc.status = "queued".into(); doc.error = None; doc.attempts = 0; doc.retry_after = 0;
                self.store.save(&doc)?;
            }
            Command::Rename { id, name } => {
                let mut doc = self.find(&id)?;
                let source = PathBuf::from(&doc.path);
                let name = naming::validate_manual(&name,self.config.naming.max_filename_chars)?;
                let target = naming::available_path(source.parent().context("No source parent")?,&name,
                    self.config.naming.max_filename_chars,Some(&source))?;
                if source != target { filing::move_document(&self.store,&mut doc,&target,"rename")?; }
                self.store.save(&doc)?;
            }
            Command::File { id, destination, approve_new } => {
                let mut doc = self.find(&id)?;
                if !["ready_to_file","duplicate"].contains(&doc.status.as_str()) {
                    bail!("Only fully analyzed documents can be filed");
                }
                // Manual picker returns an existing allowed directory, never unrestricted model paths.
                let folder = index::validate_destination(&self.config,&destination,approve_new)?;
                let source = PathBuf::from(&doc.path);
                let name = source.file_name().context("No filename")?.to_string_lossy();
                let target = naming::available_path(&folder,&name,self.config.naming.max_filename_chars,None)?;
                filing::move_document(&self.store,&mut doc,&target,"move")?;
                doc.status = "filed".into();
                self.store.save(&doc)?;
            }
            Command::Undo(id) => { filing::undo(&self.store,&id)?; }
            Command::Test(path) => {
                let mut doc = Document::new(&path,filing::hash_file(&path)?);
                if let Err(e) = self.process(&mut doc,true) {
                    doc.status = "failed".into(); doc.error = Some(format!("{e:#}"));
                }
                let _ = self.events.send(Event::TestResult(doc));
            }
            Command::HashScan => {
                self.status("Scanning archive PDF hashes locally. No filenames or PDF content are sent to Ollama.");
                let mut count = 0;
                let mut failures = 0;
                let mut seen = HashSet::new();
                for dir in &self.directories {
                    for entry in std::fs::read_dir(&dir.path)?.filter_map(Result::ok) {
                        if self.stopped.load(Ordering::Relaxed) { bail!("Hash scan cancelled; coverage is incomplete"); }
                        let path = entry.path();
                        if !entry.file_type()?.is_file() || !path.extension().is_some_and(|x| x.eq_ignore_ascii_case("pdf")) ||
                            !seen.insert(path.clone()) { continue; }
                        match filing::hash_file(&path) {
                            Ok(hash) => {
                                let mut doc = Document::new(&path,hash);
                                doc.id = format!("archive-{}", doc.current_hash);
                                doc.status = "filed".into();
                                if !self.store.documents()?.iter().any(|d| d.path == doc.path) {
                                    // Stable path identity allows multiple archived copies of a hash.
                                    use sha2::{Digest,Sha256};
                                    doc.id = format!("archive-{:x}",Sha256::digest(doc.path.as_bytes()));
                                    self.store.save(&doc)?;
                                }
                                count += 1;
                            }
                            Err(_) => failures += 1,
                        }
                        std::thread::sleep(Duration::from_millis(10));
                    }
                }
                self.status(format!("Archive hash scan: {count} PDFs indexed, {failures} unreadable. Coverage is a point-in-time scan."));
            }
            Command::Import { paths, copy } => {
                for path in paths {
                    let result = (|| -> Result<()> {
                        filing::validate_pdf(&path)?;
                        let canonical = path.canonicalize()?;
                        if canonical.parent() == Some(self.config.inbox.path.canonicalize()?.as_path()) { return Ok(()); }
                        let mut doc = Document::new(&path,filing::hash_file(&path)?);
                        let raw = path.file_name().context("No source filename")?.to_string_lossy();
                        let safe = naming::sanitize(raw.trim_end_matches(".pdf").trim_end_matches(".PDF"));
                        let name = format!("{safe}.pdf");
                        let target = naming::available_path(&self.config.inbox.path,&name,self.config.naming.max_filename_chars,None)?;
                        if copy {
                            let mut input = std::fs::File::open(&path)?;
                            let mut output = std::fs::OpenOptions::new().write(true).create_new(true).open(&target)?;
                            std::io::copy(&mut input,&mut output)?; output.sync_all()?;
                            if filing::hash_file(&target)? != doc.current_hash {
                                let _ = std::fs::remove_file(&target);
                                bail!("Import copy verification failed");
                            }
                            doc.path = target.to_string_lossy().into();
                        } else {
                            filing::move_document(&self.store,&mut doc,&target,"import")?;
                        }
                        doc.status = "queued".into(); self.store.save(&doc)?;
                        Ok(())
                    })();
                    if let Err(e) = result { self.error(format!("Import {}: {e:#}",path.display())); }
                }
            }
            Command::Preview { .. } | Command::Exit => {}
        }
        Ok(())
    }
}

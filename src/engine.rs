use crate::{
    config::Config,
    filing, index,
    llm::{LlmBackend, Ollama},
    model::{ChatMessage, CorrectionState, Destination, Document, Operation},
    naming,
    pdf::{PdfBackend, PortablePdf},
    store::Store,
};
use anyhow::{Context, Result, bail, ensure};
use notify::Watcher;
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    time::{Duration, Instant, SystemTime},
};

#[derive(Debug)]
// Keep the typed GUI API stable: these low-frequency user requests are passed
// directly rather than forcing allocations and Box handling into every caller.
#[allow(clippy::large_enum_variant)]
pub enum Command {
    Configure(Config),
    SetQuestionWebSearch(bool),
    Pause(bool),
    Refresh,
    Retry(String),
    RetryFromDetails {
        id: String,
        correction: bool,
    },
    Reanalyze(String),
    UseFreshOcr(String),
    Rename {
        id: String,
        name: String,
    },
    File {
        id: String,
        destination: Destination,
        approve_new: bool,
    },
    Undo(String),
    UndoTo {
        operation_id: String,
        path: PathBuf,
    },
    Recycle {
        id: String,
    },
    DeleteInbox {
        id: String,
        path: PathBuf,
        hash: String,
    },
    ForgetHistory(String),
    Test(PathBuf),
    TestWithConfig {
        path: PathBuf,
        config: Config,
    },
    DiscoverModels,
    LoadChat(String),
    GenerateSummary(String),
    AskQuestion {
        id: String,
        question: String,
    },
    HashScan,
    Import {
        paths: Vec<PathBuf>,
        copy: bool,
    },
    Preview {
        path: PathBuf,
        page: usize,
        zoom: f32,
    },
    Exit,
}
#[derive(Debug)]
// Completed test results own their structured document; avoid changing the
// existing GUI/event interface solely to shrink this low-frequency enum.
#[allow(clippy::large_enum_variant)]
pub enum Event {
    Snapshot {
        documents: Vec<Document>,
        operations: Vec<Operation>,
        directories: usize,
        paused: bool,
    },
    Status(String),
    Error(String),
    Models(Vec<String>),
    SummaryUpdated {
        id: String,
        error: Option<String>,
    },
    OcrRetryFinished {
        id: String,
        error: Option<String>,
    },
    TestResult(Document),
    ChatLoaded {
        id: String,
        messages: Vec<ChatMessage>,
        error: Option<String>,
    },
    ChatStatus {
        id: String,
        status: &'static str,
    },
    ChatUpdated {
        id: String,
        messages: Vec<ChatMessage>,
        busy: bool,
        error: Option<String>,
    },
    PreviewReady {
        path: PathBuf,
        page: usize,
        zoom: f32,
        image: image::RgbaImage,
    },
    Finished,
}
pub struct EngineHandle {
    pub sender: Sender<Command>,
    pub receiver: Receiver<Event>,
}

fn interrupts_processing(command: &Command) -> bool {
    matches!(
        command,
        Command::DeleteInbox { .. } | Command::Recycle { .. } | Command::ForgetHistory(_)
    )
}

fn queue_job(jobs: &Sender<Command>, pending_deletions: &AtomicUsize, command: Command) -> bool {
    let interrupt = interrupts_processing(&command);
    if interrupt {
        pending_deletions.fetch_add(1, Ordering::AcqRel);
    }
    if jobs.send(command).is_err() {
        if interrupt {
            pending_deletions.fetch_sub(1, Ordering::AcqRel);
        }
        return false;
    }
    true
}

pub fn spawn(app_dir: PathBuf, config: Config) -> Result<EngineHandle> {
    let store = Store::open(&app_dir.join("state.db"))?;
    let (sender, commands) = mpsc::channel();
    let (events, receiver) = mpsc::channel();
    let (jobs, job_rx) = mpsc::channel();
    let stopped = Arc::new(AtomicBool::new(false));
    let pending_deletions = Arc::new(AtomicUsize::new(0));
    let router_deletions = pending_deletions.clone();
    let stop_router = stopped.clone();
    let preview_dir = app_dir.clone();
    let preview_events = events.clone();
    let (previews, preview_rx) = mpsc::channel::<(PathBuf, usize, f32)>();
    std::thread::Builder::new()
        .name("scanpilot-preview".into())
        .spawn(move || {
            let pdf = PortablePdf::new(&preview_dir);
            let _cancellation =
                CancellationBridge::new(stop_router.clone(), vec![pdf.cancellation_handle()]);
            while let Ok(request) = preview_rx.recv() {
                let (path, page, zoom) = newest_preview_request(request, &preview_rx);
                if stop_router.load(Ordering::Relaxed) {
                    break;
                }
                let result = (|| -> Result<image::RgbaImage> {
                    let dir = preview_dir.join("work").join("preview");
                    std::fs::create_dir_all(&dir)?;
                    let output = dir.join(format!("{}.png", uuid::Uuid::new_v4()));
                    pdf.preview(&path, page, zoom, &output)?;
                    // PNG decoding is expensive; never do it on the GUI thread.
                    let image = image::open(&output)?.into_rgba8();
                    let mut old: Vec<_> = std::fs::read_dir(&dir)?
                        .filter_map(Result::ok)
                        .filter(|e| e.path().extension().is_some_and(|x| x == "png"))
                        .collect();
                    old.sort_by_key(|e| e.metadata().and_then(|m| m.modified()).ok());
                    let remove = old.len().saturating_sub(8);
                    for entry in old.into_iter().take(remove) {
                        if entry.path() != output {
                            let _ = std::fs::remove_file(entry.path());
                        }
                    }
                    Ok(image)
                })();
                match result {
                    Ok(image) => {
                        let _ = preview_events.send(Event::PreviewReady {
                            path,
                            page,
                            zoom,
                            image,
                        });
                    }
                    Err(e) => {
                        let _ = preview_events.send(Event::Error(format!("Preview: {e:#}")));
                    }
                }
            }
        })?;
    let exit_flag = stopped.clone();
    let (chat_jobs, chat_rx) = mpsc::channel();
    let chat_dir = app_dir.clone();
    let chat_config = config.clone();
    let chat_events = events.clone();
    let chat_stopped = stopped.clone();
    let chat_store = Store::open(&app_dir.join("state.db"))?;
    let chat_thread = std::thread::Builder::new()
        .name("scanpilot-chat".into())
        .spawn(move || {
            let worker = Worker::new(chat_dir, chat_config, chat_store, chat_events, chat_stopped);
            let mut worker = worker;
            let mut client = None;
            loop {
                if worker.stopped.load(Ordering::Acquire) {
                    break;
                }
                let command = match chat_rx.recv_timeout(Duration::from_millis(100)) {
                    Ok(command) => command,
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                };
                match command {
                    Command::LoadChat(id) => {
                        let result = worker.store.chat_messages(&id);
                        let (messages, error) = match result {
                            Ok(messages) => (messages, None),
                            Err(error) => (vec![], Some(format!("{error:#}"))),
                        };
                        let _ = worker.events.send(Event::ChatLoaded {
                            id,
                            messages,
                            error,
                        });
                    }
                    Command::AskQuestion { id, question } => {
                        if let Err(error) = worker.ask_question(&id, &question, &mut client) {
                            worker.error(format!("Chat: {error:#}"));
                        }
                    }
                    Command::Configure(config) => {
                        if config.validate().is_ok() {
                            worker.config = config;
                            client = None;
                        }
                    }
                    Command::SetQuestionWebSearch(enabled) => {
                        worker.config.codex.question_web_search = enabled;
                        client = None;
                    }
                    Command::Exit => break,
                    _ => {}
                }
            }
        })?;
    std::thread::Builder::new()
        .name("scanpilot-router".into())
        .spawn(move || {
            for command in commands {
                match command {
                    command @ (Command::LoadChat(_) | Command::AskQuestion { .. }) => {
                        let _ = chat_jobs.send(command);
                    }
                    Command::Configure(config) => {
                        let _ = chat_jobs.send(Command::Configure(config.clone()));
                        let _ = jobs.send(Command::Configure(config));
                    }
                    Command::SetQuestionWebSearch(enabled) => {
                        let _ = chat_jobs.send(Command::SetQuestionWebSearch(enabled));
                        let _ = jobs.send(Command::SetQuestionWebSearch(enabled));
                    }
                    Command::Preview { path, page, zoom } => {
                        let _ = previews.send((path, page, zoom));
                    }
                    Command::Exit => {
                        exit_flag.store(true, Ordering::Relaxed);
                        let _ = chat_jobs.send(Command::Exit);
                        let _ = jobs.send(Command::Exit);
                        break;
                    }
                    other => {
                        if !queue_job(&jobs, &router_deletions, other) {
                            break;
                        }
                    }
                }
            }
            exit_flag.store(true, Ordering::Release);
        })?;
    std::thread::Builder::new()
        .name("scanpilot-worker".into())
        .spawn(move || {
            let mut worker = Worker::new(app_dir, config, store, events, stopped);
            worker.pending_deletions = pending_deletions;
            if let Err(e) = worker.run(job_rx) {
                worker.error(format!("Worker stopped: {e:#}"));
            }
            worker.stopped.store(true, Ordering::Release);
            let _ = chat_thread.join();
            let _ = worker.events.send(Event::Finished);
        })?;
    Ok(EngineHandle { sender, receiver })
}

type PreviewRequest = (PathBuf, usize, f32);

fn newest_preview_request(
    initial: PreviewRequest,
    receiver: &Receiver<PreviewRequest>,
) -> PreviewRequest {
    receiver.try_iter().last().unwrap_or(initial)
}

struct Worker {
    app_dir: PathBuf,
    config: Config,
    store: Store,
    events: Sender<Event>,
    stopped: Arc<AtomicBool>,
    pending_deletions: Arc<AtomicUsize>,
    paused: bool,
    directories: Vec<index::Directory>,
    stable: HashMap<PathBuf, (u64, SystemTime, Instant)>,
    skipped: HashSet<PathBuf>,
    summary_attempted: HashSet<String>,
    observed: HashMap<PathBuf, (u64, SystemTime)>,
    last_scan: Instant,
    last_index: Instant,
}

impl Worker {
    fn new(
        app_dir: PathBuf,
        config: Config,
        store: Store,
        events: Sender<Event>,
        stopped: Arc<AtomicBool>,
    ) -> Self {
        Self {
            app_dir,
            config,
            store,
            events,
            stopped,
            pending_deletions: Arc::new(AtomicUsize::new(0)),
            paused: false,
            directories: vec![],
            stable: HashMap::new(),
            observed: HashMap::new(),
            skipped: HashSet::new(),
            summary_attempted: HashSet::new(),
            last_scan: Instant::now() - Duration::from_secs(3600),
            last_index: Instant::now() - Duration::from_secs(3600),
        }
    }
}

/// Bridge shutdown and pending deletions to cancellable native/PDF and HTTP backends.
/// Dropping the guard promptly stops its monitor after the job finishes.
struct CancellationBridge {
    done: Sender<()>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl CancellationBridge {
    fn new(stopped: Arc<AtomicBool>, handles: Vec<Arc<AtomicBool>>) -> Self {
        Self::with_pending_deletions(stopped, Arc::new(AtomicUsize::new(0)), handles)
    }

    fn with_pending_deletions(
        stopped: Arc<AtomicBool>,
        pending_deletions: Arc<AtomicUsize>,
        handles: Vec<Arc<AtomicBool>>,
    ) -> Self {
        let (done, receiver) = mpsc::channel();
        let thread = std::thread::spawn(move || {
            loop {
                if stopped.load(Ordering::Acquire) || pending_deletions.load(Ordering::Acquire) > 0
                {
                    for handle in handles {
                        handle.store(true, Ordering::Release);
                    }
                    return;
                }
                match receiver.recv_timeout(Duration::from_millis(40)) {
                    Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => return,
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                }
            }
        });
        Self {
            done,
            thread: Some(thread),
        }
    }
}

impl Drop for CancellationBridge {
    fn drop(&mut self) {
        let _ = self.done.send(());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Worker {
    fn status(&self, message: impl Into<String>) {
        let _ = self.events.send(Event::Status(message.into()));
    }
    fn error(&self, message: impl Into<String>) {
        let message = message.into();
        tracing::warn!("{message}");
        let _ = self.events.send(Event::Error(message));
    }
    fn snapshot(&self) -> Result<()> {
        let _ = self.events.send(Event::Snapshot {
            documents: self.store.documents()?,
            operations: self.store.operations()?,
            directories: self.directories.len(),
            paused: self.paused,
        });
        Ok(())
    }
    fn run(&mut self, commands: Receiver<Command>) -> Result<()> {
        self.backfill_profiles()?;
        // Recover using the journal, never infer success from a missing source alone.
        for warning in filing::recover_with_warnings(&self.store)? {
            self.error(format!("Filesystem recovery requires review: {warning}"));
        }
        if let Err(error) = crate::backup::clean_workspaces(&self.store) {
            tracing::warn!("Old PDF working copies retained: {error:#}");
        }
        let unfinished: HashSet<_> = self
            .store
            .operations()?
            .into_iter()
            .filter(|operation| {
                !["completed", "undone", "aborted"].contains(&operation.status.as_str())
            })
            .map(|operation| operation.document_id)
            .collect();
        for mut doc in self.store.documents()? {
            if unfinished.contains(&doc.id) {
                doc.status = "failed".into();
                doc.error = Some("An interrupted filesystem operation requires manual recovery. Source files have been retained where possible.".into());
                self.store.save(&doc)?;
            } else if ![
                "ready_to_file",
                "filed",
                "duplicate",
                "failed",
                "missing",
                "deleted",
                "queued",
                "retry_pending",
            ]
            .contains(&doc.status.as_str())
            {
                doc.status = "queued".into();
                self.store.save(&doc)?;
            }
        }
        self.refresh_index();
        self.skip_existing_files();
        let (watch_tx, watch_rx) = mpsc::sync_channel(1);
        let mut watcher = match notify::recommended_watcher(
            move |event: notify::Result<notify::Event>| {
                if let Ok(event) = event {
                    // Access events generated by reading OCR inputs must not cause hot loops.
                    if !matches!(event.kind, notify::EventKind::Access(_)) {
                        let _ = watch_tx.try_send(());
                    }
                }
            },
        ) {
            Ok(watcher) => Some(watcher),
            Err(error) => {
                self.error(format!("Filesystem watcher unavailable; periodic reconciliation remains active: {error}"));
                None
            }
        };
        let mut watched = HashMap::<PathBuf, bool>::new();
        self.snapshot()?;
        loop {
            if self.stopped.load(Ordering::Relaxed) {
                break;
            }
            let first = match commands.recv_timeout(Duration::from_millis(500)) {
                Ok(command) => Some(command),
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => None,
            };
            // Finish queued user actions before starting another expensive background job.
            for command in first.into_iter().chain(commands.try_iter()) {
                if matches!(command, Command::Exit) {
                    self.stopped.store(true, Ordering::Release);
                    break;
                }
                let interrupt = interrupts_processing(&command);
                let result = self.command(command);
                if interrupt {
                    self.pending_deletions.fetch_sub(1, Ordering::AcqRel);
                }
                if let Err(e) = result {
                    self.error(format!("{e:#}"));
                }
                self.snapshot()?;
            }
            if self.stopped.load(Ordering::Acquire) {
                break;
            }
            let desired: HashMap<_, _> = self
                .config
                .profiles()
                .into_iter()
                .filter(|p| p.inbox.path.is_dir())
                .map(|p| (p.inbox.path, p.inbox.recursive))
                .collect();
            if let Some(watcher) = watcher.as_mut() {
                watched.retain(|path, recursive| {
                    if desired.get(path) == Some(recursive) {
                        true
                    } else {
                        let _ = watcher.unwatch(path);
                        false
                    }
                });
                for (path, recursive) in desired {
                    if watched.contains_key(&path) {
                        continue;
                    }
                    match watcher.watch(
                        &path,
                        if recursive {
                            notify::RecursiveMode::Recursive
                        } else {
                            notify::RecursiveMode::NonRecursive
                        },
                    ) {
                        Ok(()) => {
                            watched.insert(path, recursive);
                        }
                        Err(error) => self.error(format!(
                            "Cannot watch {} ; periodic reconciliation remains active: {error}",
                            path.display()
                        )),
                    }
                }
            }
            let changed = watch_rx.try_iter().count() > 0;
            if self.config.general.setup_complete && !self.paused {
                if changed
                    || self.last_scan.elapsed().as_secs() >= self.config.advanced.reconcile_seconds
                    || !self.stable.is_empty()
                {
                    if let Err(error) = self.reconcile() {
                        self.error(format!("Inbox reconciliation: {error:#}"));
                    }
                    self.last_scan = Instant::now();
                }
                if self.last_index.elapsed().as_secs()
                    >= self.config.archive.refresh_seconds.max(10)
                {
                    self.refresh_index();
                }
                if let Some(mut doc) = self.store.documents()?.into_iter().find(|d| {
                    (d.status == "queued" || d.status == "retry_pending")
                        && d.retry_after <= chrono::Utc::now().timestamp()
                }) {
                    if let Err(e) = self.process(&mut doc, false) {
                        if self.stopped.load(Ordering::Acquire) {
                            doc.status = "queued".into();
                            doc.error =
                                Some("Processing stopped; completed stages are retained.".into());
                            self.store.save(&doc)?;
                            break;
                        }
                        if self.pending_deletions.load(Ordering::Acquire) > 0 {
                            // Yield to deletion without charging a retry or discarding saved stages.
                            doc.status = "queued".into();
                            doc.error = None;
                            self.store.save(&doc)?;
                            self.snapshot()?;
                            continue;
                        }
                        doc.attempts += 1;
                        let transient = doc.attempts <= self.config.advanced.max_retries;
                        doc.status = if transient { "retry_pending" } else { "failed" }.into();
                        doc.retry_after = chrono::Utc::now().timestamp()
                            + (10_i64 * 2_i64.pow(doc.attempts.min(8)))
                            + i64::from(rand::random::<u8>() % 7);
                        doc.error = Some(format!("{e:#}"));
                        self.store.save(&doc)?;
                        self.error(format!("{}: {e:#}", doc.original_name));
                        if !transient
                            && self.config.notifications.enabled
                            && self.config.notifications.on_error
                        {
                            let _ = crate::platform::notify(
                                &self.app_dir,
                                &doc.id,
                                "ScanPilot: review needed",
                                &format!("{}: {e}", doc.original_name),
                            );
                        }
                    }
                    self.snapshot()?;
                } else if let Some(doc) = self.store.documents()?.into_iter().find(|d| {
                    !self.summary_attempted.contains(&d.id)
                        && !d.pages.is_empty()
                        && d.metadata
                            .as_ref()
                            .is_some_and(|m| m.detailed_summary.trim().is_empty())
                }) {
                    // Legacy profiles use their saved text, even when the PDF
                    // has disappeared. One attempt per run avoids offline hot loops.
                    self.summary_attempted.insert(doc.id.clone());
                    self.command(Command::GenerateSummary(doc.id.clone()))?;
                    if self.pending_deletions.load(Ordering::Acquire) > 0 {
                        self.summary_attempted.remove(&doc.id);
                    }
                }
            }
        }
        self.status("Stopped safely. Completed stages are saved.");
        self.stopped.store(true, Ordering::Release);
        Ok(())
    }
    fn inbox_files(&self) -> Vec<PathBuf> {
        self.config
            .profiles()
            .iter()
            .flat_map(|profile| self.profile_files(profile))
            .collect()
    }

    fn skip_existing_files(&mut self) {
        for profile in self.config.profiles() {
            if !profile.inbox.process_existing {
                self.skipped.extend(self.profile_files(&profile));
            }
        }
    }

    fn profile_files(&self, profile: &crate::config::FolderProfile) -> Vec<PathBuf> {
        if !profile.inbox.path.is_dir() {
            return vec![];
        }
        let app_dir = self.app_dir.canonicalize().ok();
        walkdir::WalkDir::new(&profile.inbox.path)
            .follow_links(false)
            .max_depth(if profile.inbox.recursive {
                usize::MAX
            } else {
                1
            })
            .into_iter()
            .filter_entry(|entry| {
                !index::is_reparse(entry.path())
                    && !profile.excluded_paths.iter().any(|excluded| {
                        excluded.canonicalize().is_ok_and(|excluded| {
                            entry
                                .path()
                                .canonicalize()
                                .is_ok_and(|path| path.starts_with(excluded))
                        })
                    })
                    && !app_dir.as_ref().is_some_and(|app| {
                        entry
                            .path()
                            .canonicalize()
                            .is_ok_and(|path| path.starts_with(app))
                    })
            })
            .filter_map(Result::ok)
            .filter(|e| {
                e.file_type().is_file()
                    && e.path()
                        .extension()
                        .is_some_and(|x| x.eq_ignore_ascii_case("pdf"))
            })
            .filter(|e| {
                !e.file_name()
                    .to_string_lossy()
                    .to_lowercase()
                    .starts_with(".scanpilot-")
            })
            .filter_map(|e| e.path().canonicalize().ok())
            .collect()
    }
    fn reconcile(&mut self) -> Result<()> {
        let mut docs = self.store.documents()?;
        let files = self.inbox_files();
        self.stable.retain(|p, _| files.contains(p));
        self.observed.retain(|p, _| files.contains(p));
        self.skipped.retain(|p| files.contains(p));
        for path in files {
            let Some(profile) = self.config.profile_for_path(&path) else {
                continue;
            };
            if self.skipped.contains(&path) {
                continue;
            }
            let metadata = match path.metadata() {
                Ok(m) => m,
                Err(_) => continue,
            };
            let modified = metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            let signature = (metadata.len(), modified);
            let known = docs.iter().position(|d| {
                Path::new(&d.path) == path
                    || Path::new(&d.path)
                        .canonicalize()
                        .is_ok_and(|known| known == path)
            });
            if let Some(i) = known {
                if docs[i].status == "deleted" {
                    continue;
                }
                // Preserve subsecond precision and size; persisted second-resolution
                // timestamps are not a safe change detector. Rehash on every restart.
                if !["missing", "filed", "deleted"].contains(&docs[i].status.as_str())
                    && self.observed.get(&path) == Some(&signature)
                {
                    continue;
                }
            }
            let entry = self.stable.entry(path.clone()).or_insert((
                signature.0,
                signature.1,
                Instant::now(),
            ));
            if (entry.0, entry.1) != signature {
                *entry = (signature.0, signature.1, Instant::now());
                continue;
            }
            if entry.2.elapsed().as_secs() < profile.inbox.settle_seconds {
                continue;
            }
            if std::fs::File::open(&path).is_err() {
                continue;
            }
            if let Err(e) = filing::validate_pdf(&path) {
                self.status(format!(
                    "Waiting for a complete readable PDF: {} ({e})",
                    path.display()
                ));
                continue;
            }
            let hash = match filing::hash_file(&path) {
                Ok(hash) => hash,
                Err(error) => {
                    self.status(format!(
                        "Waiting for readable PDF: {} ({error})",
                        path.display()
                    ));
                    continue;
                }
            };
            if let Some(i) = known {
                if docs[i].current_hash == hash {
                    if ["missing", "filed"].contains(&docs[i].status.as_str()) {
                        docs[i].status = if docs[i].metadata.is_some() && !docs[i].names.is_empty()
                        {
                            "ready_to_file"
                        } else {
                            "queued"
                        }
                        .into();
                        docs[i].error = None;
                    }
                    docs[i].modified_at = modified
                        .duration_since(SystemTime::UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_secs() as i64;
                    self.store.save(&docs[i])?;
                } else {
                    let mut doc = Document::new(&path, hash);
                    doc.folder_profile_id = profile.id.clone();
                    doc.id = docs[i].id.clone();
                    doc.original_name = docs[i].original_name.clone();
                    doc.original_hash = docs[i].original_hash.clone();
                    doc.fallback_date = docs[i].fallback_date.clone();
                    doc.created_at = docs[i].created_at.or(doc.created_at);
                    doc.modified_at = modified
                        .duration_since(SystemTime::UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_secs() as i64;
                    self.store.save(&doc)?;
                    docs[i] = doc;
                }
            } else {
                // A user moved/renamed an existing tracked document: retain stable identity.
                if let Some(old) = docs
                    .iter_mut()
                    .find(|d| d.current_hash == hash && !Path::new(&d.path).exists())
                {
                    old.path = path.to_string_lossy().into();
                    old.folder_profile_id = profile.id.clone();
                    if ["missing", "filed"].contains(&old.status.as_str()) {
                        old.status = if old.metadata.is_some() && !old.names.is_empty() {
                            "ready_to_file"
                        } else {
                            "queued"
                        }
                        .into();
                        old.error = None;
                    }
                    self.store.save(old)?;
                } else {
                    let mut doc = Document::new(&path, hash);
                    doc.folder_profile_id = profile.id.clone();
                    self.store.save(&doc)?;
                    docs.push(doc);
                }
            }
            self.observed.insert(path.clone(), signature);
            self.stable.remove(&path);
        }
        for mut doc in self.store.documents()? {
            if !Path::new(&doc.path).exists()
                && !["missing", "deleted", "filed"].contains(&doc.status.as_str())
            {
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
                self.status(format!(
                    "Indexed {} archive directories (directory names only)",
                    dirs.len()
                ));
                self.directories = dirs;
            }
            Err(e) => self.error(format!("Directory index: {e:#}")),
        }
        self.last_index = Instant::now();
    }
    fn transition(&self, doc: &mut Document, status: &str, test: bool) -> Result<()> {
        doc.status = status.into();
        self.status(format!("{status}: {}", doc.original_name));
        if !test {
            self.store.save(doc)?;
            self.snapshot()?;
        }
        Ok(())
    }
    fn check_cancel(&self) -> Result<()> {
        if self.stopped.load(Ordering::Relaxed) {
            bail!("Processing cancelled; stage retained");
        }
        ensure!(
            self.pending_deletions.load(Ordering::Acquire) == 0,
            "Processing interrupted for a pending deletion; completed stages are retained"
        );
        Ok(())
    }
    fn cancellation_bridge(&self, handles: Vec<Arc<AtomicBool>>) -> CancellationBridge {
        CancellationBridge::with_pending_deletions(
            self.stopped.clone(),
            self.pending_deletions.clone(),
            handles,
        )
    }
    fn process(&mut self, doc: &mut Document, test: bool) -> Result<()> {
        self.check_cancel()?;
        let pdf = PortablePdf::new(&self.app_dir);
        let llm = Ollama::selected(&self.config, &self.app_dir)?;
        let _cancellation =
            self.cancellation_bridge(vec![pdf.cancellation_handle(), llm.cancellation_handle()]);
        self.process_with_backends(doc, test, &pdf, &llm)
    }

    fn check_source(&self, doc: &Document) -> Result<()> {
        ensure!(
            filing::hash_file(Path::new(&doc.path))? == doc.current_hash,
            "Source changed; reconcile before retry"
        );
        Ok(())
    }

    fn ensure_no_pending_operations(&self, id: &str) -> Result<()> {
        ensure!(
            !self
                .store
                .operations()?
                .iter()
                .any(|operation| operation.document_id == id
                    && !["completed", "undone", "aborted"].contains(&operation.status.as_str())),
            "An interrupted filesystem operation requires manual recovery before this document can be modified"
        );
        Ok(())
    }

    fn ensure_inbox_document(&self, document: &Document) -> Result<()> {
        ensure!(
            !["filed", "deleted"].contains(&document.status.as_str()),
            "Filed or deleted documents cannot be automatically reprocessed or recycled"
        );
        let path = Path::new(&document.path);
        ensure!(!index::is_reparse(path), "Document is a reparse point");
        index::canonical_directory(
            path.parent()
                .context("Document requires a parent directory")?,
        )?;
        ensure!(
            self.config.profile_for_path(path).is_some(),
            "This action is restricted to the configured input folders"
        );
        Ok(())
    }

    fn retry_from_details(&mut self, id: &str, correction: bool) -> Result<()> {
        let doc = self.find(id)?;
        self.ensure_inbox_document(&doc)?;
        if correction {
            return self.command(Command::Reanalyze(id.into()));
        }
        let warnings = filing::recover_document(&self.store, id)?;
        ensure!(
            warnings.is_empty(),
            "The interrupted file operation cannot be recovered safely. No ambiguous files were overwritten. Review the operation history before retrying: {}",
            warnings.join("\n")
        );
        let recovered = self.find(id)?;
        if recovered.status == "filed" {
            self.status(
                "The interrupted move was recovered successfully; the document is already filed.",
            );
            return Ok(());
        }
        self.command(Command::Retry(id.into()))
    }

    fn delete_inbox(
        &self,
        id: &str,
        confirmed_path: &Path,
        confirmed_hash: &str,
        recycle: impl FnOnce(&Path) -> Result<()>,
    ) -> Result<()> {
        let mut doc = self.find(id)?;
        ensure!(
            Path::new(&doc.path) == confirmed_path && doc.current_hash == confirmed_hash,
            "Document changed since the deletion dialog was opened; review it again"
        );
        self.ensure_inbox_document(&doc)?;
        self.ensure_no_pending_operations(id)?;
        self.check_source(&doc)?;
        // Only the confirmed inbox file is recycled. Retain its OCR/profile in history.
        recycle(confirmed_path)?;
        doc.status = "deleted".into();
        doc.error = None;
        self.store.remove_hash(confirmed_path)?;
        self.store.save(&doc)
    }

    fn forget_history(&self, id: &str) -> Result<()> {
        let doc = self.find(id)?;
        self.ensure_no_pending_operations(id)?;
        ensure!(
            !self.inbox_files().iter().any(|path| {
                Path::new(&doc.path)
                    .canonicalize()
                    .is_ok_and(|current| current == *path)
            }),
            "This document is currently in the inbox; history removal does not delete inbox files"
        );
        self.store.forget_document(id)
    }

    fn process_with_backends(
        &mut self,
        doc: &mut Document,
        test: bool,
        pdf: &dyn PdfBackend,
        llm: &dyn LlmBackend,
    ) -> Result<()> {
        let config = self.config.document_config(doc);
        let profile = self.config.document_profile(doc);
        let perform_ocr = profile.as_ref().is_none_or(|p| p.perform_ocr);
        if let Some(profile) = &profile {
            doc.folder_profile_id = profile.id.clone();
        }
        let path = PathBuf::from(&doc.path);
        filing::validate_pdf(&path)?;
        ensure!(
            std::fs::metadata(&path)?.len()
                <= self.config.ocr.max_pdf_mb.saturating_mul(1024 * 1024),
            "PDF exceeds the configured file-size limit"
        );
        self.check_source(doc)?;
        if !test {
            self.ensure_no_pending_operations(&doc.id)?;
            self.ensure_inbox_document(doc)?;
            crate::backup::ensure_snapshot(&self.store, doc)?;
        }
        if doc.pages.is_empty() {
            self.transition(
                doc,
                if perform_ocr {
                    "OCR"
                } else {
                    "extracting_text"
                },
                test,
            )?;
            let pages = if perform_ocr {
                pdf.ocr(&path, &config)?
            } else {
                pdf.extract_text(&path, &config)?
            };
            self.check_source(doc)?;
            crate::pdf::validate_pages(&pages)?;
            doc.pages = pages;
            populate_profile(doc);
            if !test {
                self.store.save(doc)?;
            }
        }
        self.check_cancel()?;
        if config.ocr.llm_correction && doc.corrected_pages.is_empty() {
            self.transition(doc, "correcting", test)?;
            let result = crate::correction::correct_document(
                &doc.pages,
                &config,
                pdf,
                llm,
                &path,
                &self.app_dir,
                || {
                    self.check_cancel()?;
                    self.check_source(doc)
                },
            )?;
            self.check_source(doc)?;
            doc.corrected_pages = result.pages;
            doc.correction_state = result.state;
            doc.correction_fallback_pages = result.fallback_pages;
            for warning in result.warnings {
                add_warning(doc, warning);
            }
            populate_profile(doc);
            if !test {
                self.store.save(doc)?;
            }
        } else if config.ocr.llm_correction {
            crate::correction::validate_coverage(&doc.pages, &doc.corrected_pages)?;
            if doc.correction_state == CorrectionState::Pending {
                doc.correction_state = CorrectionState::Completed;
            }
        } else {
            doc.correction_state = CorrectionState::Disabled;
        }
        self.check_cancel()?;
        let pages = if config.ocr.llm_correction {
            &doc.corrected_pages
        } else {
            &doc.pages
        };
        if doc.metadata.is_none() {
            let pages = pages.clone();
            self.transition(doc, "analyzing", test)?;
            let mut metadata = if let Some(profile) = &profile {
                llm.analyze_profile(&pages, profile, &doc.fallback_date)?
            } else {
                llm.analyze_named(&pages, &config.naming, &doc.fallback_date)?
            };
            if metadata.document_date.is_none() {
                metadata.document_date = naming::explicit_document_date(&pages);
            }
            self.check_source(doc)?;
            // Recipient profiles need validated destination context before any
            // filename suggestion is complete. Do not persist provisional names.
            doc.names = if profile
                .as_ref()
                .is_some_and(|profile| !profile.persons.is_empty())
            {
                vec![]
            } else {
                naming::generate(&metadata, &doc.fallback_date, &config.naming)?
            };
            doc.metadata = Some(metadata);
            populate_profile(doc);
            if !test {
                self.store.save(doc)?;
            }
        }
        self.check_cancel()?;
        if config.ocr.replace_pdf_text_layer && doc.correction_state == CorrectionState::Fallback {
            doc.text_layer_rewrite_skipped = true;
            add_warning(doc,"PDF text-layer replacement was skipped because AI correction could not be verified. The original PDF content is retained.".into());
        }
        if config.ocr.replace_pdf_text_layer
            && !test
            && doc.original_hash == doc.current_hash
            && !doc.text_layer_rewrite_skipped
        {
            self.check_source(doc)?;
            self.transition(doc, "rewriting", test)?;
            let corrected = if config.ocr.llm_correction {
                &doc.corrected_pages
            } else {
                &doc.pages
            };
            let corrected = corrected.clone();
            match crate::backup::rewrite_document(&self.store, doc, |working_copy| {
                pdf.rewrite(working_copy, &corrected, &config)
            }) {
                Ok(()) => {}
                Err(error) => {
                    self.check_cancel()?;
                    self.check_source(doc)?;
                    self.ensure_no_pending_operations(&doc.id)?;
                    doc.text_layer_rewrite_skipped = true;
                    add_warning(
                        doc,
                        format!(
                            "PDF text-layer replacement was not safe or available and was skipped: {error}. Original PDF content retained; analysis and filing remain available."
                        ),
                    );
                }
            }
            self.store.save(doc)?;
        }
        if !test {
            doc.duplicate_paths = self.store.hash_matches(&doc.original_hash, &doc.id)?;
            if doc.current_hash != doc.original_hash {
                doc.duplicate_paths
                    .extend(self.store.hash_matches(&doc.current_hash, &doc.id)?);
            }
            doc.duplicate_paths.retain(|p| {
                p != &doc.path
                    && !index::is_reparse(Path::new(p))
                    && filing::hash_file(Path::new(p))
                        .is_ok_and(|hash| hash == doc.original_hash || hash == doc.current_hash)
            });
            doc.duplicate_paths.sort();
            doc.duplicate_paths.dedup();
            if profile
                .as_ref()
                .is_none_or(|profile| profile.persons.is_empty())
            {
                self.rename_analyzed_document(doc, &config)?;
            }
        }
        self.check_cancel()?;
        self.transition(doc, "classifying", test)?;
        let metadata = doc.metadata.as_ref().context("No metadata")?;
        let mut classification_error = None;
        let directories: Vec<_> = self
            .directories
            .iter()
            .filter(|directory| !index::excluded(&config, &directory.path, Some(&self.app_dir)))
            .cloned()
            .collect();
        let fixed = profile
            .as_ref()
            .filter(|p| p.target_mode == crate::config::TargetMode::Fixed);
        let candidates = if fixed.is_some() {
            vec![]
        } else if self.config.archive.use_embeddings
            && self.config.provider == crate::config::LlmProvider::Local
        {
            match crate::embedding::retrieve(
                &self.config,
                &self.app_dir,
                metadata,
                &directories,
                self.config.archive.candidate_limit,
            ) {
                Ok(candidates) => candidates,
                Err(error) => {
                    classification_error = Some(format!(
                        "Renaming succeeded, but embedding destination retrieval failed: {error:#}. Select an installed embedding model or disable embeddings, then retry suggestions. No lexical fallback was used."
                    ));
                    vec![]
                }
            }
        } else {
            index::retrieve(&directories, metadata, self.config.archive.candidate_limit)
        };
        doc.destinations = if let Some(profile) = fixed {
            let destination = Destination {
                directory_id: String::new(),
                path: profile.fixed_target.to_string_lossy().into(),
                reason: format!("Fixed target: {}", profile.name),
                new_components: vec![],
            };
            index::preview_destination(&config, &destination)?;
            vec![destination]
        } else if candidates.is_empty() {
            vec![]
        } else {
            let ranking = if let Some(profile) = &profile {
                llm.rank_profile(
                    metadata,
                    &candidates,
                    profile,
                    if config.ocr.llm_correction {
                        &doc.corrected_pages
                    } else {
                        &doc.pages
                    },
                )
            } else {
                llm.rank(metadata, &candidates)
            };
            match ranking {
                Ok(destinations) => index::refine_destinations(&candidates, metadata, destinations),
                Err(error) => {
                    classification_error = Some(format!(
                        "Renaming succeeded, but destination suggestions failed: {error:#}. Retry suggestions or select an archive folder manually."
                    ));
                    vec![]
                }
            }
        };
        // Model-provided identifiers are never filesystem authority.
        doc.destinations.retain(|d| {
            (fixed.is_some()
                || candidates.iter().any(|known| {
                    known.id == d.directory_id && known.path.to_string_lossy() == d.path
                }))
                && index::preview_destination(&config, d).is_ok()
        });
        if let Some(profile) = profile
            .as_ref()
            .filter(|profile| !profile.persons.is_empty())
        {
            let pages = if config.ocr.llm_correction {
                &doc.corrected_pages
            } else {
                &doc.pages
            };
            doc.names = llm.recipient_names(
                pages,
                metadata,
                profile,
                &doc.destinations,
                &doc.fallback_date,
            )?;
        }
        self.check_cancel()?;
        self.check_source(doc)?;
        if !test
            && profile
                .as_ref()
                .is_some_and(|profile| !profile.persons.is_empty())
        {
            self.rename_analyzed_document(doc, &config)?;
        }
        self.check_cancel()?;
        self.check_source(doc)?;
        doc.status = if doc.duplicate_paths.is_empty() {
            "ready_to_file"
        } else {
            "duplicate"
        }
        .into();
        doc.error = classification_error;
        doc.attempts = 0;
        doc.retry_after = 0;
        if !test {
            self.store.save(doc)?;
            if self.config.notifications.enabled
                && ((doc.status == "duplicate" && self.config.notifications.on_duplicate)
                    || (doc.status != "duplicate" && self.config.notifications.on_rename))
            {
                let name = Path::new(&doc.path)
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy();
                let folder = doc
                    .destinations
                    .first()
                    .map(|d| d.path.as_str())
                    .unwrap_or("Choose a destination in ScanPilot");
                let _ = crate::platform::notify(
                    &self.app_dir,
                    &doc.id,
                    "ScanPilot: ready for review",
                    &format!("{name}\n{folder}"),
                );
            }
        }
        Ok(())
    }

    fn rename_analyzed_document(&mut self, doc: &mut Document, config: &Config) -> Result<()> {
        let already_renamed = self.store.operations()?.iter().any(|operation| {
            operation.document_id == doc.id
                && operation.kind == "rename"
                && operation.status == "completed"
                && operation.hash == doc.current_hash
                && operation.destination == doc.path
        });
        if !already_renamed {
            self.transition(doc, "renaming", false)?;
            let source = PathBuf::from(&doc.path);
            let desired = naming::available_path(
                source.parent().context("No parent folder")?,
                doc.names.first().context("No valid filename")?,
                config.naming.max_filename_chars,
                Some(&source),
            )?;
            if desired != source {
                filing::move_document(&self.store, doc, &desired, "rename")?;
            }
        }
        Ok(())
    }
    fn find(&self, id: &str) -> Result<Document> {
        self.store
            .document(id)?
            .context("Saved document profile no longer exists")
    }
    fn backfill_profiles(&self) -> Result<()> {
        for mut document in self.store.documents()? {
            let creation = document
                .created_at
                .is_none()
                .then(|| crate::model::file_creation_timestamp(Path::new(&document.path)))
                .flatten();
            let missing_summary = document
                .metadata
                .as_ref()
                .is_some_and(|m| m.summary.trim().is_empty() && !m.description.trim().is_empty());
            let repair = recoverable_correction_failure(&document);
            let legacy_completed = document.correction_state == CorrectionState::Pending
                && !document.corrected_pages.is_empty()
                && crate::correction::validate_coverage(&document.pages, &document.corrected_pages)
                    .is_ok();
            if document.values_version < crate::values::VERSION
                || missing_summary
                || repair
                || legacy_completed
                || creation.is_some()
            {
                document.created_at = document.created_at.or(creation);
                if legacy_completed {
                    document.correction_state = CorrectionState::Completed;
                }
                if repair {
                    document.status = "queued".into();
                    document.error = None;
                    document.attempts = 0;
                    document.retry_after = 0;
                }
                populate_profile(&mut document);
                self.store.save(&document)?;
            }
        }
        Ok(())
    }

    fn chat_update(&self, id: &str, busy: bool, error: Option<String>) -> Result<()> {
        let (messages, busy, error) = match self.store.chat_messages(id) {
            Ok(messages) => (messages, busy, error),
            Err(read_error) => (
                vec![],
                false,
                Some(format!("Cannot load saved chat: {read_error:#}")),
            ),
        };
        let _ = self.events.send(Event::ChatUpdated {
            id: id.into(),
            messages,
            busy,
            error,
        });
        Ok(())
    }

    fn chat_status(&self, id: &str, status: &'static str) {
        let _ = self.events.send(Event::ChatStatus {
            id: id.into(),
            status,
        });
    }

    fn question_document(&self, id: &str, pdf: &dyn PdfBackend) -> Result<Document> {
        self.chat_status(id, "Loading saved document text…");
        let mut document = self.find(id)?;
        if !document.has_ocr_text() {
            let config = self.config.document_config(&document);
            let perform_ocr = self
                .config
                .document_profile(&document)
                .is_none_or(|p| p.perform_ocr);
            self.chat_status(
                id,
                if perform_ocr {
                    "No saved text: running local OCR…"
                } else {
                    "Reading embedded PDF text…"
                },
            );
            let path = Path::new(&document.path);
            filing::validate_pdf(path)?;
            ensure!(
                std::fs::metadata(path)?.len()
                    <= self.config.ocr.max_pdf_mb.saturating_mul(1024 * 1024),
                "PDF exceeds the configured file-size limit"
            );
            self.check_source(&document)?;
            let pages = if perform_ocr {
                pdf.ocr(path, &config)?
            } else {
                pdf.extract_text(path, &config)?
            };
            self.check_cancel()?;
            self.check_source(&document)?;
            crate::pdf::validate_pages(&pages)?;
            self.chat_status(id, "Saving recognized document text…");
            document = self.store.save_question_ocr(&document, pages)?;
        }
        ensure!(
            document.has_ocr_text(),
            "OCR did not recognize any document text"
        );
        Ok(document)
    }

    fn ask_question(
        &self,
        id: &str,
        question: &str,
        cached_client: &mut Option<Ollama>,
    ) -> Result<()> {
        let mut user_saved = false;
        let result = (|| -> Result<()> {
            let question = question.trim();
            ensure!(
                !question.is_empty() && question.chars().count() <= 8000,
                "Enter a question of 1–8000 characters"
            );
            self.check_cancel()?;
            let pdf = PortablePdf::new(&self.app_dir);
            let _pdf_cancellation =
                CancellationBridge::new(self.stopped.clone(), vec![pdf.cancellation_handle()]);
            let document = self.question_document(id, &pdf)?;
            self.chat_status(id, "Preparing question and saved text…");
            if self
                .store
                .chat_messages(id)?
                .last()
                .is_some_and(|m| m.role == "user")
            {
                self.store.append_chat_message(&ChatMessage {
                    id:uuid::Uuid::new_v4().to_string(),document_id:id.into(),role:"assistant".into(),
                    content:"[ScanPilot status] The previous request ended without a saved answer. No document conclusion was produced.".into(),
                    created_at:chrono::Utc::now().to_rfc3339(),
                })?;
            }
            self.store.append_chat_message(&ChatMessage {
                id: uuid::Uuid::new_v4().to_string(),
                document_id: id.into(),
                role: "user".into(),
                content: question.into(),
                created_at: chrono::Utc::now().to_rfc3339(),
            })?;
            user_saved = true;
            self.chat_update(id, true, None)?;
            if cached_client.is_none() {
                *cached_client = Some(Ollama::selected(&self.config, &self.app_dir)?);
            }
            let client = cached_client.as_ref().unwrap();
            let _cancellation =
                CancellationBridge::new(self.stopped.clone(), vec![client.cancellation_handle()]);
            self.chat_status(id, "Sending text context / waiting for model answer…");
            let answer = client.answer_question(&document, &self.store.chat_messages(id)?)?;
            self.check_cancel()?;
            self.chat_status(id, "Saving answer…");
            self.store.append_chat_message(&ChatMessage {
                id: uuid::Uuid::new_v4().to_string(),
                document_id: id.into(),
                role: "assistant".into(),
                content: answer,
                created_at: chrono::Utc::now().to_rfc3339(),
            })?;
            Ok(())
        })();
        let mut error = result.err().map(|error| format!("{error:#}"));
        if user_saved && error.is_some()
            && let Err(write_error) = self.store.append_chat_message(&ChatMessage {
                id:uuid::Uuid::new_v4().to_string(),document_id:id.into(),role:"assistant".into(),
                content:"[ScanPilot status] The model request failed or was cancelled. No answer was produced. You can ask again after resolving the displayed error.".into(),
                created_at:chrono::Utc::now().to_rfc3339(),
            }) {
                error = Some(format!("{} The request status could not be saved: {write_error:#}",
                    error.as_deref().unwrap_or("Chat request failed.")));
        }
        self.chat_update(id, false, error)
    }

    fn test_with_config(&mut self, path: &Path, config: Config) -> Result<()> {
        config.validate()?;
        let pdf = PortablePdf::new(&self.app_dir);
        let llm = Ollama::selected(&config, &self.app_dir)?;
        let _cancellation =
            self.cancellation_bridge(vec![pdf.cancellation_handle(), llm.cancellation_handle()]);
        self.test_with_config_and_backends(path, config, &pdf, &llm)
    }

    fn test_with_config_and_backends(
        &mut self,
        path: &Path,
        config: Config,
        pdf: &dyn PdfBackend,
        llm: &dyn LlmBackend,
    ) -> Result<()> {
        config.validate()?;
        let directories = index::build(&config, &self.app_dir)?;
        let saved_config = std::mem::replace(&mut self.config, config);
        let saved_directories = std::mem::replace(&mut self.directories, directories);
        let result = (|| -> Result<()> {
            let before = filing::hash_file(path)?;
            let mut document = Document::new(path, before.clone());
            document.folder_profile_id = self
                .config
                .profiles()
                .first()
                .context("No folder profile configured")?
                .id
                .clone();
            if let Err(error) = self.process_with_backends(&mut document, true, pdf, llm) {
                document.status = "failed".into();
                document.error = Some(format!("{error:#}"));
            }
            if filing::hash_file(path)? != before {
                document.status = "failed".into();
                document.error = Some("The test input changed during processing. No rename, filing, or text replacement was requested.".into());
            }
            let _ = self.events.send(Event::TestResult(document));
            Ok(())
        })();
        self.config = saved_config;
        self.directories = saved_directories;
        result
    }

    fn command(&mut self, command: Command) -> Result<()> {
        match command {
            Command::SetQuestionWebSearch(enabled) => {
                let mut config = self.config.clone();
                config.codex.question_web_search = enabled;
                config.save(&self.app_dir)?;
                self.config = config;
            }
            Command::Configure(config) => {
                config.validate()?;
                if config.general.setup_complete {
                    if config.profiles().iter().any(|p| {
                        !p.inbox.path.is_dir()
                            || (p.target_mode == crate::config::TargetMode::Fixed
                                && !p.fixed_target.is_dir())
                    }) {
                        bail!(
                            "Choose existing input and fixed target directories for every profile"
                        );
                    }
                    if config.analysis_model().trim().is_empty() {
                        bail!("Select an analysis model");
                    }
                    if config.provider == crate::config::LlmProvider::Codex
                        && !crate::codex::connected(&self.app_dir)?
                    {
                        bail!("Connect your OpenAI account before enabling ChatGPT processing");
                    }
                }
                crate::platform::set_autostart(
                    config.general.autostart,
                    &std::env::current_exe()?,
                )?;
                config.save(&self.app_dir)?;
                self.config = config;
                self.stable.clear();
                self.observed.clear();
                self.skipped.clear();
                self.skip_existing_files();
                self.refresh_index();
                self.last_scan = Instant::now() - Duration::from_secs(3600);
                self.status("Settings saved. Future jobs use the new settings.");
            }
            Command::Pause(value) => {
                self.paused = value;
                self.status(if value {
                    "Monitoring paused"
                } else {
                    "Monitoring resumed"
                });
            }
            Command::Refresh => self.refresh_index(),
            Command::DiscoverModels => {
                let client = Ollama::selected(&self.config, &self.app_dir)?;
                let _cancellation = self.cancellation_bridge(vec![client.cancellation_handle()]);
                let models = client.models()?;
                let _ = self.events.send(Event::Models(models));
            }
            Command::LoadChat(id) => self.chat_update(&id, false, None)?,
            Command::GenerateSummary(id) => {
                let result = (|| -> Result<()> {
                    let mut document = self.find(&id)?;
                    if document
                        .metadata
                        .as_ref()
                        .is_some_and(|m| !m.detailed_summary.is_empty())
                    {
                        return Ok(());
                    }
                    ensure!(
                        document.metadata.is_some(),
                        "Analyze the document before creating summaries"
                    );
                    let pages = if document.corrected_pages.is_empty() {
                        &document.pages
                    } else {
                        &document.corrected_pages
                    };
                    let client = Ollama::selected(&self.config, &self.app_dir)?;
                    self.check_cancel()?;
                    let _cancellation =
                        self.cancellation_bridge(vec![client.cancellation_handle()]);
                    let summary = client.detailed_summary(pages)?;
                    self.check_cancel()?;
                    document.metadata.as_mut().unwrap().detailed_summary = summary;
                    self.store.save(&document)?;
                    self.snapshot()
                })();
                let _ = self.events.send(Event::SummaryUpdated {
                    id,
                    error: result.err().map(|e| format!("{e:#}")),
                });
            }
            Command::AskQuestion { id, question } => {
                self.ask_question(&id, &question, &mut None)?
            }
            Command::RetryFromDetails { id, correction } => {
                let result = self.retry_from_details(&id, correction);
                let _ = self.events.send(Event::OcrRetryFinished {
                    id,
                    error: result.err().map(|error| format!("{error:#}")),
                });
            }
            Command::Retry(id) => {
                let mut doc = self.find(&id)?;
                self.ensure_inbox_document(&doc)?;
                self.ensure_no_pending_operations(&doc.id)?;
                doc.status = "queued".into();
                doc.error = None;
                doc.attempts = 0;
                doc.retry_after = 0;
                self.store.save(&doc)?;
            }
            Command::Reanalyze(id) => {
                let mut doc = self.find(&id)?;
                self.ensure_inbox_document(&doc)?;
                self.ensure_no_pending_operations(&doc.id)?;
                // Preserve OCR; explicit reanalysis discards only model-derived stages.
                doc.corrected_pages.clear();
                doc.correction_state = CorrectionState::Pending;
                doc.correction_fallback_pages.clear();
                doc.processing_warnings.clear();
                doc.text_layer_rewrite_skipped = false;
                doc.metadata = None;
                doc.names.clear();
                doc.destinations.clear();
                doc.status = "queued".into();
                doc.error = None;
                doc.attempts = 0;
                doc.retry_after = 0;
                self.store.save(&doc)?;
            }
            Command::UseFreshOcr(id) => {
                let mut doc = self.find(&id)?;
                self.ensure_inbox_document(&doc)?;
                self.ensure_no_pending_operations(&doc.id)?;
                self.check_source(&doc)?;
                crate::pdf::validate_pages(&doc.pages)?;
                doc.corrected_pages = doc.pages.clone();
                doc.correction_state = CorrectionState::Fallback;
                doc.correction_fallback_pages = doc.pages.iter().map(|p| p.number).collect();
                doc.processing_warnings.clear();
                add_warning(&mut doc,"Fresh OCR was explicitly selected. AI correction is skipped for this document; its PDF text layer will not be replaced.".into());
                doc.text_layer_rewrite_skipped = true;
                doc.metadata = None;
                doc.names.clear();
                doc.destinations.clear();
                doc.status = "queued".into();
                doc.error = None;
                doc.attempts = 0;
                doc.retry_after = 0;
                populate_profile(&mut doc);
                self.store.save(&doc)?;
            }
            Command::Rename { id, name } => {
                let mut doc = self.find(&id)?;
                let config = self.config.document_config(&doc);
                self.ensure_no_pending_operations(&doc.id)?;
                self.check_source(&doc)?;
                let source = PathBuf::from(&doc.path);
                let name = naming::validate_manual(&name, config.naming.max_filename_chars)?;
                let target = naming::available_path(
                    source.parent().context("No source parent")?,
                    &name,
                    config.naming.max_filename_chars,
                    Some(&source),
                )?;
                if source != target {
                    filing::move_document(&self.store, &mut doc, &target, "rename")?;
                }
                self.store.save(&doc)?;
            }
            Command::File {
                id,
                destination,
                approve_new,
            } => {
                let mut doc = self.find(&id)?;
                let config = self.config.document_config(&doc);
                self.ensure_inbox_document(&doc)?;
                self.ensure_no_pending_operations(&doc.id)?;
                self.check_source(&doc)?;
                // Explicit filing does not require successful OCR or analysis.
                // Keep all filesystem identity, pending-journal and destination checks.
                // Manual picker returns an existing allowed directory, never unrestricted model paths.
                let (folder, created) =
                    index::validate_destination_with_created(&config, &destination, approve_new)?;
                for directory in created {
                    self.store.save_operation(&Operation {
                        id: uuid::Uuid::new_v4().to_string(),
                        document_id: doc.id.clone(),
                        kind: "mkdir".into(),
                        source: String::new(),
                        destination: directory.to_string_lossy().into(),
                        hash: String::new(),
                        status: "completed".into(),
                        timestamp: chrono::Utc::now().to_rfc3339(),
                    })?;
                }
                let source = PathBuf::from(&doc.path);
                let name = source.file_name().context("No filename")?.to_string_lossy();
                let target =
                    naming::available_path(&folder, &name, config.naming.max_filename_chars, None)?;
                filing::move_document(&self.store, &mut doc, &target, "move")?;
                doc.status = "filed".into();
                self.store.save(&doc)?;
            }
            Command::Undo(id) => {
                filing::undo(&self.store, &id)?;
            }
            Command::UndoTo { operation_id, path } => {
                filing::undo_to(&self.store, &operation_id, &path)?;
            }
            Command::Recycle { id } => {
                let mut doc = self.find(&id)?;
                ensure!(
                    doc.status == "duplicate",
                    "Only an explicitly selected duplicate can be recycled"
                );
                self.ensure_inbox_document(&doc)?;
                self.ensure_no_pending_operations(&doc.id)?;
                self.check_source(&doc)?;
                ensure!(
                    doc.duplicate_paths
                        .iter()
                        .any(|path| Path::new(path) != Path::new(&doc.path)
                            && !index::is_reparse(Path::new(path))
                            && filing::hash_file(Path::new(path)).is_ok_and(|hash| hash
                                == doc.current_hash
                                || hash == doc.original_hash)),
                    "No verified duplicate remains; compare the files again before recycling"
                );
                trash::delete(&doc.path).context("Move duplicate to the Windows Recycle Bin")?;
                doc.status = "deleted".into();
                doc.error = None;
                self.store.remove_hash(Path::new(&doc.path))?;
                self.store.save(&doc)?;
            }
            Command::DeleteInbox { id, path, hash } => {
                self.delete_inbox(&id, &path, &hash, |path| {
                    trash::delete(path).context("Move inbox PDF to the Windows Recycle Bin")
                })?;
            }
            Command::ForgetHistory(id) => self.forget_history(&id)?,
            Command::Test(path) => {
                self.test_with_config(&path, self.config.clone())?;
            }
            Command::TestWithConfig { path, config } => {
                self.test_with_config(&path, config)?;
            }
            Command::HashScan => {
                ensure!(
                    self.config.archive.hash_scan_enabled,
                    "Archive hash scanning is disabled. Enable archive.hash_scan_enabled before starting a scan."
                );
                self.status("Scanning archive PDF hashes locally. No filenames or PDF content are sent to Ollama.");
                let mut count = 0;
                let mut failures = 0;
                let mut seen = HashSet::new();
                let indexed_paths: HashSet<_> = self
                    .directories
                    .iter()
                    .map(|directory| &directory.path)
                    .collect();
                for root in &self.config.archive.roots {
                    self.store.set_hash_scan_coverage(
                        &index::canonical_directory(root)?,
                        false,
                        0,
                    )?;
                }
                for dir in &self.directories {
                    let entries = match std::fs::read_dir(&dir.path) {
                        Ok(entries) => entries,
                        Err(_) => {
                            failures += 1;
                            continue;
                        }
                    };
                    for entry in entries {
                        let entry = match entry {
                            Ok(entry) => entry,
                            Err(_) => {
                                failures += 1;
                                continue;
                            }
                        };
                        if self.stopped.load(Ordering::Relaxed) {
                            bail!("Hash scan cancelled; coverage is incomplete");
                        }
                        let path = entry.path();
                        let file_type = match entry.file_type() {
                            Ok(file_type) => file_type,
                            Err(_) => {
                                failures += 1;
                                continue;
                            }
                        };
                        if file_type.is_dir()
                            && !index::is_reparse(&path)
                            && !index::excluded(&self.config, &path, Some(&self.app_dir))
                            && !indexed_paths.contains(&path)
                        {
                            // Inaccessible or newly created unindexed subtrees
                            // must never be reported as complete hash coverage.
                            failures += 1;
                        }
                        if !file_type.is_file()
                            || index::is_reparse(&path)
                            || entry
                                .file_name()
                                .to_string_lossy()
                                .to_lowercase()
                                .starts_with(".scanpilot-")
                            || !path
                                .extension()
                                .is_some_and(|x| x.eq_ignore_ascii_case("pdf"))
                            || !seen.insert(path.clone())
                        {
                            continue;
                        }
                        if count >= 10_000 {
                            bail!(
                                "Archive hash scan reached the 10,000-file resource budget; coverage is incomplete"
                            );
                        }
                        match filing::hash_file(&path) {
                            Ok(hash) => {
                                let mut doc = Document::new(&path, hash.clone());
                                doc.status = "filed".into();
                                if let Some(mut tracked) = self
                                    .store
                                    .documents()?
                                    .into_iter()
                                    .find(|d| d.path == doc.path)
                                {
                                    if tracked.current_hash != hash {
                                        // Archived bytes changed externally: retain identity/history,
                                        // but do not attribute obsolete byte hashes to this path.
                                        tracked.current_hash = hash.clone();
                                        tracked.pages.clear();
                                        tracked.corrected_pages.clear();
                                        tracked.metadata = None;
                                        tracked.names.clear();
                                        tracked.destinations.clear();
                                        self.store.save(&tracked)?;
                                    }
                                } else {
                                    // Stable path identity allows multiple archived copies of a hash.
                                    use sha2::{Digest, Sha256};
                                    doc.id = format!(
                                        "archive-{:x}",
                                        Sha256::digest(doc.path.as_bytes())
                                    );
                                    self.store.save(&doc)?;
                                }
                                self.store.index_hash(&path, &hash)?;
                                count += 1;
                            }
                            Err(_) => failures += 1,
                        }
                        std::thread::sleep(Duration::from_millis(10));
                    }
                }
                for root in &self.config.archive.roots {
                    let root = index::canonical_directory(root)?;
                    let scanned = seen.iter().filter(|path| path.starts_with(&root)).count();
                    self.store
                        .set_hash_scan_coverage(&root, failures == 0, scanned)?;
                }
                self.status(format!("Archive hash scan: {count} PDFs indexed, {failures} unreadable. Coverage is a point-in-time scan."));
            }
            Command::Import { paths, copy } => {
                let profile = self
                    .config
                    .profiles()
                    .into_iter()
                    .next()
                    .context("No input profile configured")?;
                for path in paths {
                    let result = (|| -> Result<()> {
                        filing::validate_pdf(&path)?;
                        let canonical = path.canonicalize()?;
                        if self.config.profile_for_path(&canonical).is_some() {
                            return Ok(());
                        }
                        let mut doc = Document::new(&canonical, filing::hash_file(&canonical)?);
                        doc.folder_profile_id = profile.id.clone();
                        let raw = path
                            .file_stem()
                            .context("No source filename")?
                            .to_string_lossy();
                        let safe = naming::sanitize(&raw);
                        let name = format!("{safe}.pdf");
                        let target = naming::available_path(
                            &profile.inbox.path,
                            &name,
                            profile.naming.max_filename_chars,
                            None,
                        )?;
                        doc.status = "importing".into();
                        self.store.save(&doc)?;
                        if copy {
                            filing::copy_document(&self.store, &mut doc, &target)?;
                        } else {
                            filing::move_document(&self.store, &mut doc, &target, "import")?;
                        }
                        doc.status = "queued".into();
                        self.store.save(&doc)?;
                        Ok(())
                    })();
                    if let Err(e) = result {
                        self.error(format!("Import {}: {e:#}", path.display()));
                    }
                }
            }
            Command::Preview { .. } | Command::Exit => {}
        }
        Ok(())
    }
}

fn add_warning(document: &mut Document, warning: String) {
    if !document.processing_warnings.contains(&warning) && document.processing_warnings.len() < 64 {
        document.processing_warnings.push(warning);
    }
}

fn recoverable_correction_failure(document: &Document) -> bool {
    if !["failed", "retry_pending"].contains(&document.status.as_str())
        || document.pages.is_empty()
        || !document.corrected_pages.is_empty()
    {
        return false;
    }
    let error = document.error.as_deref().unwrap_or("").to_lowercase();
    error.contains("correction omitted")
        || error.contains("page/line ids")
        || error.contains("corrected ocr")
        || error.contains("correction failed")
}

fn populate_profile(document: &mut Document) {
    if let Some(metadata) = document.metadata.as_mut()
        && metadata.summary.trim().is_empty()
    {
        metadata.summary = metadata.description.clone();
    }
    let pages = if document.corrected_pages.is_empty() {
        &document.pages
    } else {
        &document.corrected_pages
    };
    document.values = crate::values::extract(pages, document.metadata.as_ref());
    document.values_version = crate::values::VERSION;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Metadata, OcrLine, OcrPage};
    use std::{fs, sync::atomic::AtomicUsize};

    #[test]
    fn preview_queue_renders_only_the_newest_waiting_request() {
        let (sender, receiver) = mpsc::channel();
        let first = (PathBuf::from("first.pdf"), 1, 1.0);
        sender.send((PathBuf::from("first.pdf"), 1, 2.0)).unwrap();
        sender.send((PathBuf::from("last.pdf"), 3, 3.5)).unwrap();
        let latest = newest_preview_request(first, &receiver);
        assert_eq!(latest, (PathBuf::from("last.pdf"), 3, 3.5));
        assert!(receiver.try_recv().is_err());
        assert_eq!(newest_preview_request(latest.clone(), &receiver), latest);
    }

    fn pdf_bytes(marker: char) -> Vec<u8> {
        let mut bytes = b"%PDF-1.4\n".to_vec();
        let objects = [
            format!("<< /Type /Catalog /Pages 2 0 R /Marker ({marker}) >>"),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] >>".into(),
        ];
        let mut offsets = vec![0];
        for (index, object) in objects.iter().enumerate() {
            offsets.push(bytes.len());
            bytes.extend_from_slice(format!("{} 0 obj\n{object}\nendobj\n", index + 1).as_bytes());
        }
        let xref = bytes.len();
        bytes.extend_from_slice(b"xref\n0 4\n0000000000 65535 f \n");
        for offset in &offsets[1..] {
            bytes.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        bytes.extend_from_slice(
            format!("trailer\n<< /Size 4 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
        );
        bytes
    }

    fn page() -> OcrPage {
        OcrPage {
            number: 1,
            width: 100.0,
            height: 100.0,
            original_text: "old OCR".into(),
            lines: vec![OcrLine {
                id: "p1-l1".into(),
                text: "Synthetic invoice 123".into(),
                bbox: [1.0, 1.0, 90.0, 10.0],
            }],
        }
    }

    struct MockPdf {
        calls: AtomicUsize,
        extractions: AtomicUsize,
        rewrites: AtomicUsize,
        mutate_during_ocr: bool,
        previews: AtomicUsize,
        render_preview: bool,
        fail_rewrite: bool,
    }
    impl MockPdf {
        fn new() -> Self {
            Self {
                calls: AtomicUsize::new(0),
                extractions: AtomicUsize::new(0),
                rewrites: AtomicUsize::new(0),
                mutate_during_ocr: false,
                previews: AtomicUsize::new(0),
                render_preview: false,
                fail_rewrite: false,
            }
        }
    }
    impl PdfBackend for MockPdf {
        fn extract_text(&self, _: &Path, _: &Config) -> Result<Vec<OcrPage>> {
            self.extractions.fetch_add(1, Ordering::SeqCst);
            Ok(vec![page()])
        }
        fn ocr(&self, path: &Path, _: &Config) -> Result<Vec<OcrPage>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if self.mutate_during_ocr {
                fs::write(path, pdf_bytes('B'))?;
            }
            Ok(vec![page()])
        }
        fn preview(&self, _: &Path, _: usize, zoom: f32, output: &Path) -> Result<()> {
            ensure!(self.render_preview, "Preview is not used by this test");
            assert_eq!(zoom, 1.5);
            self.previews.fetch_add(1, Ordering::SeqCst);
            fs::write(output, b"\x89PNG\r\n\x1a\nsynthetic page image")?;
            Ok(())
        }
        fn rewrite(&self, path: &Path, _: &[OcrPage], _: &Config) -> Result<()> {
            self.rewrites.fetch_add(1, Ordering::SeqCst);
            if self.fail_rewrite {
                fs::write(path, b"Injected partial backend write")?;
                bail!("Mock PDF cannot safely replace its text layer");
            }
            fs::write(path, pdf_bytes('R'))?;
            Ok(())
        }
    }

    struct MockLlm {
        analyses: AtomicUsize,
        corrections: AtomicUsize,
        rankings: AtomicUsize,
        fail_rank: AtomicBool,
        fail_analysis: bool,
        vision: bool,
        image_calls: AtomicUsize,
        fail_image: bool,
        fail_correction: bool,
        malformed_correction: bool,
        fail_image_page: Option<usize>,
        mutate_image_source: Option<PathBuf>,
        image_numeric_change: bool,
        recipient_calls: AtomicUsize,
        fail_recipient: bool,
    }
    impl MockLlm {
        fn new() -> Self {
            Self {
                analyses: AtomicUsize::new(0),
                corrections: AtomicUsize::new(0),
                rankings: AtomicUsize::new(0),
                fail_rank: AtomicBool::new(false),
                fail_analysis: false,
                vision: false,
                image_calls: AtomicUsize::new(0),
                fail_image: false,
                fail_correction: false,
                malformed_correction: false,
                fail_image_page: None,
                mutate_image_source: None,
                image_numeric_change: false,
                recipient_calls: AtomicUsize::new(0),
                fail_recipient: false,
            }
        }
    }
    impl LlmBackend for MockLlm {
        fn recipient_names(
            &self,
            pages: &[OcrPage],
            metadata: &Metadata,
            profile: &crate::config::FolderProfile,
            destinations: &[Destination],
            fallback: &str,
        ) -> Result<Vec<String>> {
            self.recipient_calls.fetch_add(1, Ordering::SeqCst);
            ensure!(!self.fail_recipient, "Mock recipient task failed");
            ensure!(!pages.is_empty(), "Missing document evidence");
            ensure!(profile.persons[0].first_name == "Jenny", "Wrong profile");
            ensure!(
                !destinations.is_empty(),
                "Final naming ran before destination selection"
            );
            let mut result = metadata.clone();
            result.description.push_str(" (Jenny)");
            naming::generate(&result, fallback, &profile.naming)
        }
        fn supports_vision(&self) -> Result<bool> {
            Ok(self.vision)
        }
        fn correct_with_image(&self, page: &OcrPage, png: &[u8]) -> Result<OcrPage> {
            self.image_calls.fetch_add(1, Ordering::SeqCst);
            if let Some(path) = &self.mutate_image_source {
                fs::write(path, pdf_bytes('B'))?;
            }
            ensure!(!self.fail_image, "Mock image correction failed");
            ensure!(
                self.fail_image_page != Some(page.number),
                "Mock incomplete correction page"
            );
            ensure!(
                png.starts_with(b"\x89PNG\r\n\x1a\n"),
                "Missing rendered evidence"
            );
            let mut corrected = page.clone();
            if self.image_numeric_change && !corrected.lines.is_empty() {
                corrected.lines[0].text = corrected.lines[0].text.replace("123", "789");
            }
            Ok(corrected)
        }
        fn models(&self) -> Result<Vec<String>> {
            Ok(vec!["mock".into()])
        }
        fn correct(&self, pages: &[OcrPage]) -> Result<Vec<OcrPage>> {
            self.corrections.fetch_add(1, Ordering::SeqCst);
            ensure!(
                !self.fail_correction,
                "Correction omitted, added, or reordered page/line IDs"
            );
            let mut corrected = pages.to_vec();
            if self.malformed_correction {
                corrected[0].lines.clear();
            }
            Ok(corrected)
        }
        fn analyze(&self, _: &[OcrPage]) -> Result<Metadata> {
            self.analyses.fetch_add(1, Ordering::SeqCst);
            ensure!(!self.fail_analysis, "Mock Ollama is offline");
            Ok(Metadata {
                description: "Synthetic invoice".into(),
                document_date: Some("2026-12-25".into()),
                ..Default::default()
            })
        }
        fn rank(&self, _: &Metadata, dirs: &[index::Directory]) -> Result<Vec<Destination>> {
            self.rankings.fetch_add(1, Ordering::SeqCst);
            ensure!(
                !self.fail_rank.load(Ordering::SeqCst),
                "Mock classification failed"
            );
            Ok(dirs
                .first()
                .map(|directory| Destination {
                    directory_id: directory.id.clone(),
                    path: directory.path.to_string_lossy().into(),
                    reason: "Synthetic archive".into(),
                    new_components: vec![],
                })
                .into_iter()
                .collect())
        }
    }

    fn worker() -> Result<(tempfile::TempDir, Worker)> {
        let temporary = tempfile::tempdir()?;
        let app_dir = temporary.path().join("app");
        let inbox = temporary.path().join("inbox");
        let archive = temporary.path().join("archive");
        for directory in [&app_dir, &inbox, &archive] {
            fs::create_dir(directory)?;
        }
        let mut config = Config::default();
        config.inbox.path = inbox;
        config.inbox.settle_seconds = 1;
        config.archive.roots = vec![archive];
        config.notifications.enabled = false;
        config.ocr.use_vision_when_available = false;
        let (events, _receiver) = mpsc::channel();
        let store = Store::open(&app_dir.join("state.db"))?;
        let directories = index::build(&config, &app_dir)?;
        Ok((
            temporary,
            Worker {
                app_dir,
                config,
                store,
                events,
                stopped: Arc::new(AtomicBool::new(false)),
                pending_deletions: Arc::new(AtomicUsize::new(0)),
                paused: false,
                directories,
                stable: HashMap::new(),
                skipped: HashSet::new(),
                summary_attempted: HashSet::new(),
                observed: HashMap::new(),
                last_scan: Instant::now(),
                last_index: Instant::now(),
            },
        ))
    }

    fn discover(worker: &mut Worker) -> Result<()> {
        worker.reconcile()?;
        for signature in worker.stable.values_mut() {
            signature.2 = Instant::now() - Duration::from_secs(2);
        }
        worker.reconcile()
    }

    #[test]
    fn question_research_toggle_persists_without_changing_other_settings() -> Result<()> {
        let (_temporary, mut worker) = worker()?;
        let original = toml::to_string(&worker.config)?;
        worker.command(Command::SetQuestionWebSearch(false))?;
        assert!(!Config::load(&worker.app_dir)?.codex.question_web_search);
        worker.command(Command::SetQuestionWebSearch(true))?;
        assert!(Config::load(&worker.app_dir)?.codex.question_web_search);
        assert_eq!(toml::to_string(&worker.config)?, original);
        Ok(())
    }

    #[test]
    fn recipient_naming_uses_destinations_before_rename_and_failure_preserves_source() -> Result<()>
    {
        for mode in [
            crate::config::TargetMode::Automatic,
            crate::config::TargetMode::Fixed,
        ] {
            let (_temporary, mut worker) = worker()?;
            worker.config.materialize_profiles();
            worker.config.folder_profiles[0].target_mode = mode;
            worker.config.folder_profiles[0].fixed_target = worker.config.archive.roots[0].clone();
            worker.config.folder_profiles[0]
                .persons
                .push(crate::config::PersonRule {
                    first_name: "Jenny".into(),
                    last_name: "Mustermann".into(),
                    instructions: "Add (Jenny).".into(),
                });
            worker.config.ocr.llm_correction = false;
            let source = worker.config.primary_inbox().join("recipient.pdf");
            fs::write(&source, pdf_bytes('A'))?;
            discover(&mut worker)?;
            let mut document = worker.store.documents()?.remove(0);
            let mut llm = MockLlm::new();
            let mut test_document = document.clone();
            worker.process_with_backends(&mut test_document, true, &MockPdf::new(), &llm)?;
            assert!(source.exists());
            assert!(test_document.names[0].ends_with("Synthetic invoice (Jenny).pdf"));
            llm.fail_recipient = true;
            assert!(
                worker
                    .process_with_backends(&mut document, false, &MockPdf::new(), &llm)
                    .is_err()
            );
            assert!(source.exists());
            assert!(
                document.names.is_empty(),
                "Failed recipient tasks must not expose provisional names"
            );
            assert!(
                worker
                    .store
                    .operations()?
                    .iter()
                    .all(|op| op.kind != "rename")
            );
            llm.fail_recipient = false;
            worker.process_with_backends(&mut document, false, &MockPdf::new(), &llm)?;
            assert_eq!(llm.recipient_calls.load(Ordering::SeqCst), 3);
            assert_eq!(
                llm.rankings.load(Ordering::SeqCst),
                if mode == crate::config::TargetMode::Fixed {
                    0
                } else {
                    3
                }
            );
            assert!(document.path.ends_with("Synthetic invoice (Jenny).pdf"));
            assert!(Path::new(&document.path).exists());
            assert!(!source.exists());
            assert!(!document.destinations.is_empty());
            assert_eq!(
                worker.store.document(&document.id)?.unwrap().names,
                document.names
            );
        }
        Ok(())
    }

    #[test]
    fn parallel_profiles_keep_independent_discovery_ocr_naming_and_destinations() -> Result<()> {
        use crate::config::{FolderProfile, TargetMode};
        let (temporary, mut worker) = worker()?;
        worker.config.materialize_profiles();
        let digital = temporary.path().join("digital");
        let fixed = temporary.path().join("fixed-outside-archive");
        let excluded = digital.join("excluded");
        let nested = digital.join("nested");
        for path in [&digital, &fixed, &excluded, &nested] {
            fs::create_dir(path)?;
        }
        let mut charging = FolderProfile {
            name: "Charging".into(),
            perform_ocr: false,
            target_mode: TargetMode::Fixed,
            fixed_target: fixed.clone(),
            excluded_paths: vec![excluded.clone()],
            ..FolderProfile::default()
        };
        charging.inbox.path = digital.clone();
        charging.inbox.recursive = true;
        charging.inbox.settle_seconds = 5;
        charging.naming.template = "Digital - {description}".into();
        charging.naming.max_filename_chars = 160;
        worker.config.folder_profiles.push(charging.clone());
        worker.config.validate()?;
        let scan = worker.config.inbox.path.join("scan.pdf");
        let invoice = nested.join("charging.pdf");
        fs::write(&scan, pdf_bytes('S'))?;
        fs::write(&invoice, pdf_bytes('D'))?;
        fs::write(excluded.join("ignored.pdf"), pdf_bytes('E'))?;
        discover(&mut worker)?;
        assert_eq!(
            worker.store.documents()?.len(),
            1,
            "Digital profile must wait its own five seconds"
        );
        for signature in worker.stable.values_mut() {
            signature.2 = Instant::now() - Duration::from_secs(6);
        }
        worker.reconcile()?;
        let documents = worker.store.documents()?;
        assert_eq!(documents.len(), 2);
        let mut doc = documents
            .iter()
            .find(|doc| doc.folder_profile_id == charging.id)
            .unwrap()
            .clone();
        let hash = doc.current_hash.clone();
        worker.config.ocr.replace_pdf_text_layer = true;
        worker.config.archive.use_embeddings = true; // Fixed targets never call retrieval/ranking.
        let pdf = MockPdf::new();
        let llm = MockLlm::new();
        worker.process_with_backends(&mut doc, false, &pdf, &llm)?;
        assert_eq!(pdf.calls.load(Ordering::SeqCst), 0);
        assert_eq!(pdf.extractions.load(Ordering::SeqCst), 1);
        assert_eq!(pdf.previews.load(Ordering::SeqCst), 0);
        assert_eq!(pdf.rewrites.load(Ordering::SeqCst), 0);
        assert_eq!(llm.corrections.load(Ordering::SeqCst), 0);
        assert_eq!(llm.rankings.load(Ordering::SeqCst), 0);
        assert_eq!(doc.correction_state, CorrectionState::Disabled);
        assert!(
            Path::new(&doc.path)
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("Digital - ")
        );
        assert_eq!(doc.current_hash, hash);
        assert_eq!(doc.status, "ready_to_file");
        assert_eq!(
            index::preview_destination(&worker.config, &doc.destinations[0])?,
            fixed.canonicalize()?
        );
        assert_eq!(
            worker.store.document(&doc.id)?.unwrap().folder_profile_id,
            charging.id
        );
        assert!(
            fs::read_dir(&fixed)?.next().is_none(),
            "Fixed destinations still require confirmation"
        );
        worker.command(Command::File {
            id: doc.id.clone(),
            destination: doc.destinations[0].clone(),
            approve_new: false,
        })?;
        let filed = worker.find(&doc.id)?;
        assert_eq!(filed.status, "filed");
        assert_eq!(filing::hash_file(Path::new(&filed.path))?, hash);
        assert!(!Path::new(&doc.path).exists());
        worker.command(Command::Undo(
            worker
                .store
                .operations()?
                .into_iter()
                .find(|op| op.kind == "move")
                .unwrap()
                .id,
        ))?;
        assert!(Path::new(&doc.path).is_file());

        worker.config.ocr.replace_pdf_text_layer = false;
        worker.config.archive.use_embeddings = false;
        let mut scan_doc = documents
            .into_iter()
            .find(|doc| doc.path.ends_with("scan.pdf"))
            .unwrap();
        worker.process_with_backends(&mut scan_doc, false, &pdf, &llm)?;
        assert_eq!(pdf.calls.load(Ordering::SeqCst), 1);
        assert_eq!(llm.corrections.load(Ordering::SeqCst), 1);
        assert_eq!(llm.rankings.load(Ordering::SeqCst), 1);
        assert!(!scan_doc.names[0].starts_with("Digital"));
        assert_eq!(scan_doc.folder_profile_id, "legacy-scan");
        Ok(())
    }

    #[test]
    fn process_existing_and_recursive_switches_are_profile_scoped() -> Result<()> {
        let (temporary, mut worker) = worker()?;
        worker.config.materialize_profiles();
        let mut second = crate::config::FolderProfile::default();
        second.inbox.path = temporary.path().join("second");
        second.inbox.process_existing = false;
        second.inbox.settle_seconds = 1;
        fs::create_dir(&second.inbox.path)?;
        let existing = second.inbox.path.join("existing.pdf");
        let new = second.inbox.path.join("new.pdf");
        let nested = second.inbox.path.join("nested");
        fs::create_dir(&nested)?;
        fs::write(&existing, pdf_bytes('E'))?;
        fs::write(nested.join("ignored.pdf"), pdf_bytes('I'))?;
        worker.config.folder_profiles.push(second);
        fs::write(worker.config.inbox.path.join("scan.pdf"), pdf_bytes('S'))?;
        worker.skip_existing_files();
        fs::write(&new, pdf_bytes('N'))?;
        discover(&mut worker)?;
        let documents = worker.store.documents()?;
        assert_eq!(documents.len(), 2);
        assert!(
            documents.iter().all(
                |doc| !doc.path.ends_with("existing.pdf") && !doc.path.ends_with("ignored.pdf")
            )
        );
        assert!(worker.skipped.contains(&existing.canonicalize()?));
        assert!(
            worker
                .config
                .profile_for_path(&nested.join("ignored.pdf"))
                .is_none()
        );
        Ok(())
    }

    #[test]
    fn questions_reuse_saved_text_even_without_pdf_and_only_ocr_missing_text() -> Result<()> {
        let (_temporary, worker) = worker()?;
        let path = worker.config.inbox.path.join("question.pdf");
        fs::write(&path, pdf_bytes('Q'))?;
        let mut doc = Document::new(&path, filing::hash_file(&path)?);
        worker.store.save(&doc)?;
        let pdf = MockPdf::new();
        let (events, receiver) = mpsc::channel();
        let worker = Worker { events, ..worker };
        let recognized = worker.question_document(&doc.id, &pdf)?;
        assert!(recognized.has_ocr_text());
        assert!(worker.find(&doc.id)?.has_ocr_text());
        assert_eq!(pdf.calls.load(Ordering::SeqCst), 1);
        assert_eq!(pdf.rewrites.load(Ordering::SeqCst), 0);
        assert_eq!(pdf.previews.load(Ordering::SeqCst), 0);
        assert!(receiver.try_iter().any(|event| matches!(
            event,
            Event::ChatStatus {
                status: "No saved text: running local OCR…",
                ..
            }
        )));
        fs::remove_file(&path)?;
        worker.question_document(&doc.id, &pdf)?;
        assert_eq!(pdf.calls.load(Ordering::SeqCst), 1);
        assert!(!receiver.try_iter().any(|event| matches!(
            event,
            Event::ChatStatus {
                status: "No saved text: running local OCR…",
                ..
            }
        )));

        doc.corrected_pages = vec![page()];
        doc.pages.clear();
        worker.store.save(&doc)?;
        worker.question_document(&doc.id, &pdf)?;
        assert_eq!(pdf.calls.load(Ordering::SeqCst), 1);
        Ok(())
    }

    #[test]
    fn question_ocr_rejects_source_changes_without_saving_text() -> Result<()> {
        let (_temporary, worker) = worker()?;
        let path = worker.config.inbox.path.join("changed.pdf");
        fs::write(&path, pdf_bytes('Q'))?;
        let doc = Document::new(&path, filing::hash_file(&path)?);
        worker.store.save(&doc)?;
        let pdf = MockPdf {
            mutate_during_ocr: true,
            ..MockPdf::new()
        };
        assert!(worker.question_document(&doc.id, &pdf).is_err());
        assert!(!worker.find(&doc.id)?.has_ocr_text());
        Ok(())
    }

    #[test]
    fn explicit_filing_works_without_ocr_metadata_or_generated_names() -> Result<()> {
        for status in [
            "failed",
            "retry_pending",
            "queued",
            "OCR",
            "correcting",
            "analyzing",
        ] {
            let (_temporary, mut worker) = worker()?;
            let source = worker.config.inbox.path.join("Scanner original.pdf");
            fs::write(&source, pdf_bytes('F'))?;
            discover(&mut worker)?;
            let mut doc = worker.store.documents()?.remove(0);
            doc.status = status.into();
            doc.error = Some("OCR unavailable".into());
            worker.store.save(&doc)?;
            assert!(doc.pages.is_empty() && doc.names.is_empty() && doc.metadata.is_none());
            worker.command(Command::File {
                id: doc.id.clone(),
                destination: Destination {
                    directory_id: String::new(),
                    path: worker.config.archive.roots[0].to_string_lossy().into(),
                    reason: "Manual folder selection".into(),
                    new_components: vec![],
                },
                approve_new: false,
            })?;
            let filed = worker.find(&doc.id)?;
            assert_eq!(
                filed.status, "filed",
                "OCR state {status} should not block filing"
            );
            assert_eq!(
                Path::new(&filed.path).file_name().unwrap(),
                "Scanner original.pdf"
            );
            assert_eq!(fs::read(&filed.path)?, pdf_bytes('F'));
            assert!(!source.exists());
            assert!(filed.pages.is_empty() && filed.metadata.is_none());
            assert!(filed.error.is_none());
        }
        Ok(())
    }

    #[test]
    fn filing_after_ocr_failure_still_rejects_changed_files_and_unresolved_operations() -> Result<()>
    {
        let (_temporary, mut worker) = worker()?;
        let source = worker.config.inbox.path.join("failed.pdf");
        fs::write(&source, pdf_bytes('F'))?;
        discover(&mut worker)?;
        let mut doc = worker.store.documents()?.remove(0);
        doc.status = "failed".into();
        worker.store.save(&doc)?;
        let destination = Destination {
            directory_id: String::new(),
            path: worker.config.archive.roots[0].to_string_lossy().into(),
            reason: "Manual".into(),
            new_components: vec![],
        };
        fs::write(&source, pdf_bytes('X'))?;
        assert!(
            worker
                .command(Command::File {
                    id: doc.id.clone(),
                    destination: destination.clone(),
                    approve_new: false
                })
                .is_err()
        );
        assert!(source.exists());
        assert_eq!(fs::read_dir(&worker.config.archive.roots[0])?.count(), 0);
        fs::write(&source, pdf_bytes('F'))?;
        worker.store.save_operation(&Operation {
            id: uuid::Uuid::new_v4().to_string(),
            document_id: doc.id.clone(),
            kind: "move".into(),
            source: doc.path.clone(),
            destination: worker.config.archive.roots[0]
                .join("failed.pdf")
                .to_string_lossy()
                .into(),
            hash: doc.current_hash.clone(),
            status: "prepared".into(),
            timestamp: "fixture".into(),
        })?;
        assert!(
            worker
                .command(Command::File {
                    id: doc.id.clone(),
                    destination,
                    approve_new: false
                })
                .is_err()
        );
        assert!(source.exists());
        assert_eq!(worker.find(&doc.id)?.status, "failed");
        assert_eq!(fs::read_dir(&worker.config.archive.roots[0])?.count(), 0);
        Ok(())
    }
    #[test]
    fn ocr_details_retry_recovers_only_its_document_and_reuses_saved_ocr() -> Result<()> {
        let (_temporary, mut worker) = worker()?;
        let source = worker.config.inbox.path.join("retry.pdf");
        fs::write(&source, pdf_bytes('R'))?;
        discover(&mut worker)?;
        let mut doc = worker.store.documents()?.remove(0);
        doc.status = "failed".into();
        doc.error = Some("Interrupted operation".into());
        doc.pages = vec![page()];
        doc.metadata = Some(Metadata {
            summary: "Retained summary".into(),
            ..Default::default()
        });
        doc.attempts = 4;
        doc.retry_after = i64::MAX;
        worker.store.save(&doc)?;
        let operation = Operation {
            id: uuid::Uuid::new_v4().to_string(),
            document_id: doc.id.clone(),
            kind: "move".into(),
            source: doc.path.clone(),
            destination: worker.config.archive.roots[0]
                .join("retry.pdf")
                .to_string_lossy()
                .into(),
            hash: doc.current_hash.clone(),
            status: "prepared".into(),
            timestamp: "fixture".into(),
        };
        let temporary = Path::new(&operation.destination)
            .with_file_name(format!(".scanpilot-{}.tmp", operation.id));
        fs::copy(&source, &temporary)?;
        worker.store.save_operation(&operation)?;
        let mut other = operation.clone();
        other.id = uuid::Uuid::new_v4().to_string();
        other.document_id = "another-document".into();
        worker.store.save_operation(&other)?;
        let (events, receiver) = mpsc::channel();
        worker.events = events;
        worker.command(Command::RetryFromDetails {
            id: doc.id.clone(),
            correction: false,
        })?;
        assert!(matches!(
            receiver.try_recv()?,
            Event::OcrRetryFinished { error: None, .. }
        ));
        let retried = worker.find(&doc.id)?;
        assert_eq!(retried.status, "queued");
        assert!(retried.error.is_none());
        assert_eq!(retried.attempts, 0);
        assert_eq!(retried.retry_after, 0);
        assert_eq!(retried.pages[0].lines[0].text, doc.pages[0].lines[0].text);
        assert_eq!(retried.metadata.unwrap().summary, "Retained summary");
        let operations = worker.store.operations()?;
        assert_eq!(
            operations
                .iter()
                .find(|op| op.id == operation.id)
                .unwrap()
                .status,
            "aborted"
        );
        assert_eq!(
            operations
                .iter()
                .find(|op| op.id == other.id)
                .unwrap()
                .status,
            "prepared"
        );
        assert!(source.exists());
        assert!(!temporary.exists());
        Ok(())
    }

    #[test]
    fn ocr_retry_preserves_ambiguous_files_and_never_reprocesses_a_recovered_archive_move()
    -> Result<()> {
        for finalized in [false, true] {
            let (_temporary, mut worker) = worker()?;
            let source = worker.config.inbox.path.join("retry.pdf");
            fs::write(&source, pdf_bytes('R'))?;
            discover(&mut worker)?;
            let mut doc = worker.store.documents()?.remove(0);
            doc.status = "failed".into();
            doc.error = Some("Interrupted operation".into());
            worker.store.save(&doc)?;
            let destination = worker.config.archive.roots[0].join("retry.pdf");
            fs::copy(&source, &destination)?;
            let operation = Operation {
                id: uuid::Uuid::new_v4().to_string(),
                document_id: doc.id.clone(),
                kind: "move".into(),
                source: doc.path.clone(),
                destination: destination.to_string_lossy().into(),
                hash: doc.current_hash.clone(),
                status: if finalized { "finalized" } else { "copied" }.into(),
                timestamp: "fixture".into(),
            };
            worker.store.save_operation(&operation)?;
            let result = worker.retry_from_details(&doc.id, false);
            if finalized {
                result?;
                assert_eq!(worker.find(&doc.id)?.status, "filed");
                assert!(!source.exists());
                assert_eq!(worker.store.operations()?[0].status, "completed");
            } else {
                result?;
                assert!(source.exists());
                assert_eq!(worker.find(&doc.id)?.status, "queued");
                assert_eq!(worker.store.operations()?[0].status, "aborted");
            }
            assert_eq!(fs::read(&destination)?, pdf_bytes('R'));
        }
        Ok(())
    }

    #[test]
    fn deletion_interrupts_waiting_model_io_and_preserves_completed_stages() -> Result<()> {
        use std::{io::Read, net::TcpListener};

        let (_temporary, mut worker) = worker()?;
        let source = worker.config.inbox.path.join("processing.pdf");
        fs::write(&source, pdf_bytes('Q'))?;
        discover(&mut worker)?;
        let mut doc = worker.store.documents()?.remove(0);
        doc.pages = vec![page()];
        doc.attempts = 2;
        worker.store.save(&doc)?;
        worker.config.general.setup_complete = true;
        worker.config.ocr.llm_correction = false;
        worker.config.ocr.replace_pdf_text_layer = false;
        worker.config.ollama.analysis_model = "mock-local".into();
        worker.config.ollama.retries = 0;
        worker.config.ollama.timeout_seconds = 30;
        let listener = TcpListener::bind("127.0.0.1:0")?;
        worker.config.ollama.base_url = format!("http://{}", listener.local_addr()?);
        let (started, ready) = mpsc::channel();
        let (release, released) = mpsc::channel();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            stream.read_exact(&mut [0]).unwrap();
            started.send(()).unwrap();
            // Deliberately never send headers; cancellation must not await the 30s timeout.
            let _ = released.recv_timeout(Duration::from_secs(10));
        });
        let pending = worker.pending_deletions.clone();
        let (events, receiver) = mpsc::channel();
        worker.events = events;
        let (sender, commands) = mpsc::channel();
        let thread = std::thread::spawn(move || {
            worker.run(commands)?;
            Ok::<_, anyhow::Error>(worker)
        });
        let result = (|| -> Result<()> {
            ready.recv_timeout(Duration::from_secs(5))?;
            sender.send(Command::Pause(true))?;
            // A rejected deletion must also yield promptly and leave the source untouched.
            assert!(queue_job(
                &sender,
                &pending,
                Command::DeleteInbox {
                    id: "unknown".into(),
                    path: source.clone(),
                    hash: doc.current_hash.clone(),
                }
            ));
            let deadline = Instant::now() + Duration::from_secs(3);
            loop {
                if let Event::Snapshot {
                    documents,
                    paused: true,
                    ..
                } = receiver.recv_timeout(deadline.saturating_duration_since(Instant::now()))?
                    && pending.load(Ordering::Acquire) == 0
                    && documents
                        .iter()
                        .any(|d| d.id == doc.id && d.status == "queued")
                {
                    return Ok(());
                }
            }
        })();
        let _ = sender.send(Command::Exit);
        let _ = release.send(());
        server.join().unwrap();
        let worker = thread.join().unwrap()?;
        result?;
        let retained = worker.find(&doc.id)?;
        assert_eq!(retained.status, "queued");
        assert_eq!(retained.attempts, 2);
        assert_eq!(retained.pages.len(), 1);
        assert!(retained.metadata.is_none());
        assert_eq!(fs::read(&source)?, pdf_bytes('Q'));
        assert_eq!(pending.load(Ordering::Acquire), 0);
        Ok(())
    }

    #[test]
    fn pending_deletions_cancel_backends_without_stopping_the_engine() {
        let stopped = Arc::new(AtomicBool::new(false));
        let pending = Arc::new(AtomicUsize::new(1));
        let pdf = Arc::new(AtomicBool::new(false));
        let llm = Arc::new(AtomicBool::new(false));
        let mut bridge = CancellationBridge::with_pending_deletions(
            stopped.clone(),
            pending.clone(),
            vec![pdf.clone(), llm.clone()],
        );
        bridge.thread.take().unwrap().join().unwrap();
        assert!(pdf.load(Ordering::Acquire));
        assert!(llm.load(Ordering::Acquire));
        assert!(!stopped.load(Ordering::Acquire));
        assert_eq!(pending.load(Ordering::Acquire), 1);
    }

    #[test]
    fn queued_user_actions_are_drained_before_background_processing() -> Result<()> {
        let (_temporary, mut worker) = worker()?;
        let source = worker.config.inbox.path.join("queued.pdf");
        fs::write(&source, pdf_bytes('Q'))?;
        discover(&mut worker)?;
        worker.config.general.setup_complete = true;
        let doc = worker.store.documents()?.remove(0);
        let (sender, commands) = mpsc::channel();
        sender.send(Command::Refresh)?;
        sender.send(Command::Pause(true))?;
        sender.send(Command::Exit)?;
        worker.run(commands)?;
        let retained = worker.find(&doc.id)?;
        assert_eq!(retained.status, "queued");
        assert_eq!(retained.attempts, 0);
        assert!(retained.pages.is_empty());
        assert_eq!(fs::read(&source)?, pdf_bytes('Q'));
        Ok(())
    }

    #[test]
    fn failed_deletion_commands_release_the_interrupt_and_disconnected_jobs_do_not_leak_it()
    -> Result<()> {
        let (_temporary, mut worker) = worker()?;
        let (sender, commands) = mpsc::channel();
        for id in ["missing-one", "missing-two"] {
            assert!(queue_job(
                &sender,
                &worker.pending_deletions,
                Command::ForgetHistory(id.into())
            ));
        }
        assert_eq!(worker.pending_deletions.load(Ordering::Acquire), 2);
        sender.send(Command::Exit)?;
        worker.run(commands)?;
        assert_eq!(worker.pending_deletions.load(Ordering::Acquire), 0);
        assert!(!queue_job(
            &sender,
            &worker.pending_deletions,
            Command::ForgetHistory("disconnected".into())
        ));
        assert_eq!(worker.pending_deletions.load(Ordering::Acquire), 0);
        Ok(())
    }

    #[test]
    fn inbox_deletion_is_independent_of_processing_status() -> Result<()> {
        for status in [
            "queued",
            "retry_pending",
            "failed",
            "OCR",
            "extracting_text",
            "correcting",
            "analyzing",
            "rewriting",
            "ready_to_file",
            "duplicate",
        ] {
            let (_temporary, mut worker) = worker()?;
            let source = worker.config.inbox.path.join("delete.pdf");
            fs::write(&source, pdf_bytes('D'))?;
            discover(&mut worker)?;
            let mut doc = worker.store.documents()?.remove(0);
            doc.status = status.into();
            doc.pages = vec![page()];
            worker.store.save(&doc)?;
            worker.delete_inbox(&doc.id, Path::new(&doc.path), &doc.current_hash, |path| {
                fs::remove_file(path)?;
                Ok(())
            })?;
            let deleted = worker.find(&doc.id)?;
            assert_eq!(deleted.status, "deleted", "{status}");
            assert_eq!(deleted.pages.len(), 1);
            assert!(!source.exists());
        }
        Ok(())
    }

    #[test]
    fn inbox_deletion_rechecks_confirmation_and_retains_saved_profile() -> Result<()> {
        let (_temporary, mut worker) = worker()?;
        let source = worker.config.inbox.path.join("delete.pdf");
        fs::write(&source, pdf_bytes('D'))?;
        discover(&mut worker)?;
        let doc = worker.store.documents()?.remove(0);
        assert!(
            worker
                .delete_inbox(
                    &doc.id,
                    Path::new("other.pdf"),
                    &doc.current_hash,
                    |_| panic!("Stale confirmation must not delete")
                )
                .is_err()
        );
        fs::write(&source, pdf_bytes('E'))?;
        assert!(
            worker
                .delete_inbox(
                    &doc.id,
                    Path::new(&doc.path),
                    &doc.current_hash,
                    |_| panic!("Changed bytes must not be deleted")
                )
                .is_err()
        );
        fs::write(&source, pdf_bytes('D'))?;
        worker.delete_inbox(&doc.id, Path::new(&doc.path), &doc.current_hash, |path| {
            // Injected recycler operates only on this synthetic fixture.
            fs::remove_file(path)?;
            Ok(())
        })?;
        assert!(!source.exists());
        assert_eq!(worker.find(&doc.id)?.status, "deleted");
        discover(&mut worker)?;
        assert!(worker.store.document(&doc.id)?.is_some());
        Ok(())
    }

    #[test]
    fn forgetting_history_refuses_live_inbox_files_and_never_touches_archived_bytes() -> Result<()>
    {
        let (_temporary, mut worker) = worker()?;
        let source = worker.config.inbox.path.join("keep.pdf");
        fs::write(&source, pdf_bytes('K'))?;
        discover(&mut worker)?;
        let mut doc = worker.store.documents()?.remove(0);
        assert!(worker.forget_history(&doc.id).is_err());
        let destination = worker.config.archive.roots[0].join("keep.pdf");
        fs::rename(&source, &destination)?;
        doc.path = destination.to_string_lossy().into();
        doc.status = "filed".into();
        worker.store.save(&doc)?;
        worker.forget_history(&doc.id)?;
        assert!(worker.store.document(&doc.id)?.is_none());
        assert_eq!(fs::read(&destination)?, pdf_bytes('K'));
        Ok(())
    }

    #[test]
    fn reconciliation_handles_incomplete_arrivals_duplicates_and_app_temporary_files() -> Result<()>
    {
        let (_temporary, mut worker) = worker()?;
        let path = worker.config.inbox.path.join("scan.PDF");
        fs::write(&path, b"%PDF-1.4\nunfinished")?;
        fs::write(
            worker.config.inbox.path.join(".scanpilot-crash.pdf"),
            pdf_bytes('T'),
        )?;
        fs::write(worker.config.inbox.path.join("not-a-pdf.txt"), b"ignored")?;
        discover(&mut worker)?;
        assert!(worker.store.documents()?.is_empty());
        fs::write(&path, pdf_bytes('A'))?;
        discover(&mut worker)?;
        discover(&mut worker)?;
        assert_eq!(worker.store.documents()?.len(), 1);
        let first = worker.store.documents()?.remove(0);
        fs::write(
            worker.config.inbox.path.join("duplicate.pdf"),
            pdf_bytes('A'),
        )?;
        discover(&mut worker)?;
        let documents = worker.store.documents()?;
        assert_eq!(documents.len(), 2);
        assert_eq!(
            worker
                .store
                .hash_matches(&first.current_hash, &first.id)?
                .len(),
            1
        );
        Ok(())
    }

    #[test]
    fn reconcile_detects_same_second_changes_and_preserves_original_hash_and_date() -> Result<()> {
        let (_temporary, mut worker) = worker()?;
        let path = worker.config.inbox.path.join("scan.pdf");
        fs::write(&path, pdf_bytes('A'))?;
        discover(&mut worker)?;
        let original = worker.store.documents()?.remove(0);
        let canonical = path.canonicalize()?;
        let old_time = worker.observed[&canonical].1;
        let seconds = old_time.duration_since(SystemTime::UNIX_EPOCH)?.as_secs();
        let changed_time = SystemTime::UNIX_EPOCH + Duration::new(seconds, 999_999_900);
        fs::write(&path, pdf_bytes('B'))?;
        fs::File::options()
            .write(true)
            .open(&path)?
            .set_modified(changed_time)?;
        discover(&mut worker)?;
        let updated = worker.store.documents()?.remove(0);
        assert_eq!(updated.id, original.id);
        assert_eq!(updated.original_hash, original.original_hash);
        assert_eq!(updated.fallback_date, original.fallback_date);
        assert_ne!(updated.current_hash, original.current_hash);
        assert!(updated.pages.is_empty());
        Ok(())
    }

    #[test]
    fn classifier_failure_preserves_rename_stages_and_manual_name_on_retry() -> Result<()> {
        let (_temporary, mut worker) = worker()?;
        let path = worker.config.inbox.path.join("scan.pdf");
        fs::write(&path, pdf_bytes('A'))?;
        discover(&mut worker)?;
        let mut doc = worker.store.documents()?.remove(0);
        let pdf = MockPdf::new();
        let llm = MockLlm::new();
        llm.fail_rank.store(true, Ordering::SeqCst);
        worker.process_with_backends(&mut doc, false, &pdf, &llm)?;
        assert_eq!(doc.status, "ready_to_file");
        assert!(
            doc.error
                .as_deref()
                .is_some_and(|error| error.contains("Renaming succeeded"))
        );
        assert!(doc.path.ends_with("2026-12-25 Synthetic invoice.pdf"));
        assert_eq!(doc.pages.len(), 1);
        assert!(doc.metadata.is_some());
        worker.command(Command::Rename {
            id: doc.id.clone(),
            name: "Manual choice.pdf".into(),
        })?;
        worker.command(Command::Retry(doc.id.clone()))?;
        let mut doc = worker.find(&doc.id)?;
        llm.fail_rank.store(false, Ordering::SeqCst);
        worker.process_with_backends(&mut doc, false, &pdf, &llm)?;
        assert!(doc.path.ends_with("Manual choice.pdf"));
        assert!(doc.error.is_none());
        assert_eq!(pdf.calls.load(Ordering::SeqCst), 1);
        assert_eq!(llm.analyses.load(Ordering::SeqCst), 1);
        assert_eq!(llm.corrections.load(Ordering::SeqCst), 1);
        assert_eq!(llm.rankings.load(Ordering::SeqCst), 2);
        discover(&mut worker)?;
        assert_eq!(
            worker.store.documents()?.len(),
            1,
            "Self-generated rename must not rediscover a new document"
        );
        Ok(())
    }

    #[test]
    fn failed_analysis_and_restart_reuse_completed_ocr() -> Result<()> {
        let (_temporary, mut worker) = worker()?;
        let path = worker.config.inbox.path.join("scan.pdf");
        fs::write(&path, pdf_bytes('A'))?;
        discover(&mut worker)?;
        let mut doc = worker.store.documents()?.remove(0);
        let pdf = MockPdf::new();
        let mut offline = MockLlm::new();
        offline.fail_analysis = true;
        assert!(
            worker
                .process_with_backends(&mut doc, false, &pdf, &offline)
                .is_err()
        );
        let mut persisted = Store::open(&worker.app_dir.join("state.db"))?
            .documents()?
            .remove(0);
        assert_eq!(persisted.pages.len(), 1);
        assert_eq!(persisted.corrected_pages.len(), 1);
        let online = MockLlm::new();
        worker.process_with_backends(&mut persisted, false, &pdf, &online)?;
        assert_eq!(pdf.calls.load(Ordering::SeqCst), 1);
        assert_eq!(online.corrections.load(Ordering::SeqCst), 0);
        Ok(())
    }

    #[test]
    fn changing_source_during_ocr_discards_results_and_never_renames() -> Result<()> {
        let (_temporary, mut worker) = worker()?;
        let path = worker.config.inbox.path.join("scan.pdf");
        fs::write(&path, pdf_bytes('A'))?;
        discover(&mut worker)?;
        let mut doc = worker.store.documents()?.remove(0);
        let mut pdf = MockPdf::new();
        pdf.mutate_during_ocr = true;
        assert!(
            worker
                .process_with_backends(&mut doc, false, &pdf, &MockLlm::new())
                .is_err()
        );
        assert!(doc.pages.is_empty());
        assert!(path.exists());
        assert!(worker.store.operations()?.is_empty());
        Ok(())
    }

    #[test]
    fn test_mode_and_rewrite_retry_are_non_destructive_and_bounded() -> Result<()> {
        let (_temporary, mut worker) = worker()?;
        let path = worker.config.inbox.path.join("scan.pdf");
        fs::write(&path, pdf_bytes('A'))?;
        worker.config.ocr.replace_pdf_text_layer = true;
        let mut sample = Document::new(&path, filing::hash_file(&path)?);
        let original = sample.current_hash.clone();
        let pdf = MockPdf::new();
        let llm = MockLlm::new();
        worker.process_with_backends(&mut sample, true, &pdf, &llm)?;
        assert_eq!(filing::hash_file(&path)?, original);
        assert!(worker.store.documents()?.is_empty());
        assert!(worker.store.operations()?.is_empty());
        assert_eq!(pdf.rewrites.load(Ordering::SeqCst), 0);
        discover(&mut worker)?;
        let mut doc = worker.store.documents()?.remove(0);
        worker.process_with_backends(&mut doc, false, &pdf, &llm)?;
        worker.command(Command::Retry(doc.id.clone()))?;
        doc = worker.find(&doc.id)?;
        worker.process_with_backends(&mut doc, false, &pdf, &llm)?;
        assert_eq!(pdf.rewrites.load(Ordering::SeqCst), 1);
        assert_eq!(doc.original_hash, original);
        assert_ne!(doc.current_hash, doc.original_hash);
        Ok(())
    }

    #[test]
    fn archive_scan_updates_stale_hashes_and_retry_rejects_archived_or_deleted_docs() -> Result<()>
    {
        let (_temporary, mut worker) = worker()?;
        assert!(worker.command(Command::HashScan).is_err());
        worker.config.archive.hash_scan_enabled = true;
        let path = worker.config.archive.roots[0].join("archived.pdf");
        fs::write(&path, pdf_bytes('A'))?;
        worker.command(Command::HashScan)?;
        let archived = worker.store.documents()?.remove(0);
        assert_eq!(archived.status, "filed");
        assert!(worker.command(Command::Retry(archived.id.clone())).is_err());
        assert!(
            worker
                .command(Command::Reanalyze(archived.id.clone()))
                .is_err()
        );
        assert!(
            worker
                .command(Command::Recycle {
                    id: archived.id.clone()
                })
                .is_err()
        );
        fs::write(&path, pdf_bytes('B'))?;
        worker.command(Command::HashScan)?;
        let updated = worker.find(&archived.id)?;
        assert_ne!(updated.current_hash, archived.current_hash);
        assert_eq!(updated.id, archived.id);
        assert!(worker.store.hash_scan_coverage()?[0].1);
        fs::create_dir(worker.config.archive.roots[0].join("unindexed"))?;
        worker.command(Command::HashScan)?;
        assert!(
            !worker.store.hash_scan_coverage()?[0].1,
            "An unindexed subtree means coverage is incomplete"
        );
        worker.refresh_index();
        worker.command(Command::HashScan)?;
        assert!(worker.store.hash_scan_coverage()?[0].1);
        let mut deleted =
            Document::new(&worker.config.inbox.path.join("deleted.pdf"), "old".into());
        deleted.status = "deleted".into();
        worker.store.save(&deleted)?;
        worker.reconcile()?;
        assert_eq!(worker.find(&deleted.id)?.status, "deleted");
        assert!(worker.command(Command::Retry(deleted.id.clone())).is_err());
        Ok(())
    }

    #[test]
    fn embedding_failure_is_actionable_without_hidden_lexical_fallback() -> Result<()> {
        let (_temporary, mut worker) = worker()?;
        worker.config.archive.use_embeddings = true;
        worker.config.ollama.embedding_model.clear();
        let path = worker.config.inbox.path.join("scan.pdf");
        fs::write(&path, pdf_bytes('A'))?;
        discover(&mut worker)?;
        let mut document = worker.store.documents()?.remove(0);
        let llm = MockLlm::new();
        worker.process_with_backends(&mut document, false, &MockPdf::new(), &llm)?;
        assert_eq!(document.status, "ready_to_file");
        assert!(document.destinations.is_empty());
        assert!(
            document
                .error
                .as_deref()
                .is_some_and(|error| error.contains("No lexical fallback"))
        );
        assert_eq!(llm.rankings.load(Ordering::SeqCst), 0);
        Ok(())
    }

    #[test]
    fn draft_test_restores_settings_and_index_on_success_and_error_without_writes() -> Result<()> {
        let (_temporary, mut worker) = worker()?;
        let path = worker.config.inbox.path.join("sample.pdf");
        fs::write(&path, pdf_bytes('A'))?;
        let hash = filing::hash_file(&path)?;
        let saved_config = toml::to_string(&worker.config)?;
        let saved_directories: Vec<_> = worker
            .directories
            .iter()
            .map(|directory| directory.id.clone())
            .collect();
        let draft_archive = worker.app_dir.parent().unwrap().join("draft-archive");
        fs::create_dir(&draft_archive)?;
        let mut draft = worker.config.clone();
        draft.general.setup_complete = true;
        draft.archive.roots = vec![draft_archive.clone()];
        draft.ocr.replace_pdf_text_layer = true;
        draft.naming.template = "{year} Draft {description}".into();
        let (sender, events) = mpsc::channel();
        worker.events = sender;
        let pdf = MockPdf::new();
        worker.test_with_config_and_backends(&path, draft.clone(), &pdf, &MockLlm::new())?;
        let result = events
            .try_iter()
            .find_map(|event| match event {
                Event::TestResult(document) => Some(document),
                _ => None,
            })
            .unwrap();
        assert_eq!(result.names[0], "2026 Draft Synthetic invoice.pdf");
        assert_eq!(result.path, path.to_string_lossy());
        assert_eq!(filing::hash_file(&path)?, hash);
        assert_eq!(pdf.rewrites.load(Ordering::SeqCst), 0);
        assert!(worker.store.documents()?.is_empty());
        assert!(worker.store.operations()?.is_empty());
        assert_eq!(fs::read_dir(draft_archive)?.count(), 0);
        assert!(!worker.app_dir.join("config.toml").exists());
        assert_eq!(toml::to_string(&worker.config)?, saved_config);
        assert_eq!(
            worker
                .directories
                .iter()
                .map(|directory| directory.id.clone())
                .collect::<Vec<_>>(),
            saved_directories
        );
        assert!(
            worker
                .test_with_config_and_backends(
                    &path.with_file_name("missing.pdf"),
                    draft,
                    &pdf,
                    &MockLlm::new()
                )
                .is_err()
        );
        assert_eq!(toml::to_string(&worker.config)?, saved_config);
        assert_eq!(
            worker
                .directories
                .iter()
                .map(|directory| directory.id.clone())
                .collect::<Vec<_>>(),
            saved_directories
        );
        Ok(())
    }

    #[test]
    fn vision_correction_is_per_page_and_cleans_images_on_success_and_failure() -> Result<()> {
        let (_temporary, mut worker) = worker()?;
        worker.config.ocr.use_vision_when_available = true;
        let path = worker.config.inbox.path.join("scan.pdf");
        fs::write(&path, pdf_bytes('A'))?;
        discover(&mut worker)?;
        let mut document = worker.store.documents()?.remove(0);
        document.pages = vec![
            page(),
            OcrPage {
                number: 2,
                lines: vec![],
                ..page()
            },
        ];
        worker.store.save(&document)?;
        let mut pdf = MockPdf::new();
        pdf.render_preview = true;
        let mut llm = MockLlm::new();
        llm.vision = true;
        worker.process_with_backends(&mut document, false, &pdf, &llm)?;
        assert_eq!(llm.image_calls.load(Ordering::SeqCst), 2);
        assert_eq!(llm.corrections.load(Ordering::SeqCst), 0);
        assert_eq!(pdf.previews.load(Ordering::SeqCst), 2);
        assert_eq!(document.corrected_pages.len(), 2);
        assert_eq!(fs::read_dir(worker.app_dir.join("work"))?.count(), 0);
        document.corrected_pages.clear();
        worker.store.save(&document)?;
        llm.fail_image = true;
        worker.process_with_backends(&mut document, false, &pdf, &llm)?;
        assert_eq!(document.correction_state, CorrectionState::Fallback);
        assert_eq!(document.correction_fallback_pages, vec![1, 2]);
        assert_eq!(
            document.corrected_pages.len(),
            2,
            "Complete fresh pages replace failed model output"
        );
        assert_eq!(
            worker.find(&document.id)?.correction_state,
            CorrectionState::Fallback
        );
        assert_eq!(document.status, "ready_to_file");
        assert_eq!(fs::read_dir(worker.app_dir.join("work"))?.count(), 0);
        Ok(())
    }

    #[test]
    fn incomplete_correction_uses_complete_fresh_ocr_and_never_rewrites_the_pdf() -> Result<()> {
        for malformed in [false, true] {
            let (_temporary, mut worker) = worker()?;
            worker.config.ocr.replace_pdf_text_layer = true;
            let path = worker.config.inbox.path.join("scan.pdf");
            fs::write(&path, pdf_bytes('A'))?;
            discover(&mut worker)?;
            let mut document = worker.store.documents()?.remove(0);
            let original = document.current_hash.clone();
            let pdf = MockPdf::new();
            let mut llm = MockLlm::new();
            llm.fail_correction = !malformed;
            llm.malformed_correction = malformed;
            worker.process_with_backends(&mut document, false, &pdf, &llm)?;
            assert_eq!(document.status, "ready_to_file");
            assert!(document.error.is_none());
            assert_eq!(document.correction_state, CorrectionState::Fallback);
            assert_eq!(document.correction_fallback_pages, vec![1]);
            assert_eq!(
                document.corrected_pages[0].lines[0].text,
                page().lines[0].text
            );
            assert!(document.text_layer_rewrite_skipped);
            assert!(!document.processing_warnings.is_empty());
            assert_eq!(pdf.rewrites.load(Ordering::SeqCst), 0);
            assert_eq!(filing::hash_file(Path::new(&document.path))?, original);
            let cached = Store::open(&worker.app_dir.join("state.db"))?
                .document(&document.id)?
                .unwrap();
            assert_eq!(cached.correction_state, CorrectionState::Fallback);
            worker.process_with_backends(&mut document, false, &pdf, &llm)?;
            assert_eq!(
                llm.corrections.load(Ordering::SeqCst),
                1,
                "Retry reuses completed fallback, never loops on correction"
            );
            let directory = &worker.directories[0];
            worker.command(Command::File {
                id: document.id.clone(),
                destination: Destination {
                    directory_id: directory.id.clone(),
                    path: directory.path.to_string_lossy().into(),
                    reason: "Explicit test approval".into(),
                    new_components: vec![],
                },
                approve_new: false,
            })?;
            assert_eq!(worker.find(&document.id)?.status, "filed");
        }
        Ok(())
    }

    #[test]
    fn a_bad_vision_page_preserves_other_verified_corrections_and_every_source_line() -> Result<()>
    {
        let (_temporary, mut worker) = worker()?;
        worker.config.ocr.use_vision_when_available = true;
        worker.config.ocr.replace_pdf_text_layer = true;
        let path = worker.config.inbox.path.join("scan.pdf");
        fs::write(&path, pdf_bytes('A'))?;
        discover(&mut worker)?;
        let mut document = worker.store.documents()?.remove(0);
        let mut second = page();
        second.number = 2;
        second.lines[0].id = "p2-l1".into();
        document.pages = vec![page(), second];
        let mut pdf = MockPdf::new();
        pdf.render_preview = true;
        let mut llm = MockLlm::new();
        llm.vision = true;
        llm.fail_image_page = Some(2);
        llm.image_numeric_change = true;
        worker.process_with_backends(&mut document, false, &pdf, &llm)?;
        assert_eq!(document.correction_fallback_pages, vec![2]);
        assert!(document.corrected_pages[0].lines[0].text.contains("789"));
        assert!(document.corrected_pages[1].lines[0].text.contains("123"));
        assert_eq!(pdf.rewrites.load(Ordering::SeqCst), 0);
        assert_eq!(fs::read_dir(worker.app_dir.join("work"))?.count(), 0);
        Ok(())
    }

    #[test]
    fn source_changes_and_cancellation_are_never_converted_to_ocr_fallback() -> Result<()> {
        let (_temporary, mut worker) = worker()?;
        worker.config.ocr.use_vision_when_available = true;
        let path = worker.config.inbox.path.join("scan.pdf");
        fs::write(&path, pdf_bytes('A'))?;
        discover(&mut worker)?;
        let mut document = worker.store.documents()?.remove(0);
        document.pages = vec![page()];
        let mut pdf = MockPdf::new();
        pdf.render_preview = true;
        let mut llm = MockLlm::new();
        llm.vision = true;
        llm.mutate_image_source = Some(path.clone());
        assert!(
            worker
                .process_with_backends(&mut document, false, &pdf, &llm)
                .is_err()
        );
        assert_eq!(document.correction_state, CorrectionState::Pending);
        assert!(document.corrected_pages.is_empty());
        assert_eq!(pdf.rewrites.load(Ordering::SeqCst), 0);
        fs::write(&path, pdf_bytes('A'))?;
        worker.stopped.store(true, Ordering::Release);
        llm.mutate_image_source = None;
        assert!(
            worker
                .process_with_backends(&mut document, false, &pdf, &llm)
                .is_err()
        );
        assert_eq!(document.correction_state, CorrectionState::Pending);
        Ok(())
    }

    #[test]
    fn unsafe_optional_pdf_rewrite_warns_without_blocking_analysis_or_filing() -> Result<()> {
        let (_temporary, mut worker) = worker()?;
        worker.config.ocr.replace_pdf_text_layer = true;
        let path = worker.config.inbox.path.join("scan.pdf");
        fs::write(&path, pdf_bytes('A'))?;
        discover(&mut worker)?;
        let mut document = worker.store.documents()?.remove(0);
        let original = document.current_hash.clone();
        let mut pdf = MockPdf::new();
        pdf.fail_rewrite = true;
        let llm = MockLlm::new();
        worker.process_with_backends(&mut document, false, &pdf, &llm)?;
        assert_eq!(document.status, "ready_to_file");
        assert_eq!(document.correction_state, CorrectionState::Completed);
        assert!(document.text_layer_rewrite_skipped);
        assert_eq!(filing::hash_file(Path::new(&document.path))?, original);
        worker.process_with_backends(&mut document, false, &pdf, &llm)?;
        assert_eq!(pdf.rewrites.load(Ordering::SeqCst), 1);
        Ok(())
    }

    #[test]
    fn upgrade_recovers_old_correction_errors_and_manual_fresh_ocr_is_available() -> Result<()> {
        let (_temporary, mut worker) = worker()?;
        let path = worker.config.inbox.path.join("scan.pdf");
        fs::write(&path, pdf_bytes('A'))?;
        discover(&mut worker)?;
        let mut document = worker.store.documents()?.remove(0);
        document.pages = vec![page()];
        document.status = "failed".into();
        document.attempts = 99;
        document.retry_after = i64::MAX;
        document.error = Some("Correction omitted, added, or reordered page/line IDs".into());
        worker.store.save(&document)?;
        worker.backfill_profiles()?;
        document = worker.find(&document.id)?;
        assert_eq!(document.status, "queued");
        assert_eq!(document.attempts, 0);
        assert_eq!(document.retry_after, 0);
        worker.command(Command::UseFreshOcr(document.id.clone()))?;
        document = worker.find(&document.id)?;
        assert_eq!(document.correction_state, CorrectionState::Fallback);
        let mut llm = MockLlm::new();
        llm.fail_correction = true;
        let pdf = MockPdf::new();
        worker.process_with_backends(&mut document, false, &pdf, &llm)?;
        assert_eq!(document.status, "ready_to_file");
        assert_eq!(llm.corrections.load(Ordering::SeqCst), 0);
        worker.command(Command::Reanalyze(document.id.clone()))?;
        document = worker.find(&document.id)?;
        assert_eq!(document.correction_state, CorrectionState::Pending);
        assert!(document.processing_warnings.is_empty());
        assert!(!document.text_layer_rewrite_skipped);
        Ok(())
    }

    #[test]
    fn unresolved_journal_blocks_retry_and_recycle_requires_a_surviving_duplicate() -> Result<()> {
        let (_temporary, mut worker) = worker()?;
        let path = worker.config.inbox.path.join("scan.pdf");
        fs::write(&path, pdf_bytes('A'))?;
        discover(&mut worker)?;
        let mut document = worker.store.documents()?.remove(0);
        document.status = "duplicate".into();
        document.duplicate_paths = vec![
            worker.config.archive.roots[0]
                .join("missing.pdf")
                .to_string_lossy()
                .into(),
        ];
        worker.store.save(&document)?;
        assert!(
            worker
                .command(Command::Recycle {
                    id: document.id.clone()
                })
                .is_err()
        );
        assert!(
            path.exists(),
            "A stale duplicate flag must never be enough to delete"
        );
        let operation = Operation {
            id: uuid::Uuid::new_v4().to_string(),
            document_id: document.id.clone(),
            kind: "rename".into(),
            source: document.path.clone(),
            destination: worker
                .config
                .inbox
                .path
                .join("target.pdf")
                .to_string_lossy()
                .into(),
            hash: document.current_hash.clone(),
            status: "copied".into(),
            timestamp: chrono::Utc::now().to_rfc3339(),
        };
        worker.store.save_operation(&operation)?;
        assert!(worker.command(Command::Retry(document.id.clone())).is_err());
        assert!(
            worker
                .command(Command::Reanalyze(document.id.clone()))
                .is_err()
        );
        assert!(
            worker
                .command(Command::Rename {
                    id: document.id.clone(),
                    name: "Other.pdf".into()
                })
                .is_err()
        );
        assert!(path.exists());
        Ok(())
    }

    #[test]
    fn approved_new_folders_are_journaled_and_only_explicitly_undone_when_empty() -> Result<()> {
        let (_temporary, mut worker) = worker()?;
        let path = worker.config.inbox.path.join("scan.pdf");
        fs::write(&path, pdf_bytes('A'))?;
        discover(&mut worker)?;
        let mut document = worker.store.documents()?.remove(0);
        document.status = "ready_to_file".into();
        worker.store.save(&document)?;
        let directory = worker.directories[0].clone();
        let destination = Destination {
            directory_id: directory.id,
            path: directory.path.to_string_lossy().into(),
            reason: "Explicit fixture choice".into(),
            new_components: vec!["New".into(), "Nested".into()],
        };
        assert!(
            worker
                .command(Command::File {
                    id: document.id.clone(),
                    destination: destination.clone(),
                    approve_new: false
                })
                .is_err()
        );
        assert!(!directory.path.join("New").exists());
        worker.command(Command::File {
            id: document.id.clone(),
            destination,
            approve_new: true,
        })?;
        let operations = worker.store.operations()?;
        let folders: Vec<_> = operations
            .iter()
            .filter(|operation| operation.kind == "mkdir")
            .collect();
        assert_eq!(
            folders.len(),
            2,
            "Existing archive roots must never be journaled as app-created"
        );
        let movement = operations
            .iter()
            .find(|operation| operation.kind == "move")
            .unwrap();
        assert!(
            worker
                .command(Command::Undo(folders[1].id.clone()))
                .is_err(),
            "Never delete a nonempty directory"
        );
        assert!(
            filing::undo_to(
                &worker.store,
                &folders[1].id,
                &worker.config.inbox.path.join("irrelevant.pdf")
            )
            .is_err()
        );
        worker.command(Command::Undo(movement.id.clone()))?;
        assert!(
            directory.path.join("New/Nested").is_dir(),
            "Move undo never implicitly deletes folders"
        );
        worker.command(Command::Undo(folders[1].id.clone()))?;
        worker.command(Command::Undo(folders[0].id.clone()))?;
        assert!(directory.path.is_dir());
        assert!(!directory.path.join("New").exists());
        assert!(path.exists());
        Ok(())
    }
}

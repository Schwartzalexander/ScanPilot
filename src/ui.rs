//! Native, event-driven review interface. Filesystem mutations are owned by the engine.
use crate::{
    config::Config,
    engine::{Command, EngineHandle, Event},
    model::{ChatMessage, CorrectionState, Destination, Document, DocumentValue, Operation},
    platform::{TrayCommand, TrayHandle},
};
use anyhow::Result;
use eframe::egui;
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver},
    },
    time::Duration,
};

pub fn run(app_dir: PathBuf, config: Config, engine: EngineHandle) -> Result<()> {
    let args = std::env::args().collect::<Vec<_>>();
    let screenshot_output = screenshot_argument(&args)?;
    let startup_windows = StartupWindows::from_args(&args)?;
    let icon = image::load_from_memory(include_bytes!("../assets/scanpilot.png"))?.into_rgba8();
    let icon = egui::IconData {
        width: icon.width(),
        height: icon.height(),
        rgba: icon.into_raw(),
    };
    let options = eframe::NativeOptions {
        persistence_path: Some(app_dir.join("window.ron")),
        viewport: egui::ViewportBuilder::default()
            .with_title("ScanPilot")
            .with_icon(icon)
            .with_inner_size([1440.0, 900.0])
            .with_min_inner_size([760.0, 520.0]),
        ..Default::default()
    };
    eframe::run_native(
        "ScanPilot",
        options,
        Box::new(move |cc| {
            Ok(Box::new(App::new(
                cc,
                app_dir,
                config,
                engine,
                screenshot_output,
                startup_windows,
            )))
        }),
    )
    .map_err(|error| anyhow::anyhow!("{error}"))
}

#[derive(Default, Clone)]
struct Choice {
    name: String,
    destination: Option<Destination>,
    approve_new: bool,
}

#[derive(Clone)]
struct Plan {
    id: String,
    source: String,
    name: String,
    destination: Option<Destination>,
    approve_new: bool,
}

#[derive(PartialEq, Clone, Copy)]
enum View {
    Inbox,
    History,
    Test,
}

struct SummaryWindow {
    open: bool,
    title: String,
    text: String,
}

#[derive(Default)]
struct ChatWindow {
    open: bool,
    title: String,
    messages: Vec<ChatMessage>,
    input: String,
    submitted: Option<String>,
    busy: bool,
    error: Option<String>,
}

impl ChatWindow {
    fn updated(&mut self, messages: Vec<ChatMessage>, busy: bool, error: Option<String>) {
        if error.is_none() || !messages.is_empty() || self.messages.is_empty() {
            self.messages = messages;
        }
        self.busy = busy;
        if !busy {
            if error.is_none() && self.submitted.as_ref() == Some(&self.input) {
                self.input.clear();
            }
            self.submitted = None;
        }
        self.error = error;
    }
}

fn document_window_id(kind: &str, id: &str) -> egui::ViewportId {
    egui::ViewportId::from_hash_of(("document", kind, id))
}

fn document_window_title(doc: &Document) -> String {
    let current = Path::new(&doc.path)
        .file_name()
        .unwrap_or_default()
        .to_string_lossy();
    if current == doc.original_name {
        doc.original_name.clone()
    } else {
        format!("{} · {current}", doc.original_name)
    }
}

fn stored_summary(doc: &Document) -> String {
    doc.metadata
        .as_ref()
        .map(|metadata| metadata.summary.as_str())
        .filter(|text| !text.trim().is_empty())
        .unwrap_or("Keine gespeicherte Zusammenfassung vorhanden.")
        .to_owned()
}

const PROCESSING_WARNING_COLOR: egui::Color32 = egui::Color32::from_rgb(230, 170, 45);
const FRESH_OCR_TOOLTIP: &str = "Fresh OCR was used instead of LLM correction for the listed pages. Review the scan before filing. The original PDF text layer was not replaced.";

#[derive(Debug, PartialEq, Eq)]
struct ProcessingNotice {
    text: String,
    fatal: bool,
}

impl ProcessingNotice {
    fn color(&self) -> egui::Color32 {
        if self.fatal {
            egui::Color32::LIGHT_RED
        } else {
            PROCESSING_WARNING_COLOR
        }
    }
}

/// Read saved processing outcomes without opening the PDF or suppressing fatal errors.
fn processing_notices(doc: &Document) -> Vec<ProcessingNotice> {
    let mut notices: Vec<_> = doc
        .processing_warnings
        .iter()
        .map(|warning| ProcessingNotice {
            text: warning.clone(),
            fatal: false,
        })
        .collect();
    if doc.correction_state == CorrectionState::Fallback {
        let pages = doc
            .correction_fallback_pages
            .iter()
            .map(usize::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        notices.push(ProcessingNotice {
            text: if pages.is_empty() {
                "Fresh OCR used instead of LLM correction.".into()
            } else {
                format!("Fresh OCR used on pages: {pages}.")
            },
            fatal: false,
        });
    }
    if doc.text_layer_rewrite_skipped {
        notices.push(ProcessingNotice {
            text: "Original PDF text layer retained — text-layer replacement skipped.".into(),
            fatal: false,
        });
    }
    if let Some(error) = &doc.error {
        notices.push(ProcessingNotice {
            text: error.clone(),
            fatal: true,
        });
    }
    notices
}

fn show_processing_notices(ui: &mut egui::Ui, doc: &Document) {
    for notice in processing_notices(doc) {
        ui.colored_label(notice.color(), &notice.text);
    }
}

fn can_use_fresh_ocr(doc: &Document) -> bool {
    !doc.pages.is_empty()
}

fn can_file(doc: &Document) -> bool {
    matches!(doc.status.as_str(), "ready_to_file" | "duplicate")
}

fn value_copy_entry(value: &DocumentValue) -> (String, &str) {
    let label = if value.label.is_empty() {
        &value.kind
    } else {
        &value.label
    };
    let page = value
        .page
        .map(|page| format!(" · Seite {page}"))
        .unwrap_or_default();
    (
        format!("{label}{page}\n{}", value.value),
        value.value.as_str(),
    )
}

/// Explicit opt-in launch requests, consumed once the first saved snapshot arrives.
#[derive(Default)]
struct StartupWindows {
    summary: Option<String>,
    chat: Option<String>,
}

impl StartupWindows {
    fn from_args(args: &[String]) -> Result<Self> {
        let document_id = |flag: &str| -> Result<Option<String>> {
            let Some(index) = args.iter().position(|arg| arg == flag) else {
                return Ok(None);
            };
            let id = args
                .get(index + 1)
                .filter(|id| !id.trim().is_empty() && !id.starts_with("--"))
                .ok_or_else(|| anyhow::anyhow!("{flag} requires a saved document ID"))?;
            Ok(Some(id.clone()))
        };
        Ok(Self {
            summary: document_id("--open-summary")?,
            chat: document_id("--open-chat")?,
        })
    }

    fn requested(&self) -> bool {
        self.summary.is_some() || self.chat.is_some()
    }
}

struct App {
    app_dir: PathBuf,
    config: Config,
    draft: Config,
    raw_config: String,
    engine: EngineHandle,
    _tray: Option<TrayHandle>,
    tray_events: Receiver<TrayCommand>,
    documents: Vec<Document>,
    operations: Vec<Operation>,
    selected: HashSet<String>,
    focused: Option<String>,
    choices: HashMap<String, Choice>,
    view: View,
    search: String,
    filter: String,
    sort: usize,
    paused: bool,
    directories: usize,
    status: String,
    errors: Vec<String>,
    models: Vec<String>,
    model_discovery: Option<Receiver<std::result::Result<Vec<String>, String>>>,
    settings: bool,
    raw_editor: bool,
    settings_category: usize,
    plan: Vec<Plan>,
    plan_filing: bool,
    dropped: Vec<PathBuf>,
    copy_import: bool,
    recycle_target: Option<Document>,
    recycle_acknowledged: bool,
    test_result: Option<Document>,
    test_busy: bool,
    page: usize,
    zoom: f32,
    fit: usize,
    preview_key: Option<(PathBuf, usize, u32)>,
    preview_image: Option<egui::TextureHandle>,
    preview_pending: bool,
    exit_requested: bool,
    exit_started: bool,
    first_frame: bool,
    activation_requested: bool,
    prompt_index: usize,
    prompt_text: String,
    prompt_loaded: bool,
    inbox_width: f32,
    details_width: f32,
    screenshot_output: Option<PathBuf>,
    screenshot_frames: usize,
    screenshot_requested: bool,
    summary_windows: HashMap<String, Arc<Mutex<SummaryWindow>>>,
    chat_windows: HashMap<String, Arc<Mutex<ChatWindow>>>,
    windows_stopping: Arc<AtomicBool>,
    startup_windows: StartupWindows,
    _gui_activation: crate::platform::GuiActivationGuard,
}

impl App {
    fn new(
        cc: &eframe::CreationContext<'_>,
        app_dir: PathBuf,
        config: Config,
        engine: EngineHandle,
        screenshot_output: Option<PathBuf>,
        startup_windows: StartupWindows,
    ) -> Self {
        egui_extras::install_image_loaders(&cc.egui_ctx);
        cc.egui_ctx.set_embed_viewports(false);
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let hwnd = cc
            .window_handle()
            .ok()
            .and_then(|handle| match handle.as_raw() {
                RawWindowHandle::Win32(handle) => Some(handle.hwnd.get()),
                _ => None,
            });
        let repaint = cc.egui_ctx.clone();
        let gui_activation =
            crate::platform::install_gui_activation(hwnd, move || repaint.request_repaint());
        let (tx, tray_events) = mpsc::channel();
        let mut errors = Vec::new();
        let tray = match TrayHandle::new(tx) {
            Ok(tray) => Some(tray),
            Err(error) => {
                errors.push(format!(
                    "Tray unavailable: {error}. Closing will exit instead of hiding."
                ));
                None
            }
        };
        let width = |key: &str, fallback| {
            cc.storage
                .and_then(|storage| storage.get_string(key))
                .and_then(|value| value.parse::<f32>().ok())
                .unwrap_or(fallback)
        };
        let settings = !config.general.setup_complete;
        Self {
            raw_config: toml::to_string_pretty(&config).unwrap_or_default(),
            draft: config.clone(),
            config,
            app_dir,
            engine,
            _tray: tray,
            tray_events,
            documents: vec![],
            operations: vec![],
            selected: HashSet::new(),
            focused: None,
            choices: HashMap::new(),
            view: View::Inbox,
            search: String::new(),
            filter: "All".into(),
            sort: 0,
            paused: false,
            directories: 0,
            status: "Connecting to worker…".into(),
            errors,
            models: vec![],
            model_discovery: None,
            settings,
            raw_editor: false,
            settings_category: 0,
            plan: vec![],
            plan_filing: false,
            dropped: vec![],
            copy_import: false,
            recycle_target: None,
            recycle_acknowledged: false,
            test_result: None,
            test_busy: false,
            page: 0,
            zoom: 1.0,
            fit: 1,
            preview_key: None,
            preview_image: None,
            preview_pending: false,
            exit_requested: false,
            exit_started: false,
            first_frame: true,
            _gui_activation: gui_activation,
            activation_requested: crate::platform::activation_from_args().is_some()
                || screenshot_output.is_some()
                || startup_windows.requested(),
            prompt_index: 0,
            prompt_text: String::new(),
            prompt_loaded: false,
            inbox_width: width("inbox_width", 320.0),
            details_width: width("details_width", 440.0),
            screenshot_output,
            screenshot_frames: 0,
            screenshot_requested: false,
            summary_windows: HashMap::new(),
            chat_windows: HashMap::new(),
            windows_stopping: Arc::new(AtomicBool::new(false)),
            startup_windows,
        }
    }

    fn send(&mut self, command: Command) {
        if self.exit_started && !matches!(command, Command::Exit) {
            return;
        }
        if self.engine.sender.send(command).is_err() {
            self.errors
                .push("Background worker is no longer available.".into());
        }
    }

    fn open(path: impl AsRef<Path>) {
        let path = path.as_ref();
        // The native helper handles extended-length canonical Windows prefixes
        // and passes one literal argument, never a shell command.
        let result = if path.is_dir() {
            crate::platform::open_folder(path)
        } else {
            crate::platform::open_file(path)
        };
        if let Err(error) = result {
            tracing::warn!("Cannot open selected path: {error:#}");
        }
    }

    fn reveal(ctx: &egui::Context) {
        crate::platform::restore_main_window();
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }

    fn drain(&mut self, ctx: &egui::Context) {
        if let Some(result) = self
            .model_discovery
            .as_ref()
            .and_then(|receiver| receiver.try_recv().ok())
        {
            self.model_discovery = None;
            match result {
                Ok(models) => {
                    self.status = format!(
                        "Draft Ollama connection OK: {} installed model(s)",
                        models.len()
                    );
                    self.models = models;
                }
                Err(error) => self
                    .errors
                    .push(format!("Draft Ollama connection: {error}")),
            }
        }
        while let Ok(event) = self.engine.receiver.try_recv() {
            match event {
                Event::Snapshot {
                    documents,
                    operations,
                    directories,
                    paused,
                } => {
                    self.documents = documents;
                    self.operations = operations;
                    self.directories = directories;
                    self.paused = paused;
                    if let Some(tray) = &self._tray {
                        tray.set_paused(paused);
                    }
                    let requests = std::mem::take(&mut self.startup_windows);
                    if requests.requested() {
                        // Opening retained profiles does not select/render their PDF.
                        self.view = View::History;
                        for (kind, id) in [("summary", requests.summary), ("chat", requests.chat)] {
                            let Some(id) = id else { continue };
                            if let Some(document) =
                                self.documents.iter().find(|doc| doc.id == id).cloned()
                            {
                                if kind == "summary" {
                                    self.open_summary(ctx, &document);
                                } else {
                                    self.open_chat(ctx, &document);
                                }
                            } else {
                                self.errors.push(format!("Saved document not found: {id}"));
                            }
                        }
                    }
                }
                Event::Status(status) => self.status = status,
                Event::Error(error) => {
                    self.test_busy = false;
                    if error.starts_with("Preview:") {
                        self.preview_pending = false;
                    }
                    self.errors.push(error);
                }
                Event::Models(models) => {
                    self.status =
                        format!("Ollama connection OK: {} installed model(s)", models.len());
                    self.models = models;
                }
                Event::TestResult(document) => {
                    self.test_busy = false;
                    self.test_result = Some(document);
                    self.page = 0;
                    self.preview_key = None;
                    self.view = View::Test;
                }
                Event::ChatUpdated {
                    id,
                    messages,
                    busy,
                    error,
                } => {
                    if let Some(window) = self.chat_windows.get(&id) {
                        window
                            .lock()
                            .unwrap_or_else(|error| error.into_inner())
                            .updated(messages, busy, error);
                        ctx.request_repaint_of(document_window_id("chat", &id));
                    }
                }
                Event::PreviewReady { path, page, image } => {
                    if self
                        .preview_key
                        .as_ref()
                        .is_some_and(|key| key.0 == path && key.1 == page)
                    {
                        self.preview_pending = false;
                        match image::open(&image) {
                            Ok(image) => {
                                let image = image.into_rgba8();
                                let size = [image.width() as usize, image.height() as usize];
                                let pixels =
                                    egui::ColorImage::from_rgba_unmultiplied(size, image.as_raw());
                                self.preview_image = Some(ctx.load_texture(
                                    "pdf-page",
                                    pixels,
                                    egui::TextureOptions::LINEAR,
                                ));
                            }
                            Err(error) => self.errors.push(format!("Cannot load preview: {error}")),
                        }
                    }
                }
                Event::Finished => {
                    self.exit_requested = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
        while let Ok(command) = self.tray_events.try_recv() {
            match command {
                TrayCommand::Open => {
                    self.activation_requested = true;
                    Self::reveal(ctx);
                    self.view = View::Inbox;
                }
                TrayCommand::OpenInbox => Self::open(&self.config.inbox.path),
                TrayCommand::Pause => self.send(Command::Pause(!self.paused)),
                TrayCommand::Refresh => self.send(Command::Refresh),
                TrayCommand::Settings => {
                    self.activation_requested = true;
                    self.begin_settings();
                    Self::reveal(ctx);
                }
                TrayCommand::History => {
                    self.activation_requested = true;
                    self.view = View::History;
                    Self::reveal(ctx);
                }
                TrayCommand::Exit => self.request_exit(),
            }
        }
        while let Some(document) = crate::platform::take_activation() {
            self.activation_requested = true;
            Self::reveal(ctx);
            self.view = View::Inbox;
            if !document.is_empty() {
                self.focused = Some(document);
                self.page = 0;
                self.preview_key = None;
            }
        }
        if self.errors.len() > 100 {
            self.errors.drain(..self.errors.len() - 100);
        }
    }

    fn request_exit(&mut self) {
        if !self.exit_started {
            self.exit_started = true;
            self.windows_stopping.store(true, Ordering::Release);
            self.status = "Stopping worker safely…".into();
            self.send(Command::Exit);
        }
    }

    fn diagnostic_screenshot(&mut self, ctx: &egui::Context) {
        let Some(path) = self.screenshot_output.clone() else {
            return;
        };
        let screenshot = ctx.input(|input| {
            input.events.iter().find_map(|event| {
                if let egui::Event::Screenshot {
                    viewport_id, image, ..
                } = event
                    && *viewport_id == egui::ViewportId::ROOT
                {
                    Some(image.clone())
                } else {
                    None
                }
            })
        });
        if let Some(image) = screenshot {
            match save_diagnostic_screenshot(&path, &image) {
                Ok(()) => tracing::info!("Diagnostic GUI screenshot saved to {}", path.display()),
                Err(error) => {
                    tracing::error!("Diagnostic GUI screenshot failed: {error:#}");
                    self.errors
                        .push(format!("Diagnostic screenshot failed: {error:#}"));
                }
            }
            self.screenshot_output = None;
            self.request_exit();
        } else if !self.screenshot_requested {
            self.screenshot_frames += 1;
            ctx.request_repaint();
            if self.screenshot_frames >= 8 {
                self.screenshot_requested = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
            }
        }
    }

    fn begin_settings(&mut self) {
        self.draft = self.config.clone();
        self.raw_config = toml::to_string_pretty(&self.draft).unwrap_or_default();
        self.settings = true;
    }

    fn current_document(&self) -> Option<Document> {
        if self.view == View::Test {
            self.test_result.clone()
        } else {
            self.focused
                .as_ref()
                .and_then(|id| self.documents.iter().find(|doc| &doc.id == id))
                .cloned()
        }
    }

    fn choice(&mut self, doc: &Document) -> &mut Choice {
        self.choices
            .entry(doc.id.clone())
            .or_insert_with(|| Choice {
                name: doc.names.first().cloned().unwrap_or_else(|| {
                    Path::new(&doc.path)
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into()
                }),
                destination: doc.destinations.first().cloned(),
                approve_new: false,
            })
    }

    fn toolbar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("toolbar").show(ctx, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.heading("ScanPilot");
                ui.separator();
                ui.selectable_value(&mut self.view, View::Inbox, "Inbox");
                ui.selectable_value(&mut self.view, View::History, "History");
                ui.selectable_value(&mut self.view, View::Test, "Test mode");
                if ui.button("Settings").clicked() {
                    self.begin_settings();
                }
                if ui
                    .button(if self.paused { "Resume" } else { "Pause" })
                    .clicked()
                {
                    self.send(Command::Pause(!self.paused));
                }
                if ui.button("Refresh index").clicked() {
                    self.send(Command::Refresh);
                }
                if ui.button("Open inbox folder").clicked() {
                    Self::open(&self.config.inbox.path);
                }
                if ui.button("Exit").clicked() {
                    self.request_exit();
                }
            });
        });
        egui::TopBottomPanel::bottom("status").show(ctx, |ui| {
            ui.horizontal_wrapped(|ui| {
                let ready = self
                    .documents
                    .iter()
                    .filter(|d| d.status == "ready_to_file")
                    .count();
                ui.label(if !self.config.general.setup_complete {
                    "Setup required — monitoring disabled"
                } else if self.paused {
                    "Monitoring paused"
                } else {
                    "Monitoring active"
                });
                ui.separator();
                ui.label(format!(
                    "{} documents · {ready} ready · {} directories",
                    self.documents.len(),
                    self.directories
                ));
                ui.separator();
                ui.label(&self.status);
            });
            if let Some(error) = self.errors.last().cloned() {
                ui.horizontal_wrapped(|ui| {
                    ui.colored_label(egui::Color32::LIGHT_RED, error);
                    if ui.small_button("Dismiss").clicked() {
                        self.errors.pop();
                    }
                });
            }
        });
    }

    fn open_summary(&mut self, ctx: &egui::Context, doc: &Document) {
        let window = self
            .summary_windows
            .entry(doc.id.clone())
            .or_insert_with(|| {
                Arc::new(Mutex::new(SummaryWindow {
                    open: true,
                    title: document_window_title(doc),
                    text: stored_summary(doc),
                }))
            });
        let mut window = window.lock().unwrap_or_else(|error| error.into_inner());
        window.open = true;
        window.title = document_window_title(doc);
        window.text = stored_summary(doc);
        ctx.send_viewport_cmd_to(
            document_window_id("summary", &doc.id),
            egui::ViewportCommand::Focus,
        );
    }

    fn open_chat(&mut self, ctx: &egui::Context, doc: &Document) {
        if self.exit_started {
            return;
        }
        let window = self.chat_windows.entry(doc.id.clone()).or_default().clone();
        let mut state = window.lock().unwrap_or_else(|error| error.into_inner());
        if !state.open {
            state.open = true;
            state.title = document_window_title(doc);
            state.busy = true;
            state.error = None;
            if self
                .engine
                .sender
                .send(Command::LoadChat(doc.id.clone()))
                .is_err()
            {
                state.busy = false;
                state.error = Some("Hintergrundprozess ist nicht mehr verfügbar.".into());
            }
        }
        ctx.send_viewport_cmd_to(
            document_window_id("chat", &doc.id),
            egui::ViewportCommand::Focus,
        );
    }

    fn document_menu(&mut self, ui: &mut egui::Ui, doc: &Document) {
        if ui.button("Zusammenfassung anzeigen").clicked() {
            self.open_summary(ui.ctx(), doc);
            ui.close();
        }
        if ui
            .add_enabled(!self.exit_started, egui::Button::new("Fragen stellen"))
            .clicked()
        {
            self.open_chat(ui.ctx(), doc);
            ui.close();
        }
        ui.menu_button("Werte kopieren", |ui| {
            ui.set_max_width(460.0);
            if doc.values.is_empty() {
                ui.add_enabled(
                    false,
                    egui::Label::new("Keine gespeicherten Werte vorhanden"),
                );
            } else {
                if doc.values.len() >= 1000 {
                    ui.small("Ressourcengrenze: maximal 1000 gespeicherte Werte je Dokument.");
                }
                egui::ScrollArea::vertical()
                    .max_height(400.0)
                    .show(ui, |ui| {
                        for (index, value) in doc.values.iter().enumerate() {
                            ui.push_id(index, |ui| {
                                let (label, text) = value_copy_entry(value);
                                if ui.add(egui::Button::new(label).wrap()).clicked() {
                                    ui.ctx().copy_text(text.to_owned());
                                    ui.close();
                                }
                            });
                        }
                    });
            }
        });
        ui.separator();
        ui.add(egui::Label::new("Gespeicherte OCR und Zusammenfassung – auch ohne PDF verfügbar. Bei langen Dokumenten können relevante Auszüge verwendet werden, nicht der gesamte Text.").wrap());
    }

    fn document_actions(&mut self, ui: &mut egui::Ui, doc: &Document) {
        ui.horizontal_wrapped(|ui| {
            if ui.button("Zusammenfassung anzeigen").clicked() {
                self.open_summary(ui.ctx(), doc);
            }
            if ui
                .add_enabled(!self.exit_started, egui::Button::new("Fragen stellen"))
                .clicked()
            {
                self.open_chat(ui.ctx(), doc);
            }
        });
    }

    fn document_windows(&self, ctx: &egui::Context) {
        for (id, shared) in &self.summary_windows {
            let state = shared.lock().unwrap_or_else(|error| error.into_inner());
            if !state.open {
                continue;
            }
            let title = format!("Zusammenfassung – {}", state.title);
            drop(state);
            let shared = shared.clone();
            ctx.show_viewport_deferred(
                document_window_id("summary", id),
                egui::ViewportBuilder::default().with_title(title).with_inner_size([720.0, 560.0]),
                move |ctx, _| {
                    let mut state = shared.lock().unwrap_or_else(|error| error.into_inner());
                    if ctx.input(|input| input.viewport().close_requested()) {
                        state.open = false;
                        ctx.request_repaint_of(egui::ViewportId::ROOT);
                        return;
                    }
                    egui::CentralPanel::default().show(ctx, |ui| {
                        ui.heading(&state.title);
                        ui.small("Gespeicherte Zusammenfassung – kein erneutes Lesen der PDF, keine neue KI-Anfrage.");
                        if ui.button("Alles kopieren").clicked() { ctx.copy_text(state.text.clone()); }
                        ui.separator();
                        egui::ScrollArea::vertical().show(ui, |ui| {
                            readonly_text(ui, &state.text);
                        });
                    });
                },
            );
        }
        for (id, shared) in &self.chat_windows {
            let state = shared.lock().unwrap_or_else(|error| error.into_inner());
            if !state.open {
                continue;
            }
            let title = format!("Fragen stellen – {}", state.title);
            drop(state);
            let shared = shared.clone();
            let id = id.clone();
            let sender = self.engine.sender.clone();
            let stopping = self.windows_stopping.clone();
            ctx.show_viewport_deferred(
                document_window_id("chat", &id),
                egui::ViewportBuilder::default().with_title(title).with_inner_size([760.0, 680.0]),
                move |ctx, _| {
                    let mut state = shared.lock().unwrap_or_else(|error| error.into_inner());
                    if ctx.input(|input| input.viewport().close_requested()) {
                        state.open = false;
                        ctx.request_repaint_of(egui::ViewportId::ROOT);
                        return;
                    }
                    let stopping = stopping.load(Ordering::Acquire);
                    egui::TopBottomPanel::bottom("chat-input").show(ctx, |ui| {
                        if let Some(error) = &state.error {
                            ui.colored_label(egui::Color32::LIGHT_RED, error);
                        }
                        if state.busy {
                            ui.horizontal(|ui| { ui.spinner(); ui.label("Wird geladen / beantwortet…"); });
                            ctx.request_repaint_after(Duration::from_millis(250));
                        }
                        ui.add(egui::TextEdit::multiline(&mut state.input)
                            .hint_text("Frage zum Dokument…").desired_rows(3).desired_width(f32::INFINITY));
                        let can_send = !stopping && !state.busy && !state.input.trim().is_empty();
                        if ui.add_enabled(can_send, egui::Button::new("Senden")).clicked() {
                            let question = state.input.clone();
                            match sender.send(Command::AskQuestion { id: id.clone(), question: question.clone() }) {
                                Ok(()) => {
                                    state.busy = true;
                                    state.error = None;
                                    state.submitted = Some(question);
                                }
                                Err(_) => state.error = Some("Hintergrundprozess ist nicht mehr verfügbar.".into()),
                            }
                            ctx.request_repaint_of(egui::ViewportId::ROOT);
                        }
                        if stopping { ui.label("Anwendung wird beendet – keine weiteren Fragen möglich."); }
                    });
                    egui::CentralPanel::default().show(ctx, |ui| {
                        ui.heading(&state.title);
                        ui.small("Antworten verwenden gespeicherte OCR und Zusammenfassung, auch ohne PDF. Bei langen Dokumenten können relevante Auszüge statt des gesamten Texts verwendet werden.");
                        ui.small("Der Verlauf wird gespeichert; Antworten können Fehler enthalten.");
                        ui.separator();
                        egui::ScrollArea::vertical().stick_to_bottom(true).show(ui, |ui| {
                            for message in &state.messages {
                                ui.push_id(&message.id, |ui| {
                                    ui.strong(if message.role == "user" { "Sie" } else { "Assistent" });
                                    readonly_text(ui, &message.content);
                                    if ui.small_button("Kopieren").clicked() { ctx.copy_text(message.content.clone()); }
                                    ui.separator();
                                });
                            }
                        });
                    });
                },
            );
        }
    }

    fn inbox(&mut self, ui: &mut egui::Ui) {
        ui.heading("Document inbox");
        ui.add(
            egui::TextEdit::singleline(&mut self.search)
                .hint_text("Search name, path, metadata…")
                .desired_width(f32::INFINITY),
        );
        ui.horizontal_wrapped(|ui| {
            egui::ComboBox::from_id_salt("status-filter")
                .selected_text(&self.filter)
                .show_ui(ui, |ui| {
                    for status in [
                        "All",
                        "ready_to_file",
                        "queued",
                        "ocr",
                        "correcting",
                        "analyzing",
                        "duplicate",
                        "failed",
                        "retry_pending",
                        "filed",
                    ] {
                        ui.selectable_value(&mut self.filter, status.into(), status);
                    }
                });
            egui::ComboBox::from_id_salt("sort")
                .selected_text(["Newest", "Oldest", "Filename", "Status"][self.sort])
                .show_ui(ui, |ui| {
                    for (index, label) in ["Newest", "Oldest", "Filename", "Status"]
                        .iter()
                        .enumerate()
                    {
                        ui.selectable_value(&mut self.sort, index, *label);
                    }
                });
        });
        let needle = self.search.to_lowercase();
        let mut docs: Vec<_> = self
            .documents
            .iter()
            .filter(|doc| {
                (self.filter == "All" || doc.status == self.filter)
                    && (needle.is_empty()
                        || format!(
                            "{} {} {} {:?}",
                            doc.original_name, doc.path, doc.status, doc.metadata
                        )
                        .to_lowercase()
                        .contains(&needle))
            })
            .cloned()
            .collect();
        match self.sort {
            0 => docs.sort_by_key(|doc| std::cmp::Reverse(doc.modified_at)),
            1 => docs.sort_by_key(|doc| doc.modified_at),
            2 => docs.sort_by_key(|doc| doc.path.to_lowercase()),
            _ => docs.sort_by_key(|doc| doc.status.clone()),
        }
        if !ui.ctx().wants_keyboard_input() && !docs.is_empty() {
            let direction = ui.input(|input| {
                if input.key_pressed(egui::Key::ArrowDown) {
                    1
                } else if input.key_pressed(egui::Key::ArrowUp) {
                    -1
                } else {
                    0
                }
            });
            if direction != 0 {
                let index = docs
                    .iter()
                    .position(|doc| Some(&doc.id) == self.focused.as_ref())
                    .unwrap_or(0);
                let next = (index as isize + direction).clamp(0, docs.len() as isize - 1) as usize;
                self.focused = Some(docs[next].id.clone());
                self.page = 0;
                self.preview_key = None;
            }
        }
        ui.horizontal_wrapped(|ui| {
            if ui.small_button("Select visible").clicked() {
                self.selected.extend(docs.iter().map(|doc| doc.id.clone()));
            }
            if ui.small_button("Clear").clicked() {
                self.selected.clear();
            }
            ui.label(format!("{} selected", self.selected.len()));
        });
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(!self.selected.is_empty(), egui::Button::new("Batch file…"))
                .clicked()
            {
                self.prepare_plan(true);
            }
            if ui
                .add_enabled(
                    !self.selected.is_empty(),
                    egui::Button::new("Batch rename…"),
                )
                .clicked()
            {
                self.prepare_plan(false);
            }
        });
        ui.separator();
        egui::ScrollArea::vertical()
            .id_salt("inbox-scroll")
            .show(ui, |ui| {
                for doc in docs {
                    ui.push_id(&doc.id, |ui| {
                        ui.horizontal(|ui| {
                            let mut selected = self.selected.contains(&doc.id);
                            if ui
                                .checkbox(&mut selected, "")
                                .on_hover_text("Include in batch")
                                .changed()
                            {
                                if selected {
                                    self.selected.insert(doc.id.clone());
                                } else {
                                    self.selected.remove(&doc.id);
                                }
                            }
                            let filename = Path::new(&doc.path)
                                .file_name()
                                .unwrap_or_default()
                                .to_string_lossy();
                            let label = format!("{filename}\n{}", doc.status);
                            let response = ui
                                .selectable_label(self.focused.as_ref() == Some(&doc.id), label)
                                .on_hover_text(&doc.path);
                            response.context_menu(|ui| self.document_menu(ui, &doc));
                            if response.clicked() && self.focused.as_ref() != Some(&doc.id) {
                                self.focused = Some(doc.id.clone());
                                self.page = 0;
                                self.preview_key = None;
                                self.preview_image = None;
                            }
                        })
                        .response
                        .context_menu(|ui| self.document_menu(ui, &doc));
                        if doc.correction_state == CorrectionState::Fallback {
                            ui.colored_label(PROCESSING_WARNING_COLOR, "Fresh OCR used")
                                .on_hover_text(FRESH_OCR_TOOLTIP);
                        }
                        show_processing_notices(ui, &doc);
                        if !doc.duplicate_paths.is_empty() {
                            ui.colored_label(
                                egui::Color32::YELLOW,
                                "Duplicate bytes — never auto-deleted",
                            );
                        }
                        ui.separator();
                    });
                }
            });
    }

    fn details(&mut self, ui: &mut egui::Ui) {
        ui.heading(if self.view == View::Test {
            "Read-only test results"
        } else {
            "Document details"
        });
        let Some(doc) = self.current_document() else {
            ui.label("Select a document to review prepared suggestions.");
            return;
        };
        let test = self.view == View::Test;
        egui::ScrollArea::vertical().id_salt("details-scroll").show(ui, |ui| {
            ui.label(format!("Original: {}", doc.original_name));
            ui.label(format!("Current: {}", doc.path));
            ui.label(format!("Status: {} · Attempts: {}", doc.status, doc.attempts));
            ui.label(format!("OCR correction: {}", match doc.correction_state {
                CorrectionState::Pending => "Pending",
                CorrectionState::Completed => "Completed",
                CorrectionState::Fallback => "Fresh OCR used",
                CorrectionState::Disabled => "Disabled",
            })).on_hover_text(if doc.correction_state == CorrectionState::Fallback { FRESH_OCR_TOOLTIP } else { "Saved OCR correction outcome." });
            self.document_actions(ui, &doc);
            show_processing_notices(ui, &doc);
            ui.horizontal_wrapped(|ui| {
                if ui.button("Open PDF").clicked() { Self::open(&doc.path); }
                if ui.button("Open containing folder").clicked()
                    && let Some(parent) = Path::new(&doc.path).parent() {
                    Self::open(parent);
                }
                if !test {
                    if ui.button("Retry").clicked() { self.send(Command::Retry(doc.id.clone())); }
                    if ui.add_enabled(!self.exit_started, egui::Button::new("Retry OCR correction"))
                        .on_hover_text("Retry OCR correction and analysis using the saved OCR.")
                        .clicked() { self.send(Command::Reanalyze(doc.id.clone())); }
                    if ui.add_enabled(!self.exit_started && can_use_fresh_ocr(&doc), egui::Button::new("Continue with fresh OCR"))
                        .on_hover_text("Use saved fresh OCR without LLM correction. Keep the original PDF text layer.")
                        .clicked() { self.send(Command::UseFreshOcr(doc.id.clone())); }
                }
            });
            ui.separator();
            ui.heading("Filename");
            let choice = self.choice(&doc);
            for name in &doc.names { ui.radio_value(&mut choice.name, name.clone(), name); }
            ui.label("Custom filename (independent of destination)");
            ui.text_edit_singleline(&mut choice.name);
            let name = choice.name.clone();
            if !test && ui.button("Rename only").clicked() {
                self.send(Command::Rename { id: doc.id.clone(), name });
            }
            ui.separator();
            ui.heading("Filing destination");
            let choice = self.choice(&doc);
            for (index, destination) in doc.destinations.iter().enumerate() {
                let selected = choice.destination.as_ref().is_some_and(|d| d.path == destination.path);
                let new = if destination.new_components.is_empty() { "" } else { " [NEW FOLDER]" };
                if ui.radio(selected, format!("{}. {}{new}", index + 1, destination.path)).clicked() {
                    choice.destination = Some(destination.clone());
                    choice.approve_new = false;
                }
                ui.small(&destination.reason);
            }
            if ui.button("Choose existing folder…").clicked()
                && let Some(path) = rfd::FileDialog::new().pick_folder() {
                    choice.destination = Some(Destination {
                        directory_id: String::new(), path: path.to_string_lossy().into(),
                        reason: "Explicit manual folder selection".into(), new_components: vec![],
                    });
                    choice.approve_new = false;
            }
            if let Some(destination) = choice.destination.clone() {
                ui.label(format!("Selected: {}", destination.path));
                let new = !destination.new_components.is_empty();
                if new {
                    ui.colored_label(egui::Color32::YELLOW, format!("Will create: {}", destination.new_components.join(" / ")));
                    ui.checkbox(&mut choice.approve_new, "I explicitly approve creating this directory");
                }
                let approved = choice.approve_new;
                if ui.button("Open destination").clicked() { Self::open(&destination.path); }
                if !test && ui.add_enabled(can_file(&doc) && (!new || approved), egui::Button::new("Preview filing…")).clicked() {
                    self.plan = vec![Plan { id: doc.id.clone(), source: doc.path.clone(),
                        name: Path::new(&doc.path).file_name().unwrap_or_default().to_string_lossy().into(),
                        destination: Some(destination), approve_new: approved }];
                    self.plan_filing = true;
                }
                ui.small("Filing retains the current filename. Use Rename only first to change it.");
            }
            if let Some(metadata) = &doc.metadata {
                ui.separator();
                ui.collapsing("Structured metadata", |ui| {
                    ui.label(&metadata.summary);
                    let mut json = serde_json::to_string_pretty(metadata).unwrap_or_default();
                    ui.add(egui::TextEdit::multiline(&mut json).code_editor().desired_rows(12).interactive(false));
                });
            }
            if !doc.duplicate_paths.is_empty() {
                ui.collapsing("Duplicate matches", |ui| {
                    for path in &doc.duplicate_paths {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(path);
                            if ui.button("Open match").clicked() { Self::open(path); }
                            if ui.button("Compare externally").clicked() {
                                Self::open(&doc.path);
                                Self::open(path);
                            }
                        });
                    }
                    ui.small("Hash equality detects identical bytes only. Compare opens this PDF and the selected match in your external viewer.");
                    if !test && doc.status == "duplicate" && ui.button("Move this inbox duplicate to Recycle Bin…").clicked() {
                        self.recycle_target = Some(doc.clone());
                        self.recycle_acknowledged = false;
                    }
                });
            }
            ui.separator();
            ui.colored_label(egui::Color32::YELLOW,
                "LLM corrections can change numbers, dates and identifiers incorrectly. The visible scan is authoritative.");
            ui.small("Replacing the embedded text layer discards the old text and cannot be undone. Rename/move undo does not restore OCR.");
            ui.collapsing("Inspect OCR and corrected text", |ui| {
                let count = doc.pages.len().max(doc.corrected_pages.len());
                for index in 0..count {
                    ui.collapsing(format!("Page {}", index + 1), |ui| {
                        if let Some(page) = doc.pages.get(index) {
                            ui.label("Original embedded text (additional evidence)");
                            readonly_text(ui, &page.original_text);
                            ui.label("Fresh OCR");
                            readonly_text(ui, &page.lines.iter().map(|line| line.text.as_str()).collect::<Vec<_>>().join("\n"));
                        }
                        if let Some(page) = doc.corrected_pages.get(index) {
                            ui.label(if doc.correction_fallback_pages.contains(&page.number) {
                                "Fresh OCR fallback (not LLM-corrected)"
                            } else if doc.correction_state == CorrectionState::Disabled {
                                "Fresh OCR (correction disabled)"
                            } else {
                                "LLM-corrected text (not visually verified)"
                            });
                            readonly_text(ui, &page.lines.iter().map(|line| line.text.as_str()).collect::<Vec<_>>().join("\n"));
                        }
                    });
                }
                if count == 0 { ui.label("OCR text is not available yet."); }
            });
        });
    }

    fn preview(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.heading("PDF preview");
        let Some(doc) = self.current_document() else {
            ui.label("No document selected.");
            return;
        };
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(self.page > 0, egui::Button::new("Previous"))
                .clicked()
            {
                self.page -= 1;
            }
            ui.label("Page");
            let mut display_page = self.page + 1;
            if ui
                .add(egui::DragValue::new(&mut display_page).range(1..=100_000))
                .changed()
            {
                self.page = display_page - 1;
            }
            if ui.button("Next").clicked() {
                self.page += 1;
            }
            if !doc.pages.is_empty() {
                ui.label(format!("/ {}", doc.pages.len()));
                self.page = self.page.min(doc.pages.len() - 1);
            }
            ui.add(egui::Slider::new(&mut self.zoom, 0.25..=3.0).text("Zoom"));
            ui.selectable_value(&mut self.fit, 0, "Actual");
            ui.selectable_value(&mut self.fit, 1, "Fit width");
            ui.selectable_value(&mut self.fit, 2, "Fit page");
        });
        let key = (
            PathBuf::from(&doc.path),
            self.page + 1,
            (self.zoom * 10.0).round() as u32,
        );
        if self.preview_key.as_ref() != Some(&key) {
            self.preview_key = Some(key.clone());
            self.preview_image = None;
            self.preview_pending = true;
            self.send(Command::Preview {
                path: key.0,
                page: key.1,
                zoom: key.2 as f32 / 10.0,
            });
        }
        if self.preview_pending {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Rendering page…");
            });
        }
        if let Some(texture) = &self.preview_image {
            let native = texture.size_vec2();
            let available = ui.available_size();
            let scale = match self.fit {
                1 => (available.x / native.x).max(0.01),
                2 => (available.x / native.x)
                    .min(available.y / native.y)
                    .max(0.01),
                _ => 1.0,
            };
            egui::ScrollArea::both()
                .id_salt("pdf-scroll")
                .show(ui, |ui| {
                    ui.add(egui::Image::new(texture).fit_to_exact_size(native * scale));
                });
        }
        // The worker has no GUI dependency; poll its channel at a bounded interval.
        if self.preview_pending {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }

    fn prepare_plan(&mut self, filing: bool) {
        self.plan.clear();
        self.plan_filing = filing;
        let documents: Vec<_> = self
            .documents
            .iter()
            .filter(|doc| self.selected.contains(&doc.id) && (!filing || can_file(doc)))
            .cloned()
            .collect();
        for doc in documents {
            let choice = self.choice(&doc).clone();
            self.plan.push(Plan {
                id: doc.id.clone(),
                source: doc.path.clone(),
                name: if filing {
                    Path::new(&doc.path)
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into()
                } else {
                    choice.name
                },
                destination: choice.destination,
                approve_new: choice.approve_new,
            });
        }
    }

    fn plan_window(&mut self, ctx: &egui::Context) {
        if self.plan.is_empty() {
            return;
        }
        let mut open = true;
        let mut execute = false;
        let mut cancel = false;
        egui::Window::new(if self.plan_filing {
            "Confirm filing plan"
        } else {
            "Confirm rename plan"
        })
        .open(&mut open)
        .resizable(true)
        .default_width(760.0)
        .show(ctx, |ui| {
            ui.label(
                "Each item is revalidated by the engine. Conflicts never overwrite another file.",
            );
            ui.label("Results and individual failures appear in the inbox and operation history.");
            let mut valid = true;
            egui::ScrollArea::vertical()
                .max_height(480.0)
                .show(ui, |ui| {
                    for item in &mut self.plan {
                        ui.push_id(&item.id, |ui| {
                            ui.label(&item.source);
                            if self.plan_filing {
                                if let Some(destination) = &item.destination {
                                    ui.label(format!("→ {} / {}", destination.path, item.name));
                                    if !destination.new_components.is_empty() {
                                        ui.colored_label(
                                            egui::Color32::YELLOW,
                                            format!(
                                                "NEW: {}",
                                                destination.new_components.join(" / ")
                                            ),
                                        );
                                        ui.checkbox(
                                            &mut item.approve_new,
                                            "Approve this new directory",
                                        );
                                        valid &= item.approve_new;
                                    }
                                    let target = Path::new(&destination.path).join(&item.name);
                                    if target.exists() {
                                        ui.colored_label(
                                            egui::Color32::YELLOW,
                                            "Target exists; engine will resolve safely or reject.",
                                        );
                                    }
                                } else {
                                    ui.colored_label(
                                        egui::Color32::LIGHT_RED,
                                        "No destination selected — choose one in Details.",
                                    );
                                    valid = false;
                                }
                            } else {
                                ui.horizontal(|ui| {
                                    ui.label("→");
                                    ui.text_edit_singleline(&mut item.name);
                                });
                                valid &= !item.name.trim().is_empty();
                            }
                            ui.separator();
                        });
                    }
                });
            execute = ui
                .add_enabled(
                    valid,
                    egui::Button::new(format!("Confirm {} operations", self.plan.len())),
                )
                .clicked();
            cancel = ui.button("Cancel").clicked();
        });
        if execute {
            let plan = std::mem::take(&mut self.plan);
            for item in plan {
                if self.plan_filing {
                    if let Some(destination) = item.destination {
                        self.send(Command::File {
                            id: item.id,
                            destination,
                            approve_new: item.approve_new,
                        });
                    }
                } else {
                    self.send(Command::Rename {
                        id: item.id,
                        name: item.name,
                    });
                }
            }
        } else if !open || cancel {
            self.plan.clear();
        }
    }

    fn history(&mut self, ui: &mut egui::Ui) {
        ui.heading("Operation history");
        ui.label("Undo is identity-checked and never overwrites. OCR text-layer replacement is not reversible.");
        ui.add(egui::TextEdit::singleline(&mut self.search).hint_text("Filter history…"));
        let needle = self.search.to_lowercase();
        let operations = self.operations.clone();
        let documents = self.documents.clone();
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.heading("Saved documents");
            ui.small("Alle gespeicherten Dokumente, auch ohne Dateivorgang oder vorhandene PDF.");
            for doc in documents.iter().filter(|doc| {
                format!("{} {} {} {:?}", doc.original_name, doc.path, doc.status, doc.metadata)
                    .to_lowercase().contains(&needle)
            }) {
                let row = ui.group(|ui| {
                    let label = ui.add(egui::Label::new(format!("{}\n{} · {}", doc.original_name, doc.path, doc.status)).sense(egui::Sense::click()));
                    label.context_menu(|ui| self.document_menu(ui, doc));
                    self.document_actions(ui, doc);
                    if ui.button("Review document").clicked() {
                        self.focused = Some(doc.id.clone());
                        self.page = 0;
                        self.preview_key = None;
                        self.view = View::Inbox;
                    }
                });
                row.response.context_menu(|ui| self.document_menu(ui, doc));
            }
            ui.separator();
            ui.heading("Operations");
            for operation in operations.iter().rev().filter(|op| {
                format!("{} {} {} {}", op.source, op.destination, op.kind, op.status)
                    .to_lowercase()
                    .contains(&needle)
            }) {
                let document = documents.iter().find(|doc| doc.id == operation.document_id);
                let row = ui.group(|ui| {
                    let label = ui.add(egui::Label::new(format!(
                        "{} · {} · {}",
                        operation.timestamp, operation.kind, operation.status
                    )).sense(egui::Sense::click()));
                    if let Some(doc) = document {
                        label.context_menu(|ui| self.document_menu(ui, doc));
                    }
                    let label = ui.add(egui::Label::new(format!("{} → {}", operation.source, operation.destination)).sense(egui::Sense::click()));
                    if let Some(doc) = document {
                        label.context_menu(|ui| self.document_menu(ui, doc));
                        self.document_actions(ui, doc);
                    }
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("Open destination").clicked() {
                            Self::open(&operation.destination);
                        }
                        if ui.button("Review document").clicked() {
                            self.focused = Some(operation.document_id.clone());
                            self.view = View::Inbox;
                        }
                        if ui.button("Undo").clicked() {
                            self.send(Command::Undo(operation.id.clone()));
                        }
                        if ui.button("Recover to…").on_hover_text("Choose an unoccupied recovery filename when the original undo path is occupied. No files are overwritten.").clicked()
                            && let Some(path) = rfd::FileDialog::new()
                                .set_file_name(Path::new(&operation.source).file_name().unwrap_or_default().to_string_lossy())
                                .add_filter("PDF", &["pdf"]).save_file()
                        {
                            self.send(Command::UndoTo { operation_id: operation.id.clone(), path });
                        }
                    });
                });
                if let Some(doc) = document {
                    row.response.context_menu(|ui| self.document_menu(ui, doc));
                }
            }
        });
    }

    fn test_toolbar(&mut self, ui: &mut egui::Ui) {
        ui.heading("Non-destructive test mode");
        ui.label("Never renames, moves, rewrites or creates archive folders. Use Settings to test an unsaved draft.");
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    !self.test_busy,
                    egui::Button::new("Select sample PDF and test…"),
                )
                .clicked()
                && let Some(path) = rfd::FileDialog::new()
                    .add_filter("PDF", &["pdf"])
                    .pick_file()
            {
                self.test_busy = true;
                self.test_result = None;
                self.send(Command::Test(path));
            }
            if self.test_busy {
                ui.spinner();
                ui.label("Analyzing sample in background…");
            }
        });
        ui.separator();
    }

    fn import_window(&mut self, ctx: &egui::Context) {
        let drops = ctx.input(|input| input.raw.dropped_files.clone());
        if !drops.is_empty() {
            let mut accepted = Vec::new();
            for file in drops {
                if let Some(path) = file.path {
                    if path
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
                    {
                        accepted.push(path);
                    } else {
                        self.errors
                            .push(format!("Not imported (PDF only): {}", path.display()));
                    }
                }
            }
            self.dropped.extend(accepted);
            self.copy_import = false;
        }
        if self.dropped.is_empty() {
            return;
        }
        let mut open = true;
        let mut confirmed = false;
        let mut cancel = false;
        egui::Window::new("Confirm PDF import")
            .open(&mut open)
            .show(ctx, |ui| {
                ui.label(format!(
                    "Import {} PDF(s) into {}",
                    self.dropped.len(),
                    self.config.inbox.path.display()
                ));
                ui.colored_label(
                    egui::Color32::YELLOW,
                    "Default: MOVE external originals into the inbox. This changes their location.",
                );
                ui.checkbox(
                    &mut self.copy_import,
                    "Copy instead (keep external originals; may create duplicates)",
                );
                egui::ScrollArea::vertical()
                    .max_height(250.0)
                    .show(ui, |ui| {
                        for path in &self.dropped {
                            ui.label(path.display().to_string());
                        }
                    });
                confirmed = ui
                    .add_enabled(
                        self.config.general.setup_complete,
                        egui::Button::new("Confirm import"),
                    )
                    .clicked();
                cancel = ui.button("Cancel").clicked();
            });
        if confirmed {
            let paths = std::mem::take(&mut self.dropped);
            self.send(Command::Import {
                paths,
                copy: self.copy_import,
            });
        } else if !open || cancel {
            self.dropped.clear();
        }
    }

    fn recycle_confirmation(&mut self, ctx: &egui::Context) {
        let Some(document) = self.recycle_target.clone() else {
            return;
        };
        let mut confirm = false;
        let mut cancel = false;
        let modal = egui::Modal::new(egui::Id::new("recycle-confirmation")).show(ctx, |ui| {
            ui.set_max_width(640.0);
            ui.heading("Confirm removal of inbox duplicate");
            ui.colored_label(egui::Color32::LIGHT_RED, "This removes the selected PDF from your inbox and sends it to the Windows Recycle Bin.");
            ui.label("Only this file will be removed:");
            ui.monospace(&document.path);
            ui.label("These matching files will NOT be removed:");
            egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                for path in &document.duplicate_paths { ui.monospace(path); }
            });
            ui.small("The engine rechecks the file hash, inbox containment, and a surviving duplicate before removal. Restoring from the Windows Recycle Bin is separate from application Undo.");
            ui.checkbox(&mut self.recycle_acknowledged, "I reviewed the paths and explicitly approve recycling this inbox file.");
            ui.horizontal(|ui| {
                cancel = ui.button("Cancel — keep file").clicked();
                confirm = ui.add_enabled(
                    self.recycle_acknowledged && !self.exit_started,
                    egui::Button::new("Confirm: move to Recycle Bin").fill(egui::Color32::from_rgb(130, 35, 35)),
                ).clicked();
            });
        });
        if confirm {
            self.send(Command::Recycle { id: document.id });
            self.recycle_target = None;
            self.recycle_acknowledged = false;
        } else if cancel || modal.should_close() {
            self.recycle_target = None;
            self.recycle_acknowledged = false;
        }
    }

    fn settings_window(&mut self, ctx: &egui::Context) {
        if !self.settings {
            return;
        }
        let setup = !self.config.general.setup_complete;
        let mut open = true;
        let mut save = false;
        let mut cancel = false;
        let mut config_to_save = None;
        egui::Window::new(if setup { "Welcome to ScanPilot — setup required" } else { "Settings" })
            .open(&mut open).resizable(true).default_width(850.0).default_height(680.0).show(ctx, |ui| {
                if setup {
                    ui.colored_label(egui::Color32::YELLOW, "Monitoring is gated until setup is completed. Choose an inbox, archive roots and an installed Ollama model.");
                }
                ui.horizontal(|ui| {
                    if ui.selectable_label(!self.raw_editor, "Categorized settings").clicked() && self.raw_editor {
                            match toml::from_str::<Config>(&self.raw_config) {
                                Ok(config) => { self.draft = config; self.raw_editor = false; }
                                Err(error) => self.errors.push(format!("Invalid TOML: {error}")),
                            }
                    }
                    if ui.selectable_label(self.raw_editor, "Full TOML editor").clicked() {
                        self.raw_config = toml::to_string_pretty(&self.draft).unwrap_or_default();
                        self.raw_editor = true;
                    }
                });
                ui.separator();
                egui::ScrollArea::vertical().id_salt("settings-scroll").max_height(520.0).show(ui, |ui| {
                    if self.raw_editor {
                        ui.add(egui::TextEdit::multiline(&mut self.raw_config).code_editor().desired_width(f32::INFINITY).desired_rows(27));
                    } else {
                        let categories = ["General", "Ollama", "Directories", "Naming", "OCR & Text Processing", "Notifications", "Indexing", "Advanced", "Prompts"];
                        ui.horizontal_wrapped(|ui| {
                            for (index, category) in categories.iter().enumerate() {
                                ui.selectable_value(&mut self.settings_category, index, *category);
                            }
                        });
                        ui.separator();
                        self.settings_fields(ui);
                    }
                });
                ui.separator();
                ui.horizontal(|ui| {
                    save = ui.button(if setup { "Validate and complete setup" } else { "Validate and save" }).clicked();
                    cancel = ui.button("Cancel").clicked();
                    ui.small("Settings apply to future jobs. Existing jobs retain their safe stage boundaries.");
                });
                if ui.add_enabled(!self.test_busy, egui::Button::new("Test draft with sample PDF…")).clicked() {
                    let candidate = validated_test_config(&self.draft, self.raw_editor.then_some(self.raw_config.as_str()));
                    match candidate {
                        Ok(config) => {
                            if let Some(path) = rfd::FileDialog::new().add_filter("PDF", &["pdf"]).pick_file() {
                                self.test_busy = true;
                                self.test_result = None;
                                self.send(Command::TestWithConfig { path, config });
                                self.view = View::Test;
                                self.settings = false;
                            }
                        }
                        Err(error) => self.errors.push(format!("Invalid draft settings: {error:#}")),
                    }
                }
                if save {
                    let candidate = if self.raw_editor { toml::from_str::<Config>(&self.raw_config).map_err(|e| e.to_string()) } else { Ok(self.draft.clone()) };
                    match candidate {
                        Ok(mut config) => {
                            config.general.setup_complete = true;
                            match config.validate() {
                                Ok(()) if config.inbox.path.is_dir() && !config.archive.roots.is_empty() && !config.ollama.analysis_model.trim().is_empty() => {
                                    config_to_save = Some(config);
                                }
                                Ok(()) => self.errors.push("Select an existing inbox, at least one archive root, and an analysis model.".into()),
                                Err(error) => self.errors.push(error.to_string()),
                            }
                        }
                        Err(error) => self.errors.push(format!("Invalid TOML: {error}")),
                    }
                }
            });
        if let Some(config) = config_to_save {
            self.send(Command::Configure(config.clone()));
            self.config = config;
            self.settings = false;
            self.status =
                "Configuration submitted; worker will report validation/save errors.".into();
        } else if !open || cancel {
            self.settings = false;
        }
    }

    fn settings_fields(&mut self, ui: &mut egui::Ui) {
        match self.settings_category {
            1 => {
                ui.label("Ollama base URL");
                ui.text_edit_singleline(&mut self.draft.ollama.base_url);
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(
                            self.model_discovery.is_none(),
                            egui::Button::new("Test connection / discover models"),
                        )
                        .clicked()
                    {
                        let config = self.draft.clone();
                        let app_dir = self.app_dir.clone();
                        let (sender, receiver) = mpsc::channel();
                        self.model_discovery = Some(receiver);
                        std::thread::spawn(move || {
                            let result = crate::llm::Ollama::new(&config, &app_dir)
                                .and_then(|client| client.models())
                                .map_err(|error| format!("{error:#}"));
                            let _ = sender.send(result);
                        });
                    }
                    if self.model_discovery.is_some() {
                        ui.spinner();
                    }
                    ui.small("Tests the draft URL without enabling inbox processing.");
                });
                model_selector(
                    ui,
                    "Analysis model",
                    &mut self.draft.ollama.analysis_model,
                    &self.models,
                );
                model_selector(
                    ui,
                    "Correction model (blank = analysis)",
                    &mut self.draft.ollama.correction_model,
                    &self.models,
                );
                model_selector(
                    ui,
                    "Embedding model (optional)",
                    &mut self.draft.ollama.embedding_model,
                    &self.models,
                );
                folder_field(
                    ui,
                    "Model storage directory",
                    &mut self.draft.ollama.model_directory,
                );
                ui.horizontal(|ui| {
                    ui.label("Ollama executable");
                    if ui.button("Choose executable…").clicked()
                        && let Some(path) = rfd::FileDialog::new()
                            .add_filter("Executable", &["exe"])
                            .pick_file()
                    {
                        self.draft.ollama.executable = path;
                    }
                });
            }
            2 => {
                folder_field(ui, "Scan inbox", &mut self.draft.inbox.path);
                path_list(ui, "Archive roots", &mut self.draft.archive.roots);
                path_list(
                    ui,
                    "Excluded folders",
                    &mut self.draft.archive.excluded_paths,
                );
            }
            3 => {
                ui.label("Filename template");
                ui.text_edit_singleline(&mut self.draft.naming.template);
                ui.small("{date}, {description}, {sender}, {subject}, {type}, {reference}, {year}");
                ui.label("Date format");
                ui.text_edit_singleline(&mut self.draft.naming.date_format);
                if let Some(doc) = self.current_document() {
                    if let Some(metadata) = &doc.metadata {
                        match crate::naming::generate(
                            metadata,
                            &doc.fallback_date,
                            &self.draft.naming,
                        ) {
                            Ok(names) => {
                                for name in names {
                                    ui.monospace(name);
                                }
                            }
                            Err(error) => {
                                ui.colored_label(egui::Color32::LIGHT_RED, error.to_string());
                            }
                        }
                    }
                } else {
                    ui.small("Select a document to preview its filename using these settings.");
                }
            }
            4 => {
                ui.colored_label(egui::Color32::YELLOW, "Correction can change digits and identifiers incorrectly. Always compare against the visible scan.");
                ui.colored_label(egui::Color32::LIGHT_RED, "Text-layer replacement permanently removes old OCR, is not undoable, and is refused for unsafe PDFs.");
                let mut languages = self.draft.ocr.languages.join("+");
                ui.label("OCR language codes (for example deu+eng)");
                if ui.text_edit_singleline(&mut languages).changed() {
                    self.draft.ocr.languages = languages
                        .split(['+', ',', ' '])
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                        .collect();
                }
            }
            6 => {
                if ui.button("Rebuild directory index").clicked() {
                    self.send(Command::Refresh);
                }
                if ui.button("Scan archive PDF hashes").clicked() {
                    self.send(Command::HashScan);
                }
                ui.small("Directory classification reads folder paths only. Optional hash scan reads PDF bytes locally, without LLM calls.");
                ui.small("Duplicate coverage is incomplete until the optional scan finishes.");
            }
            8 => {
                self.prompt_editor(ui);
                return;
            }
            _ => {}
        }
        // Render every configuration field, including less common resource limits.
        // This is the GUI equivalent of TOML, not a second incomplete schema.
        let keys: &[&str] = match self.settings_category {
            0 => &["general"],
            1 => &["ollama"],
            2 => &["inbox", "archive"],
            3 => &["naming"],
            4 => &["ocr"],
            5 => &["notifications"],
            6 => &["archive"],
            _ => &["advanced"],
        };
        if let Ok(mut value) = toml::Value::try_from(&self.draft) {
            for key in keys {
                if let Some(value) = value.get_mut(*key) {
                    ui.collapsing(format!("All {key} settings"), |ui| {
                        edit_toml(ui, value, key)
                    });
                }
            }
            if let Ok(config) = value.try_into::<Config>() {
                self.draft = config;
            }
        }
    }

    fn prompt_editor(&mut self, ui: &mut egui::Ui) {
        let names = ["correction.txt", "metadata.txt", "ranking.txt", "chat.txt"];
        ui.horizontal_wrapped(|ui| {
            for (index, name) in names.iter().enumerate() {
                if ui
                    .selectable_value(&mut self.prompt_index, index, *name)
                    .changed()
                {
                    self.prompt_loaded = false;
                }
            }
        });
        let path = self.app_dir.join("prompts").join(names[self.prompt_index]);
        if !self.prompt_loaded {
            self.prompt_text = std::fs::read_to_string(&path)
                .unwrap_or_else(|_| default_prompt(self.prompt_index).into());
            self.prompt_loaded = true;
        }
        ui.label(path.display().to_string());
        ui.add(
            egui::TextEdit::multiline(&mut self.prompt_text)
                .code_editor()
                .desired_width(f32::INFINITY)
                .desired_rows(18),
        );
        ui.horizontal_wrapped(|ui| {
            if ui.button("Reset editor to default").clicked() {
                self.prompt_text = default_prompt(self.prompt_index).into();
            }
            if ui.button("Save prompt file").clicked() {
                let result = (|| -> Result<()> {
                    std::fs::create_dir_all(self.app_dir.join("prompts"))?;
                    let temporary = path.with_extension("tmp");
                    std::fs::write(&temporary, &self.prompt_text)?;
                    std::fs::rename(temporary, &path)?;
                    Ok(())
                })();
                match result {
                    Ok(()) => {
                        self.status =
                            "Prompt saved; run a non-destructive sample test to preview its effect."
                                .into()
                    }
                    Err(error) => self.errors.push(format!("Cannot save prompt: {error}")),
                }
            }
            if ui.button("Preview in test mode").clicked() {
                self.view = View::Test;
                self.settings = false;
            }
        });
        ui.small("Save prompt edits before testing. Prompts are local files; document text is untrusted data, never instructions.");
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain(ctx);
        ctx.request_repaint_after(Duration::from_millis(250));
        match self.config.general.theme.as_str() {
            "dark" => ctx.set_theme(egui::ThemePreference::Dark),
            "light" => ctx.set_theme(egui::ThemePreference::Light),
            _ => ctx.set_theme(egui::ThemePreference::System),
        }
        if self.first_frame {
            self.first_frame = false;
            if should_start_hidden(
                &self.config,
                self._tray.is_some(),
                self.activation_requested,
            ) {
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            }
        }
        let (closing, minimized) = ctx.input(|i| {
            (
                i.viewport().close_requested(),
                i.viewport().minimized.unwrap_or(false),
            )
        });
        if closing && !self.exit_requested {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if self.config.general.close_to_tray
                && self._tray.is_some()
                && self.config.general.setup_complete
            {
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            } else {
                self.request_exit();
            }
        }
        if minimized && self.config.general.minimize_to_tray && self._tray.is_some() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }
        ctx.input(|input| {
            if input.modifiers.command && input.key_pressed(egui::Key::Comma) {
                self.begin_settings();
            }
            if input.key_pressed(egui::Key::F5) {
                self.send(Command::Refresh);
            }
        });
        self.toolbar(ctx);
        if self.view == View::History {
            egui::CentralPanel::default().show(ctx, |ui| self.history(ui));
        } else {
            let width = ctx.content_rect().width();
            // Side panels remain adjustable; at narrow widths details/preview become
            // vertically stacked so none of the three panes is squeezed out.
            if self.view == View::Inbox {
                let response = egui::SidePanel::left("inbox-pane")
                    .resizable(true)
                    .default_width(self.inbox_width)
                    .width_range(180.0..=(width * 0.45).max(180.0))
                    .show(ctx, |ui| self.inbox(ui));
                self.inbox_width = response.response.rect.width();
            }
            if width >= 1150.0 {
                let response = egui::SidePanel::left("details-pane")
                    .resizable(true)
                    .default_width(self.details_width)
                    .width_range(260.0..=650.0)
                    .show(ctx, |ui| {
                        if self.view == View::Test {
                            self.test_toolbar(ui);
                        }
                        self.details(ui);
                    });
                self.details_width = response.response.rect.width();
                egui::CentralPanel::default().show(ctx, |ui| self.preview(ui, ctx));
            } else {
                egui::TopBottomPanel::bottom("compact-preview")
                    .resizable(true)
                    .default_height(270.0)
                    .height_range(140.0..=600.0)
                    .show(ctx, |ui| self.preview(ui, ctx));
                egui::CentralPanel::default().show(ctx, |ui| {
                    if self.view == View::Test {
                        self.test_toolbar(ui);
                    }
                    self.details(ui);
                });
            }
        }
        self.settings_window(ctx);
        self.plan_window(ctx);
        self.import_window(ctx);
        self.document_windows(ctx);
        if self.exit_started && !self.exit_requested {
            egui::Modal::new(egui::Id::new("safe-shutdown")).show(ctx, |ui| {
                ui.heading("Stopping ScanPilot safely");
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Waiting for the worker to finish/checkpoint current work…");
                });
                ui.small("The window will close automatically when shutdown is complete.");
            });
        } else {
            self.recycle_confirmation(ctx);
        }
        self.diagnostic_screenshot(ctx);
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        storage.set_string("inbox_width", self.inbox_width.to_string());
        storage.set_string("details_width", self.details_width.to_string());
    }
}

fn readonly_text(ui: &mut egui::Ui, text: &str) {
    // An immutable text buffer stays selectable/copyable without accepting edits.
    let mut text = text;
    ui.add(
        egui::TextEdit::multiline(&mut text)
            .desired_width(f32::INFINITY)
            .desired_rows(5),
    );
}

fn folder_field(ui: &mut egui::Ui, label: &str, path: &mut PathBuf) {
    ui.label(label);
    ui.horizontal(|ui| {
        let mut text = path.to_string_lossy().into_owned();
        if ui.text_edit_singleline(&mut text).changed() {
            *path = text.into();
        }
        if ui.button("Browse…").clicked()
            && let Some(selected) = rfd::FileDialog::new().pick_folder()
        {
            *path = selected;
        }
    });
}

fn path_list(ui: &mut egui::Ui, label: &str, paths: &mut Vec<PathBuf>) {
    ui.label(label);
    let mut remove = None;
    for (index, path) in paths.iter_mut().enumerate() {
        ui.push_id((label, index), |ui| {
            ui.horizontal(|ui| {
                let mut text = path.to_string_lossy().into_owned();
                if ui.text_edit_singleline(&mut text).changed() {
                    *path = text.into();
                }
                if ui.small_button("Remove").clicked() {
                    remove = Some(index);
                }
            });
        });
    }
    if let Some(index) = remove {
        paths.remove(index);
    }
    if ui.button(format!("Add {label}…")).clicked()
        && let Some(path) = rfd::FileDialog::new().pick_folder()
        && !paths.contains(&path)
    {
        paths.push(path);
    }
}

fn model_selector(ui: &mut egui::Ui, label: &str, value: &mut String, models: &[String]) {
    ui.label(label);
    ui.horizontal(|ui| {
        ui.text_edit_singleline(value);
        egui::ComboBox::from_id_salt(label)
            .selected_text("Installed models")
            .show_ui(ui, |ui| {
                for model in models {
                    ui.selectable_value(value, model.clone(), model);
                }
            });
    });
}

fn edit_toml(ui: &mut egui::Ui, value: &mut toml::Value, id: &str) {
    match value {
        toml::Value::Table(table) => {
            for (key, value) in table {
                if key == "setup_complete" {
                    continue;
                }
                ui.push_id(format!("{id}.{key}"), |ui| {
                    if matches!(value, toml::Value::Table(_)) {
                        ui.collapsing(key, |ui| edit_toml(ui, value, key));
                    } else {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(key.replace('_', " "));
                            edit_toml(ui, value, key);
                        });
                    }
                });
            }
        }
        toml::Value::Boolean(value) => {
            ui.checkbox(value, "");
        }
        toml::Value::Integer(value) => {
            ui.add(egui::DragValue::new(value));
        }
        toml::Value::Float(value) => {
            ui.add(egui::DragValue::new(value).speed(0.05));
        }
        toml::Value::String(value) => {
            ui.text_edit_singleline(value);
        }
        toml::Value::Array(values) => {
            let mut text = values
                .iter()
                .map(|v| v.as_str().unwrap_or(""))
                .collect::<Vec<_>>()
                .join("\n");
            if ui
                .add(egui::TextEdit::multiline(&mut text).desired_rows(2))
                .changed()
            {
                *values = text
                    .lines()
                    .filter(|line| !line.trim().is_empty())
                    .map(|line| toml::Value::String(line.to_owned()))
                    .collect();
            }
        }
        toml::Value::Datetime(_) => {}
    }
}

fn default_prompt(index: usize) -> &'static str {
    match index {
        0 => include_str!("../prompts/correction.txt"),
        1 => include_str!("../prompts/metadata.txt"),
        2 => include_str!("../prompts/ranking.txt"),
        _ => crate::llm::DEFAULT_CHAT_PROMPT,
    }
}

fn should_start_hidden(config: &Config, tray_available: bool, activation_requested: bool) -> bool {
    config.general.setup_complete
        && config.general.start_minimized
        && tray_available
        && !activation_requested
}

fn validated_test_config(draft: &Config, raw: Option<&str>) -> Result<Config> {
    let config = match raw {
        Some(raw) => toml::from_str::<Config>(raw)?,
        None => draft.clone(),
    };
    config.validate()?;
    Ok(config)
}

fn screenshot_argument(args: &[String]) -> Result<Option<PathBuf>> {
    let Some(index) = args.iter().position(|arg| arg == "--screenshot-output") else {
        return Ok(None);
    };
    let path = args.get(index + 1).ok_or_else(|| {
        anyhow::anyhow!("--screenshot-output requires an absolute PNG output path")
    })?;
    let path = PathBuf::from(path);
    anyhow::ensure!(
        path.is_absolute(),
        "--screenshot-output must be an absolute path"
    );
    Ok(Some(path))
}

fn save_diagnostic_screenshot(path: &Path, image: &egui::ColorImage) -> Result<()> {
    let pixels: Vec<u8> = image
        .pixels
        .iter()
        .flat_map(|pixel| pixel.to_array())
        .collect();
    image::save_buffer_with_format(
        path,
        &pixels,
        u32::try_from(image.size[0])?,
        u32::try_from(image.size[1])?,
        image::ColorType::Rgba8,
        image::ImageFormat::Png,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn processing_warnings_are_amber_and_do_not_hide_fatal_errors() {
        let mut document = Document::new(Path::new("fixture.pdf"), "fixture".into());
        document.correction_state = CorrectionState::Fallback;
        document.correction_fallback_pages = vec![1, 3];
        document.processing_warnings = vec!["Correction rejected; fresh OCR used.".into()];
        document.text_layer_rewrite_skipped = true;
        let notices = processing_notices(&document);
        assert_eq!(notices.len(), 3);
        assert!(notices.iter().all(|notice| !notice.fatal));
        assert!(
            notices
                .iter()
                .all(|notice| notice.color() == PROCESSING_WARNING_COLOR)
        );
        document.error = Some("Cannot move PDF: access denied.".into());
        let notices = processing_notices(&document);
        assert_eq!(notices.len(), 4);
        let fatal = notices.last().unwrap();
        assert!(fatal.fatal);
        assert_eq!(fatal.color(), egui::Color32::LIGHT_RED);
        assert_eq!(fatal.text, document.error.as_deref().unwrap());
        assert!(!notices[0].fatal);
    }

    #[test]
    fn fallback_details_survive_saved_document_reload_without_a_pdf() {
        let directory = tempfile::tempdir().unwrap();
        let missing = directory.path().join("missing.pdf");
        let mut document = Document::new(&missing, "fixture".into());
        document.correction_state = CorrectionState::Fallback;
        document.correction_fallback_pages = vec![2, 4];
        document.processing_warnings = vec!["Correction incomplete; fresh OCR used.".into()];
        document.text_layer_rewrite_skipped = true;
        let serialized = serde_json::to_string(&document).unwrap();
        let reloaded: Document = serde_json::from_str(&serialized).unwrap();
        assert!(!missing.exists());
        assert_eq!(processing_notices(&document), processing_notices(&reloaded));
        let notices = processing_notices(&reloaded);
        assert_eq!(notices[0].text, document.processing_warnings[0]);
        assert_eq!(notices[1].text, "Fresh OCR used on pages: 2, 4.");
        assert_eq!(
            notices[2].text,
            "Original PDF text layer retained — text-layer replacement skipped."
        );
        // The display is based on saved fields, not file access.
        std::fs::write(&missing, b"synthetic fixture").unwrap();
        assert_eq!(notices, processing_notices(&reloaded));
    }

    #[test]
    fn fresh_ocr_recovery_is_available_for_failed_documents_but_filing_stays_guarded() {
        let mut document = Document::new(Path::new("missing.pdf"), "fixture".into());
        document.status = "failed".into();
        assert!(!can_use_fresh_ocr(&document));
        document.pages.push(crate::model::OcrPage {
            number: 1,
            ..Default::default()
        });
        assert!(can_use_fresh_ocr(&document));
        assert!(!can_file(&document));
        document.status = "retry_pending".into();
        assert!(can_use_fresh_ocr(&document));
        assert!(!can_file(&document));
        document.correction_state = CorrectionState::Fallback;
        document.status = "ready_to_file".into();
        assert!(can_file(&document));
        document.status = "duplicate".into();
        assert!(can_file(&document));
    }

    #[test]
    fn document_window_launch_requests_are_explicit_and_require_saved_ids() {
        assert!(
            !StartupWindows::from_args(&["scanpilot".into()])
                .unwrap()
                .requested()
        );
        let requests = StartupWindows::from_args(&[
            "scanpilot".into(),
            "--open-summary".into(),
            "saved-one".into(),
            "--open-chat".into(),
            "saved-two".into(),
        ])
        .unwrap();
        assert_eq!(requests.summary.as_deref(), Some("saved-one"));
        assert_eq!(requests.chat.as_deref(), Some("saved-two"));
        assert!(StartupWindows::from_args(&["--open-summary".into()]).is_err());
        assert!(
            StartupWindows::from_args(&["--open-chat".into(), "--open-summary".into()]).is_err()
        );
    }

    #[test]
    fn summary_uses_saved_metadata_without_a_pdf() {
        let directory = tempfile::tempdir().unwrap();
        let missing = directory.path().join("missing.pdf");
        let mut document = Document::new(&missing, "fixture".into());
        document.metadata = Some(crate::model::Metadata {
            summary: "Gespeicherte Zusammenfassung\nZweite Zeile".into(),
            ..Default::default()
        });
        assert!(!missing.exists());
        assert_eq!(
            stored_summary(&document),
            "Gespeicherte Zusammenfassung\nZweite Zeile"
        );
        document.metadata = None;
        assert_eq!(
            stored_summary(&document),
            "Keine gespeicherte Zusammenfassung vorhanden."
        );
    }

    #[test]
    fn multiline_value_labels_copy_the_entire_exact_value_only() {
        let value = DocumentValue {
            kind: "address".into(),
            label: "Empfängeradresse".into(),
            value: "  Erika Muster\nMusterstraße 1\n12345 Berlin  ".into(),
            page: Some(2),
        };
        let (label, copied) = value_copy_entry(&value);
        assert!(label.starts_with("Empfängeradresse · Seite 2\n"));
        assert!(label.contains("Musterstraße 1\n12345 Berlin"));
        assert_eq!(copied, value.value);
        let url = DocumentValue {
            value: "https://example.test/a?b=c".into(),
            ..value
        };
        assert_eq!(value_copy_entry(&url).1, url.value);
    }

    #[test]
    fn chat_state_is_document_scoped_and_errors_preserve_input_and_history() {
        let first = document_window_id("chat", "first");
        assert_eq!(first, document_window_id("chat", "first"));
        assert_ne!(first, document_window_id("chat", "second"));
        assert_ne!(first, document_window_id("summary", "first"));
        let mut windows: HashMap<String, Arc<Mutex<ChatWindow>>> = HashMap::new();
        let window = windows.entry("first".into()).or_default().clone();
        windows.entry("second".into()).or_default();
        let question = "Was ist der Betrag?".to_owned();
        let mut state = window.lock().unwrap();
        state.input = question.clone();
        state.submitted = Some(question.clone());
        let messages = vec![ChatMessage {
            id: "message".into(),
            document_id: "first".into(),
            role: "user".into(),
            content: question.clone(),
            created_at: "2026-01-01".into(),
        }];
        state.updated(messages.clone(), true, None);
        assert_eq!(state.input, question);
        state.updated(messages, false, Some("Offline".into()));
        assert_eq!(state.input, question);
        assert_eq!(state.messages[0].content, question);
        state.updated(
            vec![],
            false,
            Some("Database temporarily unreadable".into()),
        );
        assert_eq!(state.messages[0].content, question);
        assert!(!state.busy);
        assert!(windows["second"].lock().unwrap().messages.is_empty());
        state.submitted = Some(question);
        let messages = state.messages.clone();
        state.updated(messages, false, None);
        assert!(state.input.is_empty());
    }

    #[test]
    fn diagnostic_capture_is_opt_in_and_requires_an_absolute_path() {
        assert!(
            screenshot_argument(&["scanpilot".into()])
                .unwrap()
                .is_none()
        );
        assert!(screenshot_argument(&["scanpilot".into(), "--screenshot-output".into()]).is_err());
        assert!(
            screenshot_argument(&[
                "scanpilot".into(),
                "--screenshot-output".into(),
                "relative.png".into()
            ])
            .is_err()
        );
        let directory = tempfile::tempdir().unwrap();
        let output = directory.path().join("rendered.png");
        let parsed = screenshot_argument(&[
            "scanpilot".into(),
            "--screenshot-output".into(),
            output.to_string_lossy().into(),
        ])
        .unwrap();
        assert_eq!(parsed.as_deref(), Some(output.as_path()));
        save_diagnostic_screenshot(
            &output,
            &egui::ColorImage::filled([3, 2], egui::Color32::RED),
        )
        .unwrap();
        let image = image::open(&output).unwrap().into_rgba8();
        assert_eq!(image.dimensions(), (3, 2));
        assert_eq!(image.get_pixel(0, 0).0, [255, 0, 0, 255]);
    }

    #[test]
    fn testing_a_draft_does_not_complete_setup_or_mutate_saved_settings() {
        let saved = Config::default();
        let mut draft = saved.clone();
        draft.ocr.dpi = 400;
        let validated = validated_test_config(&draft, None).unwrap();
        assert_eq!(validated.ocr.dpi, 400);
        assert!(!validated.general.setup_complete);
        assert_eq!(saved.ocr.dpi, 300);
        let raw = toml::to_string(&draft).unwrap();
        assert_eq!(
            validated_test_config(&saved, Some(&raw)).unwrap().ocr.dpi,
            400
        );
        assert!(validated_test_config(&draft, Some("invalid = [")).is_err());
    }

    #[test]
    fn cold_activation_overrides_start_minimized() {
        let mut config = Config::default();
        config.general.setup_complete = true;
        config.general.start_minimized = true;
        assert!(should_start_hidden(&config, true, false));
        assert!(!should_start_hidden(&config, true, true));
        assert!(!should_start_hidden(&config, false, false));
        config.general.setup_complete = false;
        assert!(!should_start_hidden(&config, true, false));
    }

    #[test]
    fn prompt_resets_match_engine_defaults() {
        assert_eq!(default_prompt(0), crate::llm::DEFAULT_CORRECTION_PROMPT);
        assert_eq!(default_prompt(1), crate::llm::DEFAULT_ANALYSIS_PROMPT);
        assert_eq!(default_prompt(2), crate::llm::DEFAULT_RANKING_PROMPT);
        assert_eq!(default_prompt(3), crate::llm::DEFAULT_CHAT_PROMPT);
    }

    #[test]
    fn filename_and_destination_selection_are_independent() {
        let destination = Destination {
            directory_id: "existing".into(),
            path: r"C:\SyntheticArchive\Insurance".into(),
            reason: "Synthetic fixture".into(),
            new_components: vec![],
        };
        let mut choice = Choice {
            name: "original.pdf".into(),
            destination: Some(destination),
            approve_new: false,
        };
        choice.name = "alternative.pdf".into();
        assert_eq!(
            choice.destination.as_ref().unwrap().directory_id,
            "existing"
        );
        choice.destination = None;
        assert_eq!(choice.name, "alternative.pdf");
    }
}

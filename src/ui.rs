//! Native, event-driven review interface. Filesystem mutations are owned by the engine.
use crate::ui_table::{
    Column as DocumentColumn, StatusIndicator, TablePreferences, creation_date, ocr_status,
    processing_status,
};
use crate::ui_text::{self, set_language, setting_description, tr};
use crate::{
    config::{Config, FolderProfile, LlmProvider, ModelSelection, TargetMode},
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
    time::{Duration, Instant},
};

fn configure_hint_text(ctx: &egui::Context) {
    ctx.all_styles_mut(|style| {
        let body = style.text_styles[&egui::TextStyle::Body].clone();
        style.text_styles.insert(egui::TextStyle::Small, body);
    });
}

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
            .with_decorations(false)
            .with_resizable(true)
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

#[derive(Clone)]
struct DeleteRequest {
    documents: Vec<Document>,
    history: bool,
}

#[derive(Default)]
struct FolderProfileEditor {
    profile: FolderProfile,
    is_new: bool,
    error: Option<String>,
    confirm_delete: bool,
    selected_person: Option<usize>,
    person_editor: Option<PersonEditor>,
    delete_person: Option<usize>,
}

struct PersonEditor {
    index: Option<usize>,
    person: crate::config::PersonRule,
    error: Option<String>,
}

impl FolderProfileEditor {
    fn persons_ui(&mut self, ui: &mut egui::Ui) {
        ui.heading(tr("Recipient rules (optional)"));
        ui.small(tr(
            "Rules apply only to documents addressed to the selected person.",
        ));
        ui.columns(2, |columns| {
            if columns[0].button(tr("Add new person…")).clicked() {
                self.person_editor = Some(PersonEditor {
                    index: None,
                    person: Default::default(),
                    error: None,
                });
            }
            egui::ScrollArea::vertical()
                .id_salt("persons-list")
                .max_height(160.0)
                .show(&mut columns[0], |ui| {
                    for (index, person) in self.profile.persons.iter().enumerate() {
                        if ui
                            .selectable_label(
                                self.selected_person == Some(index),
                                person.display_name(),
                            )
                            .clicked()
                        {
                            self.selected_person = Some(index);
                        }
                    }
                });
            if let Some(index) = self
                .selected_person
                .filter(|index| *index < self.profile.persons.len())
            {
                let person = &mut self.profile.persons[index];
                columns[1].label(tr("Special instructions for the LLM"));
                columns[1].add(
                    egui::TextEdit::multiline(&mut person.instructions)
                        .desired_width(f32::INFINITY)
                        .desired_rows(5),
                );
                columns[1].horizontal(|ui| {
                    if ui.button(tr("Edit person…")).clicked() {
                        self.person_editor = Some(PersonEditor {
                            index: Some(index),
                            person: person.clone(),
                            error: None,
                        });
                    }
                    if ui.button(tr("Delete person")).clicked() {
                        self.delete_person = Some(index);
                    }
                });
            } else {
                columns[1].label(tr("Select a person to edit their rules."));
            }
        });
    }

    fn person_dialogs(&mut self, ctx: &egui::Context) {
        if let Some(mut editor) = self.person_editor.take() {
            let mut save = false;
            let mut cancel = false;
            let modal = egui::Modal::new(egui::Id::new("person-editor")).show(ctx, |ui| {
                ui.set_width(320.0);
                ui.heading(tr(if editor.index.is_some() {
                    "Edit person…"
                } else {
                    "Add new person…"
                }));
                ui.label(tr("First name"));
                ui.text_edit_singleline(&mut editor.person.first_name);
                ui.label(tr("Last name"));
                ui.text_edit_singleline(&mut editor.person.last_name);
                if let Some(error) = &editor.error {
                    ui.colored_label(egui::Color32::LIGHT_RED, error);
                }
                ui.horizontal(|ui| {
                    save = ui.button(tr("Save")).clicked();
                    cancel = ui.button(tr("Cancel")).clicked();
                });
            });
            if save {
                editor.person.first_name = editor.person.first_name.trim().to_owned();
                editor.person.last_name = editor.person.last_name.trim().to_owned();
                if editor.person.validate().is_err() {
                    editor.error = Some(tr("Enter valid first and last names.").into());
                    self.person_editor = Some(editor);
                } else if let Some(index) = editor.index {
                    if let Some(person) = self.profile.persons.get_mut(index) {
                        // Editing identity must not overwrite independently edited instructions.
                        person.first_name = editor.person.first_name;
                        person.last_name = editor.person.last_name;
                    }
                } else {
                    self.profile.persons.push(editor.person);
                    self.selected_person = Some(self.profile.persons.len() - 1);
                }
            } else if !cancel && !modal.should_close() {
                self.person_editor = Some(editor);
            }
        } else if let Some(index) = self.delete_person {
            let mut delete = false;
            let mut cancel = false;
            let modal = egui::Modal::new(egui::Id::new("person-delete")).show(ctx, |ui| {
                ui.set_width(320.0);
                ui.heading(tr("Delete person?"));
                if let Some(person) = self.profile.persons.get(index) {
                    ui.label(person.display_name());
                }
                ui.label(tr("Delete this person and their special instructions?"));
                ui.horizontal(|ui| {
                    delete = ui.button(tr("Confirm deletion")).clicked();
                    cancel = ui.button(tr("Cancel")).clicked();
                });
            });
            if delete {
                if index < self.profile.persons.len() {
                    self.profile.persons.remove(index);
                    self.selected_person = if self.profile.persons.is_empty() {
                        None
                    } else {
                        Some(index.min(self.profile.persons.len() - 1))
                    };
                }
                self.delete_person = None;
            } else if cancel || modal.should_close() {
                self.delete_person = None;
            }
        }
    }
}

#[derive(PartialEq, Clone, Copy)]
enum View {
    Inbox,
    History,
    Operations,
    Test,
}

struct SummaryWindow {
    open: bool,
    title: String,
    text: String,
    detailed: String,
    busy: bool,
    error: Option<String>,
}

#[derive(Default)]
struct MetadataWindow {
    open: bool,
    title: String,
    text: String,
}

#[derive(Default)]
struct OcrRetryState {
    busy: bool,
    error: Option<String>,
}

impl MetadataWindow {
    fn update(&mut self, doc: &Document) -> bool {
        let title = document_window_title(doc);
        let text = doc
            .metadata
            .as_ref()
            .map(|metadata| serde_json::to_string_pretty(metadata).unwrap_or_default())
            .unwrap_or_default();
        let changed = self.title != title || self.text != text;
        self.title = title;
        self.text = text;
        changed
    }
}

#[derive(Default)]
struct ChatWindow {
    open: bool,
    title: String,
    info_open: bool,
    messages: Vec<ChatMessage>,
    input: String,
    submitted: Option<String>,
    busy: bool,
    loading: bool,
    status: String,
    started: Option<Instant>,
    error: Option<String>,
}

impl ChatWindow {
    fn loaded(&mut self, messages: Vec<ChatMessage>, error: Option<String>) {
        self.loading = false;
        // A late history read must never complete or replace a submitted request.
        if !self.busy {
            self.updated(messages, false, error);
        }
    }

    fn updated(&mut self, messages: Vec<ChatMessage>, busy: bool, error: Option<String>) {
        if error.is_none() || !messages.is_empty() || self.messages.is_empty() {
            self.messages = messages;
        }
        self.busy = busy;
        if !busy {
            self.started = None;
            self.status = if error.is_some() {
                "Operation failed"
            } else {
                "Ready for your question"
            }
            .into();
            if error.is_none() && self.submitted.as_ref() == Some(&self.input) {
                self.input.clear();
            }
            self.submitted = None;
        }
        self.error = error;
    }
}

type ChatWindows = Arc<Mutex<HashMap<String, Arc<Mutex<ChatWindow>>>>>;

const CHAT_RESEARCH_INFO: &str = "Ergänzende Erklärungen und Handlungsmöglichkeiten sind möglich. ChatGPT kann bei aktivierter Webrecherche öffentliche Quellen hinzuziehen; Ollama nutzt nur Allgemeinwissen ohne Aktualitätsprüfung.";
const CHAT_CONTEXT_INFO: &str = "Antworten verwenden gespeicherte OCR und Zusammenfassung, auch ohne PDF. Bei langen Dokumenten können relevante Auszüge statt des gesamten Texts verwendet werden.";
const CHAT_HISTORY_INFO: &str = "Der Verlauf wird gespeichert; Antworten können Fehler enthalten.";

fn chat_header(
    ui: &mut egui::Ui,
    state: &mut ChatWindow,
    research: &AtomicBool,
    sender: &mpsc::Sender<Command>,
    stopping: bool,
) {
    ui.horizontal_wrapped(|ui| {
        ui.heading(&state.title);
        if ui
            .small_button("ℹ")
            .on_hover_text(tr("Information"))
            .clicked()
        {
            state.info_open = true;
        }
    });
    ui.horizontal_wrapped(|ui| {
        let mut enabled = research.load(Ordering::Acquire);
        if ui
            .add_enabled(
                !stopping,
                egui::Checkbox::new(
                    &mut enabled,
                    tr("Web research for questions when appropriate"),
                ),
            )
            .changed()
        {
            match sender.send(Command::SetQuestionWebSearch(enabled)) {
                Ok(()) => {
                    research.store(enabled, Ordering::Release);
                    ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
                    ui.ctx().request_repaint();
                }
                Err(_) => state.error = Some("Hintergrundprozess ist nicht mehr verfügbar.".into()),
            }
        }
        ui.small_button("ℹ").on_hover_text(tr(CHAT_RESEARCH_INFO));
    });
    if state.info_open {
        let modal = egui::Modal::new(egui::Id::new("chat-information")).show(ui.ctx(), |ui| {
            ui.set_max_width(520.0);
            ui.heading(tr("Information"));
            ui.label(tr(CHAT_CONTEXT_INFO));
            ui.add_space(8.0);
            ui.label(tr(CHAT_HISTORY_INFO));
            if ui.button(tr("Close")).clicked() {
                state.info_open = false;
            }
        });
        if modal.should_close() {
            state.info_open = false;
        }
    }
}

/// Child viewports keep repainting while the root is occluded/minimized.
/// Apply their engine events independently of App::update so a completed answer
/// cannot sit in the root's unconsumed queue indefinitely.
fn apply_chat_event(windows: &ChatWindows, event: Event) -> Option<String> {
    let id = match &event {
        Event::ChatLoaded { id, .. }
        | Event::ChatStatus { id, .. }
        | Event::ChatUpdated { id, .. } => id.clone(),
        _ => return None,
    };
    let window = windows
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&id)
        .cloned();
    if let Some(window) = window {
        let mut state = window.lock().unwrap_or_else(|e| e.into_inner());
        match event {
            Event::ChatLoaded {
                messages, error, ..
            } => state.loaded(messages, error),
            Event::ChatStatus { status, .. } => state.status = status.into(),
            Event::ChatUpdated {
                messages,
                busy,
                error,
                ..
            } => state.updated(messages, busy, error),
            _ => unreachable!(),
        }
    }
    Some(id)
}

fn route_chat_events(
    engine: EngineHandle,
    windows: ChatWindows,
    ctx: egui::Context,
) -> EngineHandle {
    let (forward, receiver) = mpsc::channel();
    std::thread::Builder::new()
        .name("scanpilot-ui-events".into())
        .spawn(move || {
            for event in engine.receiver {
                match event {
                    event @ (Event::ChatLoaded { .. }
                    | Event::ChatStatus { .. }
                    | Event::ChatUpdated { .. }) => {
                        if let Some(id) = apply_chat_event(&windows, event) {
                            ctx.request_repaint_of(document_window_id("chat", &id));
                        }
                    }
                    other => {
                        let finished = matches!(other, Event::Finished);
                        if forward.send(other).is_err() {
                            break;
                        }
                        ctx.request_repaint_of(egui::ViewportId::ROOT);
                        if finished {
                            break;
                        }
                    }
                }
            }
        })
        .expect("Start UI event delivery");
    EngineHandle {
        sender: engine.sender,
        receiver,
    }
}

fn send_chat_question(
    state: &mut ChatWindow,
    sender: &mpsc::Sender<Command>,
    id: &str,
    stopping: bool,
) -> bool {
    if stopping || state.busy || state.input.trim().is_empty() {
        return false;
    }
    let question = state.input.clone();
    match sender.send(Command::AskQuestion {
        id: id.into(),
        question: question.clone(),
    }) {
        Ok(()) => {
            state.busy = true;
            state.started = Some(Instant::now());
            state.status = "Question submitted — preparing context…".into();
            state.error = None;
            state.submitted = Some(question);
        }
        Err(_) => state.error = Some("Hintergrundprozess ist nicht mehr verfügbar.".into()),
    }
    true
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
        .unwrap_or(tr("Keine gespeicherte Zusammenfassung vorhanden."))
        .to_owned()
}

const PROCESSING_WARNING_COLOR: egui::Color32 = egui::Color32::from_rgb(230, 170, 45);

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
        ui.colored_label(notice.color(), ui_text::status_text(&notice.text));
    }
}

fn can_use_fresh_ocr(doc: &Document) -> bool {
    !doc.pages.is_empty()
}

fn can_file(doc: &Document) -> bool {
    // Explicit filing does not depend on OCR. The engine validates the actual file.
    !matches!(doc.status.as_str(), "filed" | "deleted")
}

fn move_disabled_reason(
    doc: &Document,
    choice: &Choice,
    closing: bool,
    pending_operation: bool,
) -> Option<String> {
    let mut reasons = Vec::new();
    if closing {
        reasons.push(tr("The application is closing; no more files can be moved.").to_owned());
    }
    if !can_file(doc) {
        reasons.push(format!(
            "{}: {}.",
            tr("Document cannot be moved"),
            tr(&doc.status)
        ));
    }
    if pending_operation {
        reasons.push(tr("An interrupted file operation must be resolved first. Open OCR details and choose Retry.").to_owned());
    }
    match &choice.destination {
        None => reasons.push(tr("Choose a destination in the New path dropdown.").to_owned()),
        Some(destination) if !destination.new_components.is_empty() && !choice.approve_new => {
            reasons.push(format!(
                "{}\n{}",
                tr("Approve the new folder first: enable Create folder in the New path dropdown."),
                destination.new_components.join(" / ")
            ));
        }
        _ => {}
    }
    (!reasons.is_empty()).then(|| reasons.join("\n\n"))
}

fn in_inbox(doc: &Document, config: &Config) -> bool {
    let path = Path::new(&doc.path);
    if !path.is_file() || crate::index::is_reparse(path) {
        return false;
    }
    config.profile_for_path(path).is_some()
}

fn value_copy_entry(value: &DocumentValue) -> (String, &str) {
    let label = if value.label.is_empty() {
        &value.kind
    } else {
        &value.label
    };
    let page = value
        .page
        .map(|page| format!(" · {} {page}", tr("Page")))
        .unwrap_or_default();
    (
        format!("{}{page}\n{}", tr(label), value.value),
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

enum CodexUpdate {
    Connection(bool),
    SignedIn,
    Models(Vec<crate::codex::CodexModel>),
}

#[derive(Default)]
struct CodexSettings {
    checked: bool,
    connected: Option<bool>,
    models: Vec<crate::codex::CodexModel>,
    pending: Option<Receiver<std::result::Result<CodexUpdate, String>>>,
    cancelled: Arc<AtomicBool>,
    signing_in: bool,
}
impl Drop for CodexSettings {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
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
    history_selected: HashSet<String>,
    focused: Option<String>,
    choices: HashMap<String, Choice>,
    view: View,
    search: String,
    filter: String,
    paused: bool,
    directories: usize,
    status: String,
    errors: Vec<String>,
    models: Vec<String>,
    model_discovery: Option<Receiver<std::result::Result<Vec<String>, String>>>,
    codex_settings: CodexSettings,
    settings: bool,
    about: bool,
    raw_editor: bool,
    settings_category: usize,
    profile_editor: Option<FolderProfileEditor>,
    plan: Vec<Plan>,
    plan_filing: bool,
    dropped: Vec<PathBuf>,
    copy_import: bool,
    recycle_target: Option<Document>,
    recycle_acknowledged: bool,
    delete_request: Option<DeleteRequest>,
    test_result: Option<Document>,
    test_busy: bool,
    page: usize,
    zoom: f32,
    fit: usize,
    preview_key: Option<(PathBuf, usize, u32)>,
    preview_loaded: Option<(PathBuf, usize, u32)>,
    preview_target: Option<((PathBuf, usize, u32), Instant)>,
    preview_image: Option<egui::TextureHandle>,
    preview_pending: bool,
    preview_visible: bool,
    exit_requested: bool,
    exit_started: bool,
    first_frame: bool,
    activation_requested: bool,
    prompt_index: usize,
    prompt_text: String,
    prompt_loaded: bool,
    details_width: f32,
    preview_height: f32,
    tables: [TablePreferences; 2],
    column_drag: Option<(bool, DocumentColumn)>,
    screenshot_output: Option<PathBuf>,
    screenshot_frames: usize,
    screenshot_requested: bool,
    summary_windows: HashMap<String, Arc<Mutex<SummaryWindow>>>,
    metadata_windows: HashMap<String, Arc<Mutex<MetadataWindow>>>,
    chat_windows: ChatWindows,
    question_web_search: Arc<AtomicBool>,
    windows_stopping: Arc<AtomicBool>,
    startup_windows: StartupWindows,
    ocr_dialog: Option<Document>,
    ocr_retry_state: HashMap<String, OcrRetryState>,
    rename_dialog: Option<(String, String)>,
    _gui_activation: Option<crate::platform::GuiActivationGuard>,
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
        set_language(&config.general.language);
        configure_hint_text(&cc.egui_ctx);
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
            Ok(tray) => {
                tray.set_language(&config.general.language, false);
                Some(tray)
            }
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
        let chat_windows = ChatWindows::default();
        let engine = route_chat_events(engine, chat_windows.clone(), cc.egui_ctx.clone());
        Self {
            raw_config: toml::to_string_pretty(&config).unwrap_or_default(),
            draft: config.clone(),
            question_web_search: Arc::new(AtomicBool::new(config.codex.question_web_search)),
            config,
            app_dir,
            engine,
            _tray: tray,
            tray_events,
            documents: vec![],
            operations: vec![],
            selected: HashSet::new(),
            history_selected: HashSet::new(),
            focused: None,
            choices: HashMap::new(),
            view: View::Inbox,
            search: String::new(),
            filter: "All".into(),
            paused: false,
            directories: 0,
            status: "Connecting to worker…".into(),
            errors,
            models: vec![],
            model_discovery: None,
            codex_settings: CodexSettings::default(),
            settings,
            about: false,
            raw_editor: false,
            settings_category: 0,
            profile_editor: None,
            plan: vec![],
            plan_filing: false,
            dropped: vec![],
            copy_import: false,
            recycle_target: None,
            recycle_acknowledged: false,
            delete_request: None,
            test_result: None,
            test_busy: false,
            page: 0,
            zoom: 1.0,
            fit: 1,
            preview_key: None,
            preview_loaded: None,
            preview_target: None,
            preview_image: None,
            preview_pending: false,
            preview_visible: cc
                .storage
                .and_then(|s| s.get_string("preview_visible"))
                .is_none_or(|value| value != "false"),
            exit_requested: false,
            exit_started: false,
            first_frame: true,
            _gui_activation: Some(gui_activation),
            activation_requested: crate::platform::activation_from_args().is_some()
                || screenshot_output.is_some()
                || startup_windows.requested(),
            prompt_index: 0,
            prompt_text: String::new(),
            prompt_loaded: false,
            details_width: width("details_width", 440.0),
            preview_height: width("preview_height", 420.0).max(140.0),
            tables: [
                TablePreferences::load(cc.storage, false),
                TablePreferences::load(cc.storage, true),
            ],
            column_drag: None,
            screenshot_output,
            screenshot_frames: 0,
            screenshot_requested: false,
            summary_windows: HashMap::new(),
            metadata_windows: HashMap::new(),
            chat_windows,
            windows_stopping: Arc::new(AtomicBool::new(false)),
            startup_windows,
            ocr_dialog: None,
            ocr_retry_state: HashMap::new(),
            rename_dialog: None,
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
        let research = self.question_web_search.load(Ordering::Acquire);
        if research != self.config.codex.question_web_search {
            self.config.codex.question_web_search = research;
            self.draft.codex.question_web_search = research;
            for id in self
                .chat_windows
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .keys()
            {
                ctx.request_repaint_of(document_window_id("chat", id));
            }
            if let Ok(mut raw) = toml::from_str::<Config>(&self.raw_config) {
                raw.codex.question_web_search = research;
                self.raw_config = toml::to_string_pretty(&raw).unwrap_or_default();
            }
        }
        if let Some(result) = self
            .codex_settings
            .pending
            .as_ref()
            .and_then(|rx| rx.try_recv().ok())
        {
            self.codex_settings.pending = None;
            self.codex_settings.signing_in = false;
            match result {
                Ok(CodexUpdate::Connection(connected)) => {
                    self.codex_settings.connected = Some(connected);
                    self.codex_settings.models.clear();
                    if connected {
                        self.codex_action("models");
                    }
                }
                Ok(CodexUpdate::SignedIn) => {
                    self.codex_settings.connected = Some(true);
                    self.codex_settings.models.clear();
                    self.codex_action("models");
                }
                Ok(CodexUpdate::Models(models)) => {
                    self.codex_settings.connected = Some(true);
                    self.codex_settings.models = models;
                }
                Err(error) => self.errors.push(format!("ChatGPT/Codex: {error}")),
            }
        }
        if let Some(result) = self
            .model_discovery
            .as_ref()
            .and_then(|receiver| receiver.try_recv().ok())
        {
            self.model_discovery = None;
            match result {
                Ok(mut models) => {
                    models.extend(local_model_names(&self.draft.ollama.model_directory));
                    models.sort();
                    models.dedup();
                    self.status = format!("{} installed model(s)", models.len());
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
                    self.selected.retain(|id| {
                        self.documents
                            .iter()
                            .any(|d| &d.id == id && d.status != "filed")
                    });
                    self.history_selected
                        .retain(|id| self.documents.iter().any(|d| &d.id == id));
                    self.summary_windows
                        .retain(|id, _| self.documents.iter().any(|d| &d.id == id));
                    self.metadata_windows
                        .retain(|id, _| self.documents.iter().any(|d| &d.id == id));
                    for doc in &self.documents {
                        if let Some(window) = self.metadata_windows.get(&doc.id)
                            && window.lock().unwrap_or_else(|e| e.into_inner()).update(doc)
                        {
                            ctx.request_repaint_of(document_window_id("metadata", &doc.id));
                        }
                    }
                    self.chat_windows
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .retain(|id, _| self.documents.iter().any(|d| &d.id == id));
                    self.ocr_retry_state
                        .retain(|id, _| self.documents.iter().any(|d| &d.id == id));
                    if let Some(dialog) = &self.ocr_dialog {
                        self.ocr_dialog = self
                            .documents
                            .iter()
                            .find(|doc| doc.id == dialog.id)
                            .cloned()
                            .or_else(|| {
                                self.test_result
                                    .as_ref()
                                    .filter(|doc| doc.id == dialog.id)
                                    .cloned()
                            });
                    }
                    if self
                        .focused
                        .as_ref()
                        .is_some_and(|id| !self.documents.iter().any(|d| &d.id == id))
                    {
                        self.focused = None;
                        self.preview_key = None;
                        self.preview_image = None;
                    }
                    for doc in &self.documents {
                        if let Some(choice) = self.choices.get_mut(&doc.id) {
                            choice.name = Path::new(&doc.path)
                                .file_name()
                                .unwrap_or_default()
                                .to_string_lossy()
                                .into();
                            if choice.destination.is_none() {
                                choice.destination = doc.destinations.first().cloned();
                            }
                        }
                    }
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
                Event::SummaryUpdated { id, error } => {
                    if let Some(window) = self.summary_windows.get(&id) {
                        let mut window = window.lock().unwrap_or_else(|e| e.into_inner());
                        window.busy = false;
                        window.error = error;
                    }
                    ctx.request_repaint_of(document_window_id("summary", &id));
                }
                Event::OcrRetryFinished { id, error } => {
                    if let Some(error) = &error {
                        self.errors.push(error.clone());
                    }
                    self.ocr_retry_state
                        .insert(id, OcrRetryState { busy: false, error });
                }
                Event::TestResult(document) => {
                    self.test_busy = false;
                    self.preview_visible = true;
                    self.test_result = Some(document);
                    self.page = 0;
                    self.preview_key = None;
                    self.view = View::Test;
                }
                event @ (Event::ChatLoaded { .. }
                | Event::ChatStatus { .. }
                | Event::ChatUpdated { .. }) => {
                    if let Some(id) = apply_chat_event(&self.chat_windows, event) {
                        ctx.request_repaint_of(document_window_id("chat", &id));
                    }
                }
                Event::PreviewReady {
                    path,
                    page,
                    zoom,
                    image,
                } => {
                    let key = (path.clone(), page, (zoom * 10.0).round() as u32);
                    if self.preview_key.as_ref() == Some(&key) {
                        self.preview_pending = false;
                    }
                    let current_page = self
                        .current_document()
                        .is_some_and(|doc| Path::new(&doc.path) == path && self.page + 1 == page);
                    let improves_image = self.preview_loaded.as_ref().is_none_or(|loaded| {
                        loaded.0 != path || loaded.1 != page || loaded.2 <= key.2
                    }) || self.preview_image.is_none();
                    if self.preview_visible && current_page && improves_image {
                        let size = [image.width() as usize, image.height() as usize];
                        let pixels = egui::ColorImage::from_rgba_unmultiplied(size, image.as_raw());
                        self.preview_image = Some(ctx.load_texture(
                            "pdf-page",
                            pixels,
                            egui::TextureOptions::LINEAR,
                        ));
                        self.preview_loaded = Some(key);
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
                TrayCommand::OpenInbox => Self::open(self.config.primary_inbox()),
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
            self.codex_settings.cancelled.store(true, Ordering::Release);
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
        self.discover_models();
    }

    fn discover_models(&mut self) {
        if self.draft.provider == LlmProvider::Codex {
            self.codex_action("check");
            return;
        }
        if self.model_discovery.is_some() {
            return;
        }
        let mut config = self.draft.clone();
        config.ollama.timeout_seconds = config.ollama.timeout_seconds.min(10);
        config.ollama.retries = 0;
        self.models = local_model_names(&config.ollama.model_directory);
        let app_dir = self.app_dir.clone();
        let (sender, receiver) = mpsc::channel();
        self.model_discovery = Some(receiver);
        std::thread::spawn(move || {
            let result = discover_installed_models(&config, &app_dir);
            let _ = sender.send(result.map_err(|error| format!("{error:#}")));
        });
    }

    fn codex_action(&mut self, action: &'static str) {
        if self.codex_settings.pending.is_some() {
            return;
        }
        self.codex_settings.checked = true;
        self.codex_settings.cancelled = Arc::new(AtomicBool::new(false));
        self.codex_settings.signing_in = action == "login";
        let cancelled = self.codex_settings.cancelled.clone();
        let app_dir = self.app_dir.clone();
        let (sender, receiver) = mpsc::channel();
        self.codex_settings.pending = Some(receiver);
        std::thread::spawn(move || {
            let result = (|| -> Result<CodexUpdate> {
                match action {
                    "login" => {
                        crate::codex::login(&app_dir, &cancelled)?;
                        Ok(CodexUpdate::SignedIn)
                    }
                    "disconnect" => {
                        crate::codex::disconnect(&app_dir)?;
                        Ok(CodexUpdate::Connection(false))
                    }
                    "models" => Ok(CodexUpdate::Models(
                        crate::codex::Codex::new(&app_dir, 15)?.models()?,
                    )),
                    _ => Ok(CodexUpdate::Connection(crate::codex::connected(&app_dir)?)),
                }
            })();
            let _ = sender.send(result.map_err(|error| format!("{error:#}")));
        });
    }

    fn codex_fields(&mut self, ui: &mut egui::Ui) {
        if !self.codex_settings.checked && self.codex_settings.pending.is_none() {
            self.codex_action("check");
        }
        ui.colored_label(egui::Color32::YELLOW, tr("ChatGPT sends document text, directory candidates and optional page images to OpenAI. Usage counts against your ChatGPT plan."));
        ui.small(tr("Account actions apply immediately. Credentials are stored in Windows, not in portable configuration. No automatic cloud fallback."));
        let busy = self.codex_settings.pending.is_some();
        ui.horizontal_wrapped(|ui| {
            ui.label(tr(if self.codex_settings.connected == Some(true) {
                "Connected to ChatGPT"
            } else {
                "Not connected to ChatGPT"
            }));
            if ui
                .add_enabled(!busy, egui::Button::new(tr("Link OpenAI account…")))
                .clicked()
            {
                self.codex_action("login");
            }
            if ui
                .add_enabled(
                    !busy && self.codex_settings.connected == Some(true),
                    egui::Button::new(tr("Disconnect account")),
                )
                .clicked()
            {
                self.codex_action("disconnect");
            }
            if busy {
                ui.spinner();
            }
            if self.codex_settings.signing_in && ui.button(tr("Cancel sign-in")).clicked() {
                self.codex_settings.cancelled.store(true, Ordering::Release);
            }
        });
        if self.codex_settings.signing_in {
            ui.label(tr("Complete sign-in in your browser. Waiting for OpenAI…"));
        }
        if ui
            .add_enabled(!busy, egui::Button::new(tr("Reload ChatGPT models")))
            .clicked()
        {
            self.codex_action("check");
        }
        ui.small(tr("Blank task models use the analysis model; reasoning is configured separately for each task."));
        let fallback = self.draft.codex.analysis.model.clone();
        for (label, selection) in [
            ("Analysis model", &mut self.draft.codex.analysis),
            (
                "Correction model (blank = analysis)",
                &mut self.draft.codex.correction,
            ),
            ("Summary model", &mut self.draft.codex.summary),
            ("Question model", &mut self.draft.codex.question),
        ] {
            codex_model_selector(ui, label, selection, &fallback, &self.codex_settings.models);
        }
        if ui.checkbox(
            &mut self.draft.codex.question_web_search,
            tr("Web research for questions when appropriate"),
        ).on_hover_text(tr("ChatGPT may search public topics via OpenAI. Search terms are sent to the search service. Other document tasks do not use web search.")).changed() {
            let enabled = self.draft.codex.question_web_search;
            if self.engine.sender.send(Command::SetQuestionWebSearch(enabled)).is_ok() {
                self.question_web_search.store(enabled, Ordering::Release);
                self.config.codex.question_web_search = enabled;
                if let Ok(mut raw) = toml::from_str::<Config>(&self.raw_config) {
                    raw.codex.question_web_search = enabled;
                    self.raw_config = toml::to_string_pretty(&raw).unwrap_or_default();
                }
                ui.ctx().request_repaint();
                for id in self.chat_windows.lock().unwrap_or_else(|e| e.into_inner()).keys() {
                    ui.ctx().request_repaint_of(document_window_id("chat", id));
                }
            } else {
                self.errors.push("Hintergrundprozess ist nicht mehr verfügbar.".into());
            }
        }
        ui.small(tr("Codex does not provide embeddings. Directory retrieval uses local lexical matching; saved Ollama embedding settings are retained."));
        ui.horizontal(|ui| {
            ui.label(tr("Request timeout (seconds)"));
            ui.add(egui::DragValue::new(&mut self.draft.codex.timeout_seconds).range(1..=86400));
        });
        ui.horizontal(|ui| {
            ui.label(tr("Model context tokens"));
            ui.add(
                egui::DragValue::new(&mut self.draft.codex.context_tokens).range(2048..=1_048_576),
            );
        });
        ui.horizontal(|ui| {
            ui.label(tr("Output validation retries"));
            ui.add(egui::DragValue::new(&mut self.draft.codex.retries).range(0..=8));
        });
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

    fn display_path(&self, path: &str) -> String {
        let mut roots = self.config.archive.roots.clone();
        roots.extend(
            self.config
                .profiles()
                .into_iter()
                .map(|p| p.inbox.path)
                .filter(|p| !p.as_os_str().is_empty()),
        );
        relative_path(path, &roots)
    }

    fn choice(&mut self, doc: &Document) -> &mut Choice {
        self.choices
            .entry(doc.id.clone())
            .or_insert_with(|| Choice {
                name: Path::new(&doc.path)
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into(),
                destination: doc.destinations.first().cloned(),
                approve_new: false,
            })
    }

    fn open_preview(&mut self, doc: &Document) {
        if self.focused.as_ref() != Some(&doc.id) {
            self.page = 0;
            self.preview_key = None;
            self.preview_target = None;
            self.preview_image = None;
            self.preview_loaded = None;
        }
        self.focused = Some(doc.id.clone());
        self.preview_visible = true;
    }

    fn close_preview(&mut self) {
        self.preview_visible = false;
        self.preview_key = None;
        self.preview_target = None;
        self.preview_image = None;
        self.preview_loaded = None;
        self.preview_pending = false;
    }

    fn filename_cell(&mut self, ui: &mut egui::Ui, doc: &Document, name: &str) {
        if ui
            .add(egui::Button::selectable(self.focused.as_ref() == Some(&doc.id), name).truncate())
            .on_hover_text(name)
            .clicked()
        {
            self.open_preview(doc);
        }
    }

    fn toolbar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("toolbar")
            .frame(
                egui::Frame::new()
                    .fill(ctx.style().visuals.panel_fill)
                    .inner_margin(egui::Margin {
                        left: 8,
                        right: 3,
                        top: 3,
                        bottom: 3,
                    }),
            )
            .show(ctx, |ui| {
                crate::ui_chrome::title_spacing(ui);
                ui.horizontal(|ui| {
                    ui.menu_button(crate::ui_chrome::title_text("ScanPilot").strong(), |ui| {
                        if ui.button(tr("Settings")).clicked() {
                            self.begin_settings();
                            ui.close();
                        }
                        if ui.button(tr("Open inbox folder")).clicked() {
                            Self::open(self.config.primary_inbox());
                            ui.close();
                        }
                        if ui.button(tr("Refresh index")).clicked() {
                            self.send(Command::Refresh);
                            ui.close();
                        }
                        if ui.button(tr("Operation history")).clicked() {
                            self.view = View::Operations;
                            ui.close();
                        }
                        if ui.button(tr("About")).clicked() {
                            self.about = true;
                            ui.close();
                        }
                        ui.separator();
                        if ui.button(tr("Exit")).clicked() {
                            self.request_exit();
                            ui.close();
                        }
                    });
                    ui.selectable_value(
                        &mut self.view,
                        View::Inbox,
                        crate::ui_chrome::title_text(tr("Inbox")),
                    );
                    ui.selectable_value(
                        &mut self.view,
                        View::History,
                        crate::ui_chrome::title_text(tr("Archive")),
                    );
                    ui.selectable_value(
                        &mut self.view,
                        View::Test,
                        crate::ui_chrome::title_text(tr("Test mode")),
                    );
                    if crate::ui_chrome::button(
                        ui,
                        crate::ui_chrome::Icon::Pause(self.paused),
                        tr(if self.paused {
                            "Monitoring paused — click to resume"
                        } else {
                            "Monitoring active — click to pause"
                        }),
                    )
                    .clicked()
                    {
                        self.send(Command::Pause(!self.paused));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        crate::ui_chrome::window_controls(ui, ctx);
                        let drag = ui.allocate_response(
                            egui::vec2(
                                ui.available_width().max(0.0),
                                crate::ui_chrome::CONTROL_HEIGHT,
                            ),
                            egui::Sense::click_and_drag(),
                        );
                        if drag.is_pointer_button_down_on()
                            && ui.input(|i| i.pointer.primary_pressed())
                        {
                            ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                        }
                        if drag.double_clicked() {
                            let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
                            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
                        }
                    });
                });
            });
        egui::TopBottomPanel::bottom("status").show(ctx, |ui| {
            ui.horizontal_wrapped(|ui| {
                let ready = self
                    .documents
                    .iter()
                    .filter(|d| d.status == "ready_to_file")
                    .count();
                ui.label(tr(if !self.config.general.setup_complete {
                    "Setup required — monitoring disabled"
                } else if self.paused {
                    "Monitoring paused"
                } else {
                    "Monitoring active"
                }));
                ui.separator();
                ui.label(format!(
                    "{} {} · {ready} {} · {} {}",
                    self.documents.len(),
                    tr("documents"),
                    tr("ready"),
                    self.directories,
                    tr("directories")
                ));
                ui.separator();
                ui.label(ui_text::status_text(&self.status));
            });
            if let Some(error) = self.errors.last().cloned() {
                ui.horizontal_wrapped(|ui| {
                    ui.colored_label(egui::Color32::LIGHT_RED, tr("Operation failed"));
                    if ui.small_button(tr("Dismiss")).clicked() {
                        self.errors.pop();
                    }
                });
                ui.collapsing(tr("Technical details (original)"), |ui| {
                    readonly_text(ui, &error);
                });
            }
        });
    }

    fn open_metadata(&mut self, ctx: &egui::Context, doc: &Document) {
        if self.exit_started {
            return;
        }
        let window = self.metadata_windows.entry(doc.id.clone()).or_default();
        let mut state = window.lock().unwrap_or_else(|error| error.into_inner());
        state.update(doc);
        state.open = true;
        drop(state);
        ctx.send_viewport_cmd_to(
            document_window_id("metadata", &doc.id),
            egui::ViewportCommand::Focus,
        );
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
                    detailed: doc
                        .metadata
                        .as_ref()
                        .map(|m| m.detailed_summary.clone())
                        .unwrap_or_default(),
                    busy: false,
                    error: None,
                }))
            });
        let mut window = window.lock().unwrap_or_else(|error| error.into_inner());
        window.open = true;
        window.title = document_window_title(doc);
        window.text = stored_summary(doc);
        window.detailed = doc
            .metadata
            .as_ref()
            .map(|m| m.detailed_summary.clone())
            .unwrap_or_default();
        let missing = window.detailed.is_empty() && !doc.pages.is_empty() && !window.busy;
        if missing {
            window.busy = true;
            window.error = None;
        }
        drop(window);
        if missing {
            let result = if self.exit_started {
                Err("Application is closing")
            } else {
                self.engine
                    .sender
                    .send(Command::GenerateSummary(doc.id.clone()))
                    .map_err(|_| "Background worker is no longer available.")
            };
            if let Err(error) = result
                && let Some(window) = self.summary_windows.get(&doc.id)
            {
                let mut window = window.lock().unwrap_or_else(|e| e.into_inner());
                window.busy = false;
                window.error = Some(error.into());
            }
        }
        ctx.send_viewport_cmd_to(
            document_window_id("summary", &doc.id),
            egui::ViewportCommand::Focus,
        );
    }

    fn open_chat(&mut self, ctx: &egui::Context, doc: &Document) {
        if self.exit_started {
            return;
        }
        let window = self
            .chat_windows
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(doc.id.clone())
            .or_default()
            .clone();
        let mut state = window.lock().unwrap_or_else(|error| error.into_inner());
        if !state.open {
            state.open = true;
            state.title = self
                .choices
                .get(&doc.id)
                .map(|choice| choice.name.clone())
                .unwrap_or_else(|| {
                    Path::new(&doc.path)
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned()
                });
            state.loading = true;
            state.error = None;
            if self
                .engine
                .sender
                .send(Command::LoadChat(doc.id.clone()))
                .is_err()
            {
                state.loading = false;
                state.error = Some("Hintergrundprozess ist nicht mehr verfügbar.".into());
            }
        }
        ctx.send_viewport_cmd_to(
            document_window_id("chat", &doc.id),
            egui::ViewportCommand::Focus,
        );
    }

    fn document_menu(&mut self, ui: &mut egui::Ui, doc: &Document) {
        if ui.button(tr("Zusammenfassung anzeigen")).clicked() {
            self.open_summary(ui.ctx(), doc);
            ui.close();
        }
        if ui
            .add_enabled(!self.exit_started, egui::Button::new(tr("Fragen stellen")))
            .clicked()
        {
            self.open_chat(ui.ctx(), doc);
            ui.close();
        }
        ui.menu_button(tr("Werte kopieren"), |ui| {
            ui.set_max_width(460.0);
            if doc.values.is_empty() {
                ui.add_enabled(
                    false,
                    egui::Label::new(tr("Keine gespeicherten Werte vorhanden")),
                );
            } else {
                if doc.values.len() >= 1000 {
                    ui.small(tr(
                        "Ressourcengrenze: maximal 1000 gespeicherte Werte je Dokument.",
                    ));
                }
                for (kind, title) in [
                    ("url", "URLs"),
                    ("email", "Email"),
                    ("phone", "Phone numbers"),
                    ("address", "Addresses"),
                    ("code", "Codes"),
                ] {
                    if !doc
                        .values
                        .iter()
                        .any(|v| v.kind == kind && !v.value.trim().is_empty())
                    {
                        continue;
                    }
                    ui.menu_button(tr(title), |ui| {
                        let values: Vec<_> = doc
                            .values
                            .iter()
                            .filter(|v| v.kind == kind && !v.value.trim().is_empty())
                            .collect();
                        egui::ScrollArea::vertical()
                            .max_height(400.0)
                            .show(ui, |ui| {
                                for (index, value) in values.iter().enumerate() {
                                    ui.push_id(index, |ui| {
                                        let (label, text) = value_copy_entry(value);
                                        if ui.add(egui::Button::new(label).wrap()).clicked() {
                                            ui.ctx().copy_text(text.to_owned());
                                            ui.close();
                                        }
                                    });
                                }
                            });
                    });
                }
            }
        });
        ui.separator();
        if ui.button(tr("Open PDF")).clicked() {
            Self::open(&doc.path);
            ui.close();
        }
        if ui.button(tr("Open containing folder")).clicked() {
            if let Some(parent) = Path::new(&doc.path).parent() {
                Self::open(parent);
            }
            ui.close();
        }
        if self.view != View::History && ui.button(tr("Custom filename…")).clicked() {
            self.rename_dialog = Some((doc.id.clone(), self.choice(doc).name.clone()));
            ui.close();
        }
        if let Some(destination) = self.choice(doc).destination.clone()
            && ui.button(tr("Open destination")).clicked()
        {
            Self::open(&destination.path);
            ui.close();
        }
        if ui.button(tr("Show OCR details")).clicked() {
            self.ocr_dialog = Some(doc.clone());
            ui.close();
        }
        if ui.button(tr("Structured metadata")).clicked() {
            self.open_metadata(ui.ctx(), doc);
            ui.close();
        }
        if self.view == View::History || self.view == View::Inbox {
            ui.separator();
            let history = self.view == View::History;
            if ui
                .button(tr(if history {
                    "Remove history entry…"
                } else {
                    "Delete file…"
                }))
                .clicked()
            {
                self.delete_request = Some(DeleteRequest {
                    documents: vec![doc.clone()],
                    history,
                });
                ui.close();
            }
        }
        if self.view == View::History {
            return;
        }
        if ui.button(tr("Retry")).clicked() {
            self.send(Command::Retry(doc.id.clone()));
            ui.close();
        }
        if ui.button(tr("Retry OCR correction")).clicked() {
            self.send(Command::Reanalyze(doc.id.clone()));
            ui.close();
        }
        if ui
            .add_enabled(
                can_use_fresh_ocr(doc),
                egui::Button::new(tr("Continue with fresh OCR")),
            )
            .clicked()
        {
            self.send(Command::UseFreshOcr(doc.id.clone()));
            ui.close();
        }
        if !doc.duplicate_paths.is_empty() {
            ui.menu_button(tr("Duplicate matches"), |ui| {
                for path in &doc.duplicate_paths {
                    ui.menu_button(relative_path(path, &self.config.archive.roots), |ui| {
                        if ui.button(tr("Open match")).clicked() {
                            Self::open(path);
                            ui.close();
                        }
                        if ui.button(tr("Compare externally")).clicked() {
                            Self::open(&doc.path);
                            Self::open(path);
                            ui.close();
                        }
                    });
                }
                if doc.status == "duplicate"
                    && ui.button(tr("Move duplicate to Recycle Bin…")).clicked()
                {
                    self.recycle_target = Some(doc.clone());
                    self.recycle_acknowledged = false;
                    ui.close();
                }
            });
        }
    }

    fn document_actions(&mut self, ui: &mut egui::Ui, doc: &Document) {
        ui.horizontal_wrapped(|ui| {
            if ui.button(tr("Zusammenfassung anzeigen")).clicked() {
                self.open_summary(ui.ctx(), doc);
            }
            if ui
                .add_enabled(!self.exit_started, egui::Button::new(tr("Fragen stellen")))
                .clicked()
            {
                self.open_chat(ui.ctx(), doc);
            }
        });
    }

    fn document_windows(&self, ctx: &egui::Context) {
        let language = self.config.general.language.clone();
        for (id, shared) in &self.metadata_windows {
            let state = shared.lock().unwrap_or_else(|error| error.into_inner());
            if !state.open {
                continue;
            }
            let title = format!("{} – {}", tr("Structured metadata"), state.title);
            drop(state);
            let shared = shared.clone();
            let language = language.clone();
            ctx.show_viewport_deferred(
                document_window_id("metadata", id),
                egui::ViewportBuilder::default()
                    .with_title(title)
                    .with_inner_size([760.0, 620.0])
                    .with_min_inner_size([360.0, 240.0]),
                move |ctx, _| {
                    set_language(&language);
                    let mut state = shared.lock().unwrap_or_else(|error| error.into_inner());
                    if ctx.input(|input| input.viewport().close_requested()) {
                        state.open = false;
                        ctx.request_repaint_of(egui::ViewportId::ROOT);
                        return;
                    }
                    metadata_window_contents(ctx, &state);
                },
            );
        }
        for (id, shared) in &self.summary_windows {
            if let Some(doc) = self.documents.iter().find(|doc| &doc.id == id) {
                let mut state = shared.lock().unwrap_or_else(|e| e.into_inner());
                state.detailed = doc
                    .metadata
                    .as_ref()
                    .map(|m| m.detailed_summary.clone())
                    .unwrap_or_default();
            }
            let state = shared.lock().unwrap_or_else(|error| error.into_inner());
            if !state.open {
                continue;
            }
            let title = format!("{} – {}", tr("Zusammenfassungen"), state.title);
            drop(state);
            let shared = shared.clone();
            let language = language.clone();
            ctx.show_viewport_deferred(
                document_window_id("summary", id),
                egui::ViewportBuilder::default()
                    .with_title(title)
                    .with_inner_size([720.0, 560.0]),
                move |ctx, _| {
                    set_language(&language);
                    let mut state = shared.lock().unwrap_or_else(|error| error.into_inner());
                    if ctx.input(|input| input.viewport().close_requested()) {
                        state.open = false;
                        ctx.request_repaint_of(egui::ViewportId::ROOT);
                        return;
                    }
                    egui::CentralPanel::default().show(ctx, |ui| {
                        ui.heading(&state.title);
                        egui::ScrollArea::vertical().show(ui, |ui| {
                            summary_area(ui, tr("Short summary"), &state.text);
                            if let Some(error) = &state.error {
                                ui.colored_label(
                                    egui::Color32::LIGHT_RED,
                                    tr("Summary generation failed"),
                                );
                                ui.collapsing(tr("Technical details (original)"), |ui| {
                                    readonly_text(ui, error);
                                });
                            }
                            let text = if !state.detailed.is_empty() {
                                state.detailed.as_str()
                            } else if state.busy {
                                tr("Detailed summary is being generated…")
                            } else {
                                tr("No saved summary available.")
                            };
                            summary_area(ui, tr("Detailed summary"), text);
                        });
                    });
                },
            );
        }
        let chat_windows = self
            .chat_windows
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        for (id, shared) in &chat_windows {
            let language = language.clone();
            let mut state = shared.lock().unwrap_or_else(|error| error.into_inner());
            if let Some(doc) = self.documents.iter().find(|doc| &doc.id == id) {
                state.title = self
                    .choices
                    .get(id)
                    .map(|choice| choice.name.clone())
                    .unwrap_or_else(|| {
                        Path::new(&doc.path)
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into_owned()
                    });
            }
            if !state.open {
                continue;
            }
            let title = format!("{} – {}", tr("Fragen stellen"), state.title);
            drop(state);
            let shared = shared.clone();
            let id = id.clone();
            let sender = self.engine.sender.clone();
            let stopping = self.windows_stopping.clone();
            let research = self.question_web_search.clone();
            ctx.show_viewport_deferred(
                document_window_id("chat", &id),
                egui::ViewportBuilder::default()
                    .with_title(title)
                    .with_inner_size([760.0, 680.0]),
                move |ctx, _| {
                    set_language(&language);
                    let mut state = shared.lock().unwrap_or_else(|error| error.into_inner());
                    if ctx.input(|input| input.viewport().close_requested()) {
                        state.open = false;
                        ctx.request_repaint_of(egui::ViewportId::ROOT);
                        return;
                    }
                    let stopping = stopping.load(Ordering::Acquire);
                    egui::TopBottomPanel::bottom("chat-status").show(ctx, |ui| {
                        ui.horizontal(|ui| {
                            if state.busy || state.loading {
                                ui.spinner();
                                ctx.request_repaint_after(Duration::from_millis(100));
                            }
                            let status = if stopping {
                                "Anwendung wird beendet – keine weiteren Fragen möglich."
                            } else if state.busy {
                                state.status.as_str()
                            } else if state.loading {
                                "Loading saved conversation — you can already send a question"
                            } else if state.error.is_some() {
                                "Operation failed"
                            } else {
                                "Ready for your question"
                            };
                            ui.label(tr(status));
                            if let Some(started) = state.started {
                                ui.label(format!("{} s", started.elapsed().as_secs()));
                            }
                        });
                    });
                    egui::TopBottomPanel::bottom("chat-input").show(ctx, |ui| {
                        if let Some(error) = &state.error {
                            ui.colored_label(egui::Color32::LIGHT_RED, tr("Operation failed"));
                            ui.collapsing(tr("Technical details (original)"), |ui| {
                                readonly_text(ui, error);
                            });
                        }
                        ui.add(
                            egui::TextEdit::multiline(&mut state.input)
                                .hint_text(tr("Frage, Erklärung oder Handlungsmöglichkeiten…"))
                                .desired_rows(3)
                                .desired_width(f32::INFINITY),
                        );
                        ui.small(tr("Strg+Enter sendet die Frage"));
                        let can_send = !stopping && !state.busy && !state.input.trim().is_empty();
                        let shortcut = ui.input_mut(|input| {
                            let modifiers = input.modifiers;
                            modifiers.ctrl && input.consume_key(modifiers, egui::Key::Enter)
                        });
                        let clicked = ui
                            .add_enabled(can_send, egui::Button::new(tr("Senden")))
                            .clicked();
                        if can_send && (clicked || shortcut) {
                            send_chat_question(&mut state, &sender, &id, stopping);
                            ctx.request_repaint_of(egui::ViewportId::ROOT);
                        }
                        if stopping {
                            ui.label(tr(
                                "Anwendung wird beendet – keine weiteren Fragen möglich.",
                            ));
                        }
                    });
                    egui::CentralPanel::default().show(ctx, |ui| {
                        chat_header(ui, &mut state, &research, &sender, stopping);
                        ui.separator();
                        egui::ScrollArea::vertical()
                            .stick_to_bottom(true)
                            .show(ui, |ui| {
                                for message in &state.messages {
                                    ui.push_id(&message.id, |ui| {
                                        ui.strong(tr(if message.role == "user" {
                                            "Sie"
                                        } else {
                                            "Assistent"
                                        }));
                                        if message.role == "assistant" {
                                            chat_answer_text(ui, &message.content);
                                        } else {
                                            readonly_text(ui, &message.content);
                                        }
                                        if ui.small_button(tr("Kopieren")).clicked() {
                                            ctx.copy_text(message.content.clone());
                                        }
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
        ui.heading(tr("Document inbox"));
        ui.add(
            egui::TextEdit::singleline(&mut self.search)
                .hint_text(tr("Search name, path, metadata…"))
                .desired_width(f32::INFINITY),
        );
        ui.horizontal_wrapped(|ui| {
            egui::ComboBox::from_id_salt("status-filter")
                .selected_text(tr(&self.filter))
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
                        ui.selectable_value(&mut self.filter, status.into(), tr(status));
                    }
                });
            if ui
                .add_enabled(
                    !self.selected.is_empty(),
                    egui::Button::new(tr("Batch file…")),
                )
                .clicked()
            {
                self.prepare_plan(true);
            }
            if ui.button(tr("Move all…")).clicked() {
                self.prepare_move_all();
            }
            self.delete_selected_button(ui, false);
        });
        let needle = self.search.to_lowercase();
        let mut docs: Vec<_> = self
            .documents
            .iter()
            .filter(|doc| {
                in_inbox(doc, &self.config)
                    && (self.filter == "All" || doc.status == self.filter)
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
        self.sort_documents(&mut docs, false);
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
        ui.separator();
        self.document_table(ui, docs, false);
    }

    fn sort_documents(&mut self, docs: &mut [Document], history: bool) {
        let preferences = self.tables[usize::from(history)].clone();
        let key = |this: &mut Self, doc: &Document| -> String {
            match preferences.sort {
                DocumentColumn::Original => doc.original_name.clone(),
                DocumentColumn::Filename if history => Path::new(&doc.path)
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into(),
                DocumentColumn::Filename => this.choice(doc).name.clone(),
                DocumentColumn::Path if history => this.display_path(
                    &Path::new(&doc.path)
                        .parent()
                        .unwrap_or(Path::new(""))
                        .to_string_lossy(),
                ),
                DocumentColumn::Path => this
                    .choice(doc)
                    .destination
                    .clone()
                    .as_ref()
                    .map(|d| destination_label(d, &this.config.archive.roots))
                    .unwrap_or_default(),
                DocumentColumn::Ocr => tr(ocr_status(doc)).into(),
                DocumentColumn::Status => tr(processing_status(doc).label).into(),
                DocumentColumn::Move => {
                    let pending = this.operations.iter().any(|op| {
                        op.document_id == doc.id
                            && !["completed", "undone", "aborted"].contains(&op.status.as_str())
                    });
                    let exiting = this.exit_started;
                    let choice = this.choice(doc);
                    format!(
                        "{} {}",
                        move_disabled_reason(doc, choice, exiting, pending).is_none(),
                        doc.status
                    )
                }
                DocumentColumn::Created => String::new(),
            }
            .to_lowercase()
        };
        let keys: HashMap<_, _> = docs.iter().map(|d| (d.id.clone(), key(self, d))).collect();
        docs.sort_by(|a, b| {
            let order = if preferences.sort == DocumentColumn::Created {
                a.created_at.cmp(&b.created_at)
            } else {
                keys[&a.id].cmp(&keys[&b.id])
            };
            let order = if preferences.descending {
                order.reverse()
            } else {
                order
            };
            order.then_with(|| a.id.cmp(&b.id))
        });
    }

    fn document_table(&mut self, ui: &mut egui::Ui, docs: Vec<Document>, history: bool) {
        use egui_extras::{Column, TableBuilder};
        let table_index = usize::from(history);
        let preferences = self.tables[table_index].clone();
        let empty_painter = ui.painter().clone();
        let count = preferences.order.len();
        let total: f32 = preferences.weights.iter().sum();
        let mut reorder = None;
        let selection_width = 28.0;
        let available = (ui.available_width()
            - selection_width
            - ui.spacing().item_spacing.x * count as f32
            - ui.spacing().scroll.bar_width
            - 4.0)
            .max(1.0);
        let mut table = TableBuilder::new(ui)
            .id_salt(if history {
                "history-table"
            } else {
                "inbox-table"
            })
            .striped(true)
            .resizable(false)
            .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
            .column(Column::exact(selection_width).clip(true));
        for weight in &preferences.weights {
            table = table.column(Column::exact(available * weight / total).clip(true));
        }
        table
            .header(36.0, |mut row| {
                row.col(|ui| {
                    paint_table_header(ui);
                    let selected = if history {
                        &mut self.history_selected
                    } else {
                        &mut self.selected
                    };
                    let selected_count =
                        docs.iter().filter(|doc| selected.contains(&doc.id)).count();
                    let mut all = !docs.is_empty() && selected_count == docs.len();
                    let mixed = selected_count > 0 && !all;
                    if ui
                        .add_enabled(
                            !docs.is_empty(),
                            egui::Checkbox::without_text(&mut all).indeterminate(mixed),
                        )
                        .on_hover_text(tr("Select or clear all visible rows"))
                        .changed()
                    {
                        for doc in &docs {
                            if all {
                                selected.insert(doc.id.clone());
                            } else {
                                selected.remove(&doc.id);
                            }
                        }
                    }
                });
                for (index, column) in preferences.order.iter().copied().enumerate() {
                    row.col(|ui| {
                        paint_table_header(ui);
                        let rect = ui.max_rect();
                        let header = egui::Rect::from_min_max(
                            rect.min,
                            rect.right_bottom() - egui::vec2(7.0, 0.0),
                        );
                        ui.set_max_width((header.width() - 13.0).max(0.0));
                        ui.add(
                            egui::Label::new(egui::RichText::new(tr(column.title())).strong())
                                .truncate(),
                        );
                        if column == preferences.sort {
                            let center = egui::pos2(header.right() - 6.0, header.center().y);
                            let sign = if preferences.descending { -1.0 } else { 1.0 };
                            ui.painter().add(egui::Shape::convex_polygon(
                                vec![
                                    center + egui::vec2(-3.5, sign * 2.5),
                                    center + egui::vec2(3.5, sign * 2.5),
                                    center + egui::vec2(0.0, sign * -2.5),
                                ],
                                ui.visuals().strong_text_color(),
                                egui::Stroke::NONE,
                            ));
                        }
                        let response = ui
                            .interact(
                                header,
                                ui.id().with(("header", column.title())),
                                egui::Sense::click_and_drag(),
                            )
                            .on_hover_cursor(egui::CursorIcon::Grab)
                            .on_hover_text(tr("Click to sort; drag to reorder columns"));
                        response.widget_info(|| {
                            egui::WidgetInfo::labeled(
                                egui::WidgetType::Button,
                                true,
                                tr(column.title()),
                            )
                        });
                        if response.clicked() {
                            self.tables[table_index].toggle_sort(column);
                        }
                        if response.drag_started() {
                            self.column_drag = Some((history, column));
                        }
                        if let Some((origin, dragged)) = self.column_drag
                            && origin == history
                        {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                            if ui.input(|i| {
                                i.pointer.interact_pos().is_some_and(|p| header.contains(p))
                            }) {
                                ui.painter().vline(
                                    header.left(),
                                    header.y_range(),
                                    egui::Stroke::new(3.0_f32, ui.visuals().selection.stroke.color),
                                );
                                if ui.input(|i| i.pointer.any_released()) {
                                    reorder = Some((dragged, column));
                                }
                            }
                        }
                        let handle = egui::Rect::from_center_size(
                            egui::pos2(rect.right(), rect.center().y),
                            egui::vec2(8.0, rect.height()),
                        );
                        let response = ui.interact(
                            handle,
                            ui.id().with(("resize", index)),
                            egui::Sense::drag(),
                        );
                        response
                            .clone()
                            .on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
                        if response.dragged() {
                            let delta = ui.input(|i| i.pointer.delta().x);
                            resize_columns(
                                &mut self.tables[table_index].weights,
                                index,
                                delta / available * total,
                            );
                        }
                    });
                }
            })
            .body(|mut body| {
                if docs.is_empty() {
                    body.row(34.0, |mut row| {
                        row.col(|_| {});
                        row.col(|ui| {
                            empty_painter.text(
                                ui.max_rect().left_center(),
                                egui::Align2::LEFT_CENTER,
                                tr(if history {
                                    "No archive entries."
                                } else {
                                    "No documents in the inbox."
                                }),
                                egui::FontId::proportional(13.0),
                                ui.visuals().weak_text_color(),
                            );
                        });
                        for _ in 1..count {
                            row.col(|_| {});
                        }
                    });
                }
                for doc in docs {
                    body.row(34.0, |mut row| {
                        row.col(|ui| {
                            let selection = if history {
                                &mut self.history_selected
                            } else {
                                &mut self.selected
                            };
                            let mut checked = selection.contains(&doc.id);
                            if ui.checkbox(&mut checked, "").changed() {
                                if checked {
                                    selection.insert(doc.id.clone());
                                } else {
                                    selection.remove(&doc.id);
                                }
                            }
                        });
                        for column in &preferences.order {
                            row.col(|ui| match column {
                                DocumentColumn::Original => {
                                    self.filename_cell(ui, &doc, &doc.original_name);
                                }
                                DocumentColumn::Filename => {
                                    if history {
                                        self.filename_cell(
                                            ui,
                                            &doc,
                                            &Path::new(&doc.path)
                                                .file_name()
                                                .unwrap_or_default()
                                                .to_string_lossy(),
                                        );
                                        return;
                                    }
                                    let current = self.choice(&doc).name.clone();
                                    let mut name = current.clone();
                                    let response = egui::ComboBox::from_id_salt(("name", &doc.id))
                                        .selected_text(&name)
                                        .width(ui.available_width().max(0.0))
                                        .show_ui(ui, |ui| {
                                            for suggested in &doc.names {
                                                ui.selectable_value(
                                                    &mut name,
                                                    suggested.clone(),
                                                    suggested,
                                                );
                                            }
                                        });
                                    if response.response.clicked() {
                                        self.open_preview(&doc);
                                    }
                                    if name != current {
                                        self.choice(&doc).name = name.clone();
                                        self.send(Command::Rename {
                                            id: doc.id.clone(),
                                            name,
                                        });
                                    }
                                }
                                DocumentColumn::Path => {
                                    if history {
                                        selectable_cell(
                                            ui,
                                            &self.display_path(
                                                &Path::new(&doc.path)
                                                    .parent()
                                                    .unwrap_or(Path::new(""))
                                                    .to_string_lossy(),
                                            ),
                                        );
                                        return;
                                    }
                                    let roots = self.config.archive.roots.clone();
                                    let choice = self.choice(&doc);
                                    let label = choice
                                        .destination
                                        .as_ref()
                                        .map(|d| destination_label(d, &roots))
                                        .unwrap_or_else(|| tr("Choose a folder…").into());
                                    egui::ComboBox::from_id_salt(("path", &doc.id))
                                .selected_text(label)
                                .width(ui.available_width().max(0.0))
                                .show_ui(ui, |ui| {
                                    for destination in &doc.destinations {
                                        let selected =
                                            choice.destination.as_ref().is_some_and(|d| {
                                                d.path == destination.path
                                                    && d.new_components
                                                        == destination.new_components
                                            });
                                        if ui
                                            .selectable_label(
                                                selected,
                                                destination_label(destination, &roots),
                                            )
                                            .on_hover_text(&destination.reason)
                                            .clicked()
                                        {
                                            choice.destination = Some(destination.clone());
                                            choice.approve_new = false;
                                        }
                                    }
                                    ui.separator();
                                    if ui.button(tr("Choose custom path…")).clicked() {
                                        let mut dialog = rfd::FileDialog::new();
                                        if let Some(root) = roots.first() {
                                            dialog = dialog.set_directory(root);
                                        }
                                        if let Some(path) = dialog.pick_folder() {
                                            choice.destination = Some(Destination {
                                                directory_id: String::new(),
                                                path: path.to_string_lossy().into(),
                                                reason: "Manual selection".into(),
                                                new_components: vec![],
                                            });
                                            choice.approve_new = false;
                                        }
                                        ui.close();
                                    }
                                    if choice
                                        .destination
                                        .as_ref()
                                        .is_some_and(|d| !d.new_components.is_empty())
                                    {
                                        ui.separator();
                                        ui.checkbox(&mut choice.approve_new, tr("Create folder"))
                                            .on_hover_text(tr(
                                                "Explicitly approve creating the suggested folder.",
                                            ));
                                    }
                                });
                                }
                                DocumentColumn::Ocr => {
                                    let status = ocr_status(&doc);
                                    if history {
                                        selectable_cell(ui, tr(status));
                                        return;
                                    }
                                    if ui
                                        .button(tr(status))
                                        .on_hover_text(tr("Show OCR details"))
                                        .clicked()
                                    {
                                        self.ocr_dialog = Some(doc.clone());
                                    }
                                }
                                DocumentColumn::Created => {
                                    selectable_cell(ui, &creation_date(&doc));
                                }
                                DocumentColumn::Status => {
                                    processing_status_cell(ui, &doc);
                                }
                                DocumentColumn::Move => {
                                    let choice = self.choice(&doc).clone();
                                    let pending_operation =
                                        self.operations.iter().any(|operation| {
                                            operation.document_id == doc.id
                                                && !["completed", "undone", "aborted"]
                                                    .contains(&operation.status.as_str())
                                        });
                                    let disabled_reason = move_disabled_reason(
                                        &doc,
                                        &choice,
                                        self.exit_started,
                                        pending_operation,
                                    );
                                    let response = ui.add_enabled(
                                        disabled_reason.is_none(),
                                        egui::Button::image(
                                            egui::Image::new(egui::include_image!(
                                                "../assets/move-to-archive.svg"
                                            ))
                                            .fit_to_exact_size(egui::vec2(28.0, 28.0)),
                                        )
                                        .corner_radius(8.0)
                                        .min_size(egui::vec2(40.0, 30.0)),
                                    );
                                    let response = if let Some(reason) = disabled_reason {
                                        response.on_disabled_hover_text(reason)
                                    } else {
                                        response.on_hover_text(tr("Move to archive"))
                                    };
                                    if response.clicked()
                                        && let Some(destination) = choice.destination
                                    {
                                        self.send(Command::File {
                                            id: doc.id.clone(),
                                            destination,
                                            approve_new: choice.approve_new,
                                        });
                                    }
                                }
                            });
                        }
                        let response = row.response();
                        if pointer_in_row(&response, egui::PointerButton::Primary)
                            && self.focused.as_ref() != Some(&doc.id)
                        {
                            self.focused = Some(doc.id.clone());
                            self.page = 0;
                            self.preview_key = None;
                            self.preview_image = None;
                        }
                        let secondary = pointer_in_row(&response, egui::PointerButton::Secondary);
                        egui::Popup::menu(&response)
                            .id(response.id.with("whole-row-context"))
                            .open_memory(secondary.then_some(egui::SetOpenCommand::Bool(true)))
                            .at_pointer_fixed()
                            .show(|ui| self.document_menu(ui, &doc));
                    });
                }
            });
        if let Some((from, to)) = reorder {
            self.tables[table_index].reorder(from, to);
        }
        if ui.input(|i| i.pointer.any_released() || !i.pointer.primary_down()) {
            self.column_drag = None;
        }
    }

    fn details(&mut self, ui: &mut egui::Ui) {
        ui.heading(tr("Read-only test results"));
        let Some(doc) = self.current_document() else {
            ui.label(tr("Select a document to review prepared suggestions."));
            return;
        };
        egui::ScrollArea::vertical()
            .id_salt("details-scroll")
            .show(ui, |ui| {
                self.filename_cell(ui, &doc, &doc.original_name);
                self.document_actions(ui, &doc);
                show_processing_notices(ui, &doc);
                ui.heading(tr("Filename"));
                for name in &doc.names {
                    ui.label(name);
                }
                ui.heading(tr("New path"));
                for destination in &doc.destinations {
                    ui.label(destination_label(destination, &self.config.archive.roots));
                }
                if let Some(metadata) = &doc.metadata {
                    summary_area(ui, tr("Short summary"), &metadata.summary);
                    summary_area(ui, tr("Detailed summary"), &metadata.detailed_summary);
                }
            });
    }

    fn start_ocr_retry(&mut self, id: &str, correction: bool) {
        if self.exit_started {
            return;
        }
        let result = self.engine.sender.send(Command::RetryFromDetails {
            id: id.into(),
            correction,
        });
        self.ocr_retry_state.insert(
            id.into(),
            OcrRetryState {
                busy: result.is_ok(),
                error: result
                    .err()
                    .map(|_| tr("Background worker is no longer available.").to_owned()),
            },
        );
    }

    fn ocr_retry_actions(&mut self, ui: &mut egui::Ui, doc: &Document) {
        let failed =
            matches!(doc.status.as_str(), "failed" | "retry_pending") || doc.error.is_some();
        let correction_failed = doc.correction_state == CorrectionState::Fallback;
        if !failed && !correction_failed {
            return;
        }
        let pending_operation = self.operations.iter().any(|operation| {
            operation.document_id == doc.id
                && !["completed", "undone", "aborted"].contains(&operation.status.as_str())
        });
        let state = self.ocr_retry_state.get(&doc.id);
        let busy = state.is_some_and(|state| state.busy);
        let active = !matches!(
            doc.status.as_str(),
            "failed" | "retry_pending" | "ready_to_file" | "duplicate"
        );
        let inbox = in_inbox(doc, &self.config);
        let enabled = !self.exit_started && !busy && !active && inbox;
        let disabled_reason = tr(if self.exit_started {
            "The application is closing."
        } else if !inbox {
            "Retry is only available for existing files in the inbox."
        } else {
            "Processing or retry is already pending."
        });
        let error = state.and_then(|state| state.error.clone());
        ui.horizontal_wrapped(|ui| {
            if failed && ui.add_enabled(enabled, egui::Button::new(tr("Retry")))
                .on_disabled_hover_text(disabled_reason).clicked()
            {
                self.start_ocr_retry(&doc.id, false);
            }
            if correction_failed && ui.add_enabled(enabled && !pending_operation,
                egui::Button::new(tr("Retry OCR correction")))
                .on_hover_text(tr("Repeat AI correction using the saved fresh OCR; derived metadata and suggestions will be regenerated."))
                .on_disabled_hover_text(if pending_operation {
                    tr("Retry the interrupted file operation first.")
                } else { disabled_reason }).clicked()
            {
                self.start_ocr_retry(&doc.id, true);
            }
            if busy {
                ui.spinner();
                ui.label(tr("Retry requested…"));
            }
        });
        if pending_operation {
            ui.small(tr("ScanPilot checks the interrupted transfer automatically. Existing file versions are retained without overwriting them."));
        }
        if let Some(error) = error {
            ui.colored_label(egui::Color32::LIGHT_RED,
                tr("Automatic recovery has not completed yet. Existing file versions are being kept safely."));
            ui.collapsing(tr("Technical details (original)"), |ui| {
                readonly_text(ui, &error)
            });
        }
    }

    fn preview(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        // A resizable panel stores its actual content height. Claim it even
        // without a selected/rendered PDF, otherwise it collapses on the next frame.
        ui.set_min_height(ui.max_rect().height());
        if ui.rect_contains_pointer(ui.max_rect()) {
            let factor = ui.input_mut(|i| {
                if i.modifiers.ctrl {
                    let factor = i.zoom_delta();
                    let scroll = i.raw_scroll_delta.y;
                    i.smooth_scroll_delta = egui::Vec2::ZERO;
                    i.raw_scroll_delta = egui::Vec2::ZERO;
                    if factor != 1.0 {
                        factor
                    } else {
                        (scroll * 0.003).exp()
                    }
                } else {
                    1.0
                }
            });
            self.zoom = (self.zoom * factor).clamp(0.25, 3.0);
        }
        ui.horizontal(|ui| {
            ui.heading(tr("PDF preview"));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add_sized([26.0, 24.0], egui::Button::new("×"))
                    .on_hover_text(tr("Close PDF preview"))
                    .clicked()
                {
                    self.close_preview();
                }
            });
        });
        if !self.preview_visible {
            return;
        }
        let Some(doc) = self.current_document() else {
            ui.label(tr("No document selected."));
            return;
        };
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(self.page > 0, egui::Button::new(tr("Previous")))
                .clicked()
            {
                self.page -= 1;
            }
            ui.label(tr("Page"));
            let mut display_page = self.page + 1;
            if ui
                .add(egui::DragValue::new(&mut display_page).range(1..=100_000))
                .changed()
            {
                self.page = display_page - 1;
            }
            if ui.button(tr("Next")).clicked() {
                self.page += 1;
            }
            if !doc.pages.is_empty() {
                ui.label(format!("/ {}", doc.pages.len()));
                self.page = self.page.min(doc.pages.len() - 1);
            }
            ui.add(egui::Slider::new(&mut self.zoom, 0.25..=3.0).text("Zoom"));
            for (fit, label) in [(0, "Actual"), (1, "Fit width"), (2, "Fit page")] {
                if ui.selectable_value(&mut self.fit, fit, tr(label)).clicked() {
                    self.zoom = 1.0;
                }
            }
            let text = preview_document_text(&doc);
            if ui
                .add_enabled(
                    !text.trim().is_empty(),
                    egui::Button::new(tr("Copy all text")),
                )
                .clicked()
            {
                ctx.copy_text(text);
            }
        });
        let page_size = doc
            .pages
            .iter()
            .find(|p| p.number == self.page + 1)
            .map(|p| egui::vec2(p.width, p.height))
            .or_else(|| {
                self.preview_loaded
                    .as_ref()
                    .filter(|loaded| Path::new(&doc.path) == loaded.0 && self.page + 1 == loaded.1)
                    .and_then(|loaded| {
                        self.preview_image
                            .as_ref()
                            .map(|texture| texture.size_vec2() / (loaded.2 as f32 / 10.0))
                    })
            })
            .unwrap_or(egui::vec2(595.0, 842.0));
        let available = ui.available_size();
        let fit_scale = match self.fit {
            1 => available.x / page_size.x,
            2 => (available.x / page_size.x).min(available.y / page_size.y),
            _ => 1.0,
        }
        .max(0.01);
        let display_zoom =
            ctx.animate_value_with_time(egui::Id::new(("pdf-zoom", &doc.id)), self.zoom, 0.10);
        let display_scale = fit_scale * display_zoom;
        // Bound both PNG decoding and texture upload costs on very large pages.
        let max_scale = (8_000_000.0 / (page_size.x * page_size.y)).sqrt().min(6.0);
        let render_scale = (fit_scale * self.zoom * ctx.pixels_per_point() * 1.25)
            .max(1.0)
            .min(max_scale);
        let key = (
            PathBuf::from(&doc.path),
            self.page + 1,
            ((render_scale * 2.0).floor() * 5.0).max(5.0) as u32,
        );
        if self
            .preview_target
            .as_ref()
            .is_none_or(|(target, _)| target != &key)
        {
            self.preview_target = Some((key.clone(), Instant::now()));
        }
        let same_page = self.preview_image.is_some()
            && self
                .preview_loaded
                .as_ref()
                .is_some_and(|loaded| loaded.0 == key.0 && loaded.1 == key.1);
        if !same_page {
            self.preview_image = None;
            self.preview_loaded = None;
        }
        let sharp_enough = same_page
            && self
                .preview_loaded
                .as_ref()
                .is_some_and(|loaded| loaded.2 >= key.2);
        let same_requested_page = self
            .preview_key
            .as_ref()
            .is_some_and(|request| request.0 == key.0 && request.1 == key.1);
        let settled =
            self.preview_target.as_ref().unwrap().1.elapsed() >= Duration::from_millis(180);
        if !sharp_enough
            && self.preview_key.as_ref() != Some(&key)
            && ((!same_page && !same_requested_page) || settled)
        {
            self.preview_key = Some(key.clone());
            self.preview_pending = true;
            self.send(Command::Preview {
                path: key.0.clone(),
                page: key.1,
                zoom: key.2 as f32 / 10.0,
            });
        }
        if !sharp_enough && self.preview_key.as_ref() != Some(&key) {
            ctx.request_repaint_after(Duration::from_millis(30));
        }
        if self.preview_pending && self.preview_image.is_none() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(tr("Rendering page…"));
            });
        }
        if let Some(texture) = &self.preview_image {
            egui::ScrollArea::both()
                .id_salt("pdf-scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let response = ui.add(
                        egui::Image::new(texture).fit_to_exact_size(page_size * display_scale),
                    );
                    if let Some(page) = doc
                        .corrected_pages
                        .iter()
                        .find(|p| p.number == self.page + 1)
                        .or_else(|| doc.pages.iter().find(|p| p.number == self.page + 1))
                    {
                        pdf_text_layer(ui, page, response.rect);
                    }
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
            .filter(|doc| {
                self.selected.contains(&doc.id)
                    && in_inbox(doc, &self.config)
                    && (!filing || can_file(doc))
            })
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

    fn prepare_move_all(&mut self) {
        let selected = std::mem::take(&mut self.selected);
        self.selected = self
            .documents
            .iter()
            .filter(|d| in_inbox(d, &self.config))
            .map(|d| d.id.clone())
            .collect();
        self.prepare_plan(true);
        self.selected = selected;
        if self.plan.is_empty() {
            self.errors
                .push(tr("No inbox documents are available to move.").into());
        }
    }

    fn delete_selected_button(&mut self, ui: &mut egui::Ui, history: bool) {
        let selected = if history {
            &self.history_selected
        } else {
            &self.selected
        };
        let documents: Vec<_> = self
            .documents
            .iter()
            .filter(|doc| selected.contains(&doc.id) && in_inbox(doc, &self.config) != history)
            .cloned()
            .collect();
        if ui
            .add_enabled(
                !documents.is_empty() && !self.exit_started,
                egui::Button::new(tr("Delete selected…")),
            )
            .clicked()
        {
            self.delete_request = Some(DeleteRequest { documents, history });
        }
    }

    fn deletion_confirmation(&mut self, ctx: &egui::Context) {
        let Some(request) = self.delete_request.clone() else {
            return;
        };
        let mut confirm = false;
        let mut cancel = false;
        let modal = egui::Modal::new(egui::Id::new("delete-confirmation")).show(ctx, |ui| {
            ui.set_max_width(680.0);
            ui.heading(tr(if request.history { "Remove history entries?" } else { "Delete inbox files?" }));
            ui.label(tr(if request.history {
                "Only the selected database entries, saved OCR, summaries, chats and completed operation history will be removed. The PDF files will NOT be changed or deleted. This cannot be undone."
            } else {
                "The selected PDFs will be moved from the inbox to the Windows Recycle Bin. Their saved OCR, summaries and chats remain in history. Restore files using the Recycle Bin if needed."
            }));
            ui.label(tr("Original PDF backups and recovery checkpoints are retained in ScanPilot's backup folder."));
            ui.label(format!("{}: {}", tr("Selected entries"), request.documents.len()));
            egui::ScrollArea::vertical().max_height(280.0).show(ui, |ui| {
                for doc in &request.documents { ui.monospace(clean_path(&doc.path)); }
            });
            ui.horizontal(|ui| {
                cancel = ui.button(tr("Cancel")).clicked();
                confirm = ui.add_enabled(!self.exit_started, egui::Button::new(tr(if request.history {
                    "Confirm: remove entries only"
                } else { "Confirm: move to Recycle Bin" })).fill(egui::Color32::from_rgb(130, 35, 35))).clicked();
            });
        });
        if confirm {
            for doc in request.documents {
                if request.history {
                    self.send(Command::ForgetHistory(doc.id.clone()));
                    self.history_selected.remove(&doc.id);
                } else {
                    self.send(Command::DeleteInbox {
                        id: doc.id.clone(),
                        path: PathBuf::from(&doc.path),
                        hash: doc.current_hash,
                    });
                    self.selected.remove(&doc.id);
                }
            }
            self.delete_request = None;
        } else if cancel || modal.should_close() {
            self.delete_request = None;
        }
    }

    fn plan_window(&mut self, ctx: &egui::Context) {
        if self.plan.is_empty() {
            return;
        }
        let mut open = true;
        let mut execute = false;
        let mut cancel = false;
        egui::Window::new(tr(if self.plan_filing {
            "Confirm filing plan"
        } else {
            "Confirm rename plan"
        }))
        .open(&mut open)
        .resizable(true)
        .default_width(760.0)
        .show(ctx, |ui| {
            ui.label(tr(
                "Each item is revalidated by the engine. Conflicts never overwrite another file.",
            ));
            ui.label(tr("Results and individual failures appear in the inbox and operation history."));
            ui.label(tr("OCR is not required for moving. The plan includes inbox documents even if OCR failed. Choose a destination for each document before confirming."));
            let mut valid = true;
            egui::ScrollArea::vertical()
                .max_height(480.0)
                .show(ui, |ui| {
                    for item in &mut self.plan {
                        ui.push_id(&item.id, |ui| {
                            ui.label(relative_path(&item.source, &self.config.archive.roots));
                            if self.operations.iter().any(|operation| operation.document_id == item.id
                                && !["completed", "undone", "aborted"].contains(&operation.status.as_str()))
                            {
                                ui.colored_label(egui::Color32::LIGHT_RED, tr("An interrupted file operation must be resolved first. Open OCR details and choose Retry."));
                                valid = false;
                            }
                            if self.plan_filing {
                                if let Some(destination) = &item.destination {
                                    ui.label(format!("→ {}\\{}", destination_label(destination, &self.config.archive.roots), item.name));
                                    if !destination.new_components.is_empty() {
                                        ui.colored_label(
                                            egui::Color32::YELLOW,
                                            format!(
                                                "{}: {}",
                                                tr("New folder"),
                                                destination.new_components.join(" / ")
                                            ),
                                        );
                                        ui.checkbox(
                                            &mut item.approve_new,
                                            tr("Approve this new directory"),
                                        );
                                        valid &= item.approve_new;
                                    }
                                    let target = Path::new(&destination.path).join(&item.name);
                                    if target.exists() {
                                        ui.colored_label(
                                            egui::Color32::YELLOW,
                                            tr("Target exists; engine will resolve safely or reject."),
                                        );
                                    }
                                } else {
                                    ui.colored_label(
                                        egui::Color32::LIGHT_RED,
                                        tr("No destination selected — choose one in the table."),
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
                    egui::Button::new(format!("{} ({})", tr("Confirm operations"), self.plan.len())),
                )
                .clicked();
            cancel = ui.button(tr("Cancel")).clicked();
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
        ui.heading(tr("Archive"));
        ui.add(
            egui::TextEdit::singleline(&mut self.search)
                .hint_text(tr("Filter archive…"))
                .desired_width(f32::INFINITY),
        );
        self.delete_selected_button(ui, true);
        let needle = self.search.to_lowercase();
        let mut docs: Vec<_> = self
            .documents
            .iter()
            .filter(|doc| {
                !in_inbox(doc, &self.config)
                    && format!("{} {} {:?}", doc.original_name, doc.path, doc.metadata)
                        .to_lowercase()
                        .contains(&needle)
            })
            .cloned()
            .collect();
        self.sort_documents(&mut docs, true);
        self.document_table(ui, docs, true);
    }

    fn document_view(&mut self, ctx: &egui::Context) {
        if self.preview_visible {
            let preview = egui::TopBottomPanel::bottom("inbox-preview")
                .resizable(true)
                .default_height(self.preview_height)
                .height_range(140.0..=ctx.content_rect().height() * 0.75)
                .show(ctx, |ui| self.preview(ui, ctx));
            self.preview_height = preview.response.rect.height();
        }
        egui::CentralPanel::default().show(ctx, |ui| {
            if self.view == View::History {
                self.history(ui);
            } else {
                self.inbox(ui);
            }
        });
    }

    fn about_window(&mut self, ctx: &egui::Context) {
        egui::Window::new(tr("About ScanPilot"))
            .open(&mut self.about)
            .collapsible(false)
            .resizable(false)
            .default_width(360.0)
            .show(ctx, |ui| {
                ui.heading("ScanPilot");
                ui.label(
                    egui::RichText::new(format!("Version {}", env!("CARGO_PKG_VERSION")))
                        .size(20.0)
                        .strong(),
                );
                ui.separator();
                ui.hyperlink_to(
                    "GitHub · ScanPilot",
                    "https://github.com/Schwartzalexander/ScanPilot",
                );
                ui.hyperlink_to("aSchwartz.de", "https://aSchwartz.de");
                ui.small("AGPL-3.0-or-later");
            });
    }

    fn operation_history(&mut self, ui: &mut egui::Ui) {
        ui.heading(tr("Operation history"));
        ui.label(tr("Undo is identity-checked and never overwrites. OCR text-layer replacement is not reversible."));
        ui.add(egui::TextEdit::singleline(&mut self.search).hint_text(tr("Filter history…")));
        let needle = self.search.to_lowercase();
        let operations = self.operations.clone();
        let documents = self.documents.clone();
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.heading(tr("Saved documents"));
            ui.small(tr("Alle gespeicherten Dokumente, auch ohne Dateivorgang oder vorhandene PDF."));
            for doc in documents.iter().filter(|doc| {
                format!("{} {} {} {:?}", doc.original_name, doc.path, doc.status, doc.metadata)
                    .to_lowercase().contains(&needle)
            }) {
                let row = ui.group(|ui| {
                    let label = ui.add(egui::Label::new(format!("{}\n{} · {}", doc.original_name, self.display_path(&doc.path), tr(&doc.status))).sense(egui::Sense::click()));
                    label.context_menu(|ui| self.document_menu(ui, doc));
                    self.document_actions(ui, doc);
                    if ui.button(tr("Review document")).clicked() {
                        self.focused = Some(doc.id.clone());
                        self.page = 0;
                        self.preview_key = None;
                        self.view = View::Inbox;
                    }
                });
                row.response.context_menu(|ui| self.document_menu(ui, doc));
            }
            ui.separator();
            ui.heading(tr("Operations"));
            for operation in operations.iter().rev().filter(|op| {
                format!("{} {} {} {}", op.source, op.destination, op.kind, op.status)
                    .to_lowercase()
                    .contains(&needle)
            }) {
                let document = documents.iter().find(|doc| doc.id == operation.document_id);
                let row = ui.group(|ui| {
                    let label = ui.add(egui::Label::new(format!(
                        "{} · {} · {}",
                        operation.timestamp, tr(&operation.kind), tr(&operation.status)
                    )).sense(egui::Sense::click()));
                    if let Some(doc) = document {
                        label.context_menu(|ui| self.document_menu(ui, doc));
                    }
                    let label = ui.add(egui::Label::new(format!("{} → {}", self.display_path(&operation.source), self.display_path(&operation.destination))).sense(egui::Sense::click()));
                    if let Some(doc) = document {
                        label.context_menu(|ui| self.document_menu(ui, doc));
                        self.document_actions(ui, doc);
                    }
                    ui.horizontal_wrapped(|ui| {
                        if ui.button(tr("Open destination")).clicked() {
                            Self::open(&operation.destination);
                        }
                        if ui.button(tr("Review document")).clicked() {
                            self.focused = Some(operation.document_id.clone());
                            self.view = View::Inbox;
                        }
                        if ui.button(tr("Undo")).clicked() {
                            self.send(Command::Undo(operation.id.clone()));
                        }
                        if ui.button(tr("Recover to…")).on_hover_text(tr("Choose an unoccupied recovery filename when the original undo path is occupied. No files are overwritten.")).clicked()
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
        ui.heading(tr("Non-destructive test mode"));
        ui.label(tr("Never renames, moves, rewrites or creates archive folders. Use Settings to test an unsaved draft."));
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    !self.test_busy,
                    egui::Button::new(tr("Select sample PDF and test…")),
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
                ui.label(tr("Analyzing sample in background…"));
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
        egui::Window::new(tr("Confirm PDF import"))
            .open(&mut open)
            .show(ctx, |ui| {
                ui.label(format!(
                    "{} {} PDF → {}",
                    tr("Import"),
                    self.dropped.len(),
                    self.config.primary_inbox().display()
                ));
                ui.colored_label(
                    egui::Color32::YELLOW,
                    tr("Default: MOVE external originals into the inbox. This changes their location."),
                );
                ui.checkbox(
                    &mut self.copy_import,
                    tr("Copy instead (keep external originals; may create duplicates)"),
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
                        egui::Button::new(tr("Confirm import")),
                    )
                    .clicked();
                cancel = ui.button(tr("Cancel")).clicked();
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
            ui.heading(tr("Confirm removal of inbox duplicate"));
            ui.colored_label(egui::Color32::LIGHT_RED, tr("This removes the selected PDF from your inbox and sends it to the Windows Recycle Bin."));
            ui.label(tr("Only this file will be removed:"));
            ui.monospace(&document.path);
            ui.label(tr("These matching files will NOT be removed:"));
            egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                for path in &document.duplicate_paths { ui.monospace(path); }
            });
            ui.small(tr("The engine rechecks the file hash, inbox containment, and a surviving duplicate before removal. Restoring from the Windows Recycle Bin is separate from application Undo."));
            ui.checkbox(&mut self.recycle_acknowledged, tr("I reviewed the paths and explicitly approve recycling this inbox file."));
            ui.horizontal(|ui| {
                cancel = ui.button(tr("Cancel — keep file")).clicked();
                confirm = ui.add_enabled(
                    self.recycle_acknowledged && !self.exit_started,
                    egui::Button::new(tr("Confirm: move to Recycle Bin")).fill(egui::Color32::from_rgb(130, 35, 35)),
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
        egui::Window::new(tr(if setup { "Welcome to ScanPilot — setup required" } else { "Settings" }))
            .open(&mut open).resizable(true).default_width(850.0).default_height(680.0).show(ctx, |ui| {
                if setup {
                    ui.colored_label(egui::Color32::YELLOW, tr("Monitoring is gated until setup is completed. Choose an inbox, archive roots and an analysis model."));
                }
                ui.horizontal(|ui| {
                    if ui.selectable_label(!self.raw_editor, tr("Categorized settings")).clicked() && self.raw_editor {
                            match toml::from_str::<Config>(&self.raw_config) {
                                Ok(config) => { self.draft = config; self.raw_editor = false; }
                                Err(error) => self.errors.push(format!("Invalid TOML: {error}")),
                            }
                    }
                    if ui.selectable_label(self.raw_editor, tr("Full TOML editor")).clicked() {
                        self.raw_config = toml::to_string_pretty(&self.draft).unwrap_or_default();
                        self.raw_editor = true;
                    }
                });
                ui.separator();
                egui::ScrollArea::vertical().id_salt("settings-scroll").max_height(520.0).show(ui, |ui| {
                    if self.raw_editor {
                        ui.add(egui::TextEdit::multiline(&mut self.raw_config).code_editor().desired_width(f32::INFINITY).desired_rows(27));
                    } else {
                        let categories = ["General", "LLM provider", "Directories", "Naming defaults for new profiles", "OCR & Text Processing", "Notifications", "Indexing", "Advanced", "Prompts"];
                        ui.horizontal_wrapped(|ui| {
                            for (index, category) in categories.iter().enumerate() {
                                ui.selectable_value(&mut self.settings_category, index, tr(category));
                            }
                        });
                        ui.separator();
                        self.settings_fields(ui);
                    }
                });
                ui.separator();
                ui.horizontal(|ui| {
                    save = ui.add_enabled(self.profile_editor.is_none(), egui::Button::new(tr(if setup { "Validate and complete setup" } else { "Validate and save" }))).clicked();
                    cancel = ui.button(tr("Cancel")).clicked();
                    ui.small(tr("Settings apply to future jobs. Existing jobs retain their safe stage boundaries."));
                });
                if ui.add_enabled(!self.test_busy, egui::Button::new(tr("Test draft with sample PDF…"))).clicked() {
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
                                Ok(()) if config.provider == LlmProvider::Codex && self.codex_settings.connected != Some(true) => {
                                    self.errors.push(tr("Link your OpenAI account before saving ChatGPT settings.").into());
                                }
                                Ok(()) if config.profiles().iter().all(|p| p.inbox.path.is_dir() && (p.target_mode != TargetMode::Fixed || p.fixed_target.is_dir()))
                                    && (!config.archive.roots.is_empty() || config.profiles().iter().all(|p| p.target_mode == TargetMode::Fixed))
                                    && !config.analysis_model().trim().is_empty() => {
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
            self.question_web_search
                .store(config.codex.question_web_search, Ordering::Release);
            self.config = config;
            if let Some(tray) = &self._tray {
                tray.set_language(&self.config.general.language, self.paused);
            }
            self.settings = false;
            self.status =
                "Configuration submitted; worker will report validation/save errors.".into();
        } else if !open || cancel {
            self.settings = false;
            self.profile_editor = None;
            self.codex_settings.cancelled.store(true, Ordering::Release);
        }
    }

    fn folder_profiles_table(&mut self, ui: &mut egui::Ui) {
        self.draft.materialize_profiles();
        ui.heading(tr("Input folder profiles"));
        ui.small(tr("Click a row to edit its profile in a separate window."));
        ui.horizontal(|ui| {
            if ui.button(tr("Add profile…")).clicked() {
                let mut profile = FolderProfile::default();
                profile.inbox.path = PathBuf::new();
                profile.naming = self.draft.naming.clone();
                self.profile_editor = Some(FolderProfileEditor { profile, is_new: true, ..Default::default() });
            }
            if ui.button(tr("Add EV charging invoices…")).clicked() {
                let mut profile = FolderProfile {
                    name: tr("EV charging invoices").into(),
                    perform_ocr: false,
                    target_mode: TargetMode::Fixed,
                    ..FolderProfile::default()
                };
                profile.inbox.path = PathBuf::new();
                profile.naming.instructions = "Datum im Format yyyy-MM-dd, gefolgt von Leerzeichen, Bindestrich, Leerzeichen, Anbieter/Ladesäulenbetreiber, Leerzeichen, Bindestrich, Leerzeichen, Gesamtbetrag mit Währung, Leerzeichen, Bindestrich, Leerzeichen, Preis pro kWh mit Währung und Einheit.".into();
                profile.naming.max_filename_chars = 160;
                self.profile_editor = Some(FolderProfileEditor { profile, is_new: true, ..Default::default() });
            }
        });
        egui::ScrollArea::horizontal()
            .id_salt("folder-profiles-scroll")
            .show(ui, |ui| {
                egui::Grid::new("folder-profiles")
                    .striped(true)
                    .spacing([18.0, 10.0])
                    .show(ui, |ui| {
                        for label in [
                            "Profile",
                            "Input folder",
                            "OCR",
                            "Destination",
                            "Naming",
                            "Process existing files",
                            "Watch subdirectories",
                            "File settle time (seconds)",
                        ] {
                            ui.strong(tr(label));
                        }
                        ui.end_row();
                        for profile in &self.draft.folder_profiles {
                            let mut row = ui.selectable_label(false, &profile.name);
                            row = row
                                .union(ui.label(clean_path(&profile.inbox.path.to_string_lossy())));
                            row = row.union(ui.label(tr(if profile.perform_ocr {
                                "Yes"
                            } else {
                                "No"
                            })));
                            row =
                                row.union(ui.label(if profile.target_mode == TargetMode::Fixed {
                                    clean_path(&profile.fixed_target.to_string_lossy())
                                } else {
                                    tr("Determine archive subfolder").into()
                                }));
                            row = row.union(ui.label(tr(
                                if profile.naming.instructions.trim().is_empty() {
                                    "Template"
                                } else {
                                    "Descriptive rules"
                                },
                            )));
                            row = row.union(ui.label(tr(if profile.inbox.process_existing {
                                "Yes"
                            } else {
                                "No"
                            })));
                            row = row.union(ui.label(tr(if profile.inbox.recursive {
                                "Yes"
                            } else {
                                "No"
                            })));
                            row = row.union(ui.label(profile.inbox.settle_seconds.to_string()));
                            let click = ui.interact(
                                row.rect,
                                ui.id().with(&profile.id),
                                egui::Sense::click(),
                            );
                            if row.clicked() || click.clicked() {
                                self.profile_editor = Some(FolderProfileEditor {
                                    profile: profile.clone(),
                                    is_new: false,
                                    error: None,
                                    confirm_delete: false,
                                    ..Default::default()
                                });
                            }
                            ui.end_row();
                        }
                    });
            });
    }

    fn folder_profile_window(&mut self, ctx: &egui::Context) {
        if !self.settings {
            self.profile_editor = None;
            return;
        }
        let Some(mut editor) = self.profile_editor.take() else {
            return;
        };
        let mut apply = false;
        let mut cancel = false;
        let mut delete = false;
        let language = self.config.general.language.clone();
        ctx.show_viewport_immediate(
            egui::ViewportId::from_hash_of("folder-profile-editor"),
            egui::ViewportBuilder::default().with_title(tr("Folder profile"))
                .with_inner_size([820.0, 700.0]).with_min_inner_size([520.0, 400.0]),
            |ctx, _| {
                set_language(&language);
                cancel = ctx.input(|i| i.viewport().close_requested());
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.vertical(|ui| {
                    let footer_height = if editor.is_new { 64.0 } else { 118.0 };
                    egui::ScrollArea::vertical()
                        .max_height((ui.available_height() - footer_height).max(100.0))
                        .show(ui, |ui| {
                        let profile = &mut editor.profile;
                        ui.heading(tr("Folder profile"));
                        ui.label(tr("Profile name"));
                        ui.text_edit_singleline(&mut profile.name);
                        folder_field(ui, "Input folder", &mut profile.inbox.path);
                        ui.checkbox(&mut profile.perform_ocr, tr("Perform OCR"));
                        if !profile.perform_ocr {
                            ui.small(tr("Reads embedded PDF text only. No OCR, AI correction or text-layer replacement."));
                        }
                        ui.horizontal(|ui| {
                            ui.selectable_value(&mut profile.target_mode, TargetMode::Automatic, tr("Determine archive subfolder"));
                            ui.selectable_value(&mut profile.target_mode, TargetMode::Fixed, tr("Fixed target folder"));
                        });
                        if profile.target_mode == TargetMode::Fixed {
                            folder_field(ui, "Fixed target folder", &mut profile.fixed_target);
                            ui.small(tr("Moving still requires confirmation. No automatic filing."));
                        }
                        ui.separator();
                        ui.label(tr("Naming rules (optional)"));
                        ui.add(egui::TextEdit::multiline(&mut profile.naming.instructions)
                            .desired_width(f32::INFINITY).desired_rows(4));
                        ui.small(tr("Describe the complete filename, including separators, date format, amounts and units. Blank uses the template below."));
                        ui.label(tr("Filename template"));
                        ui.text_edit_singleline(&mut profile.naming.template);
                        ui.small("{date}, {description}, {sender}, {subject}, {type}, {reference}, {year}");
                        ui.label(tr("Date format"));
                        ui.text_edit_singleline(&mut profile.naming.date_format);
                        ui.horizontal(|ui| {
                            ui.label(tr("Maximum filename length"));
                            ui.add(egui::DragValue::new(&mut profile.naming.max_filename_chars).range(24..=240));
                            ui.label(tr("Alternative names"));
                            ui.add(egui::DragValue::new(&mut profile.naming.alternative_count).range(0..=3));
                        });
                        ui.separator();
                        // End the profile borrow before rendering the two-column person editor.
                        editor.persons_ui(ui);
                        let profile = &mut editor.profile;
                        ui.separator();
                        path_list(ui, "Excluded folders", &mut profile.excluded_paths);
                        ui.small(tr("Excluded subtrees are not monitored or suggested as destinations for this profile."));
                        ui.checkbox(&mut profile.inbox.process_existing, tr("Process existing files"));
                        ui.checkbox(&mut profile.inbox.recursive, tr("Watch subdirectories"));
                        ui.horizontal(|ui| {
                            ui.label(tr("File settle time (seconds)"));
                            ui.add(egui::DragValue::new(&mut profile.inbox.settle_seconds).range(1..=86400));
                        });
                        if let Some(error) = &editor.error {
                            ui.colored_label(egui::Color32::LIGHT_RED, error);
                        }
                    });
                    ui.separator();
                    ui.horizontal(|ui| {
                        apply = ui.button(tr("Apply to settings draft")).clicked();
                        cancel |= ui.button(tr("Cancel")).clicked();
                    });
                    ui.small(tr("Changes become active only after saving the main settings window."));
                    if !editor.is_new {
                        ui.horizontal(|ui| {
                            ui.checkbox(&mut editor.confirm_delete, tr("Remove this profile (files and history are retained)"));
                            delete = ui.add_enabled(editor.confirm_delete && self.draft.folder_profiles.len() > 1, egui::Button::new(tr("Remove profile"))).clicked();
                        });
                    }
                    });
                });
                editor.person_dialogs(ctx);
            },
        );
        if delete {
            self.draft
                .folder_profiles
                .retain(|p| p.id != editor.profile.id);
        } else if apply {
            let mut candidate = self.draft.clone();
            if editor.is_new {
                candidate.folder_profiles.push(editor.profile.clone());
            } else if let Some(profile) = candidate
                .folder_profiles
                .iter_mut()
                .find(|p| p.id == editor.profile.id)
            {
                *profile = editor.profile.clone();
            }
            match candidate.validate().and_then(|_| {
                anyhow::ensure!(
                    editor.profile.inbox.path.is_dir(),
                    "Choose an existing input folder"
                );
                if editor.profile.target_mode == TargetMode::Fixed {
                    crate::index::canonical_directory(&editor.profile.fixed_target)?;
                }
                Ok(())
            }) {
                Ok(()) => self.draft = candidate,
                Err(error) => {
                    editor.error = Some(error.to_string());
                    self.profile_editor = Some(editor);
                }
            }
        } else if !cancel {
            self.profile_editor = Some(editor);
        }
    }

    fn settings_fields(&mut self, ui: &mut egui::Ui) {
        match self.settings_category {
            1 => {
                ui.horizontal(|ui| {
                    ui.label(tr("LLM provider"));
                    ui.radio_value(
                        &mut self.draft.provider,
                        LlmProvider::Local,
                        tr("Local LLM"),
                    );
                    ui.radio_value(
                        &mut self.draft.provider,
                        LlmProvider::Codex,
                        "ChatGPT/Codex",
                    );
                });
                ui.separator();
                if self.draft.provider == LlmProvider::Codex {
                    self.codex_fields(ui);
                    return;
                }
                ui.label(tr("Ollama base URL")).on_hover_text(tr(
                    "Local or private LAN Ollama server, including port. No cloud endpoints.",
                ));
                ui.text_edit_singleline(&mut self.draft.ollama.base_url)
                    .on_hover_text(tr(
                        "Local or private LAN Ollama server, including port. No cloud endpoints.",
                    ));
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(
                            self.model_discovery.is_none(),
                            egui::Button::new(tr("Test connection / discover models")),
                        )
                        .clicked()
                    {
                        self.discover_models();
                    }
                    if self.model_discovery.is_some() {
                        ui.spinner();
                    }
                    ui.small(tr("Tests the draft URL without enabling inbox processing."));
                });
                model_selector(
                    ui,
                    "Summary model",
                    &mut self.draft.ollama.summary_model,
                    &self.models,
                );
                model_selector(
                    ui,
                    "Question model",
                    &mut self.draft.ollama.question_model,
                    &self.models,
                );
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
                let previous_model_directory = self.draft.ollama.model_directory.clone();
                folder_field(
                    ui,
                    "Model storage directory",
                    &mut self.draft.ollama.model_directory,
                );
                if self.draft.ollama.model_directory != previous_model_directory {
                    self.models
                        .extend(local_model_names(&self.draft.ollama.model_directory));
                    self.models.sort();
                    self.models.dedup();
                }
                ui.horizontal(|ui| {
                    ui.label(tr("Ollama executable")).on_hover_text(tr("Path to the local Ollama executable. Does not install or download models."));
                    if ui.button(tr("Choose executable…")).on_hover_text(tr("Path to the local Ollama executable. Does not install or download models.")).clicked()
                        && let Some(path) = rfd::FileDialog::new()
                            .add_filter("Executable", &["exe"])
                            .pick_file()
                    {
                        self.draft.ollama.executable = path;
                    }
                });
            }
            2 => {
                self.folder_profiles_table(ui);
                ui.separator();
                path_list(ui, "Archive roots", &mut self.draft.archive.roots);
                ui.small(tr("Archive roots are shared. Input exclusions and naming are configured per profile."));
            }
            3 => {
                ui.small(tr(
                    "Defaults for new folder profiles. Edit existing profiles in Directories.",
                ));
                ui.label(tr("Filename template")).on_hover_text(tr(
                    "Combine placeholders with literal text to build filenames.",
                ));
                ui.text_edit_singleline(&mut self.draft.naming.template)
                    .on_hover_text(tr(
                        "Combine placeholders with literal text to build filenames.",
                    ));
                ui.small("{date}, {description}, {sender}, {subject}, {type}, {reference}, {year}");
                ui.label(tr("Date format"))
                    .on_hover_text(tr("Date pattern, for example yyyy-MM-dd."));
                ui.text_edit_singleline(&mut self.draft.naming.date_format)
                    .on_hover_text(tr("Date pattern, for example yyyy-MM-dd."));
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
                    ui.small(tr(
                        "Select a document to preview its filename using these settings.",
                    ));
                }
            }
            4 => {
                ui.colored_label(egui::Color32::YELLOW, tr("Correction can change digits and identifiers incorrectly. Always compare against the visible scan."));
                ui.colored_label(egui::Color32::LIGHT_RED, tr("Text-layer replacement permanently removes old OCR, is not undoable, and is refused for unsafe PDFs."));
                let mut languages = self.draft.ocr.languages.join("+");
                ui.label(tr("OCR language codes (for example deu+eng)")).on_hover_text(tr("Installed Tesseract language codes, separated by +. Independent of the interface language."));
                if ui.text_edit_singleline(&mut languages).on_hover_text(tr("Installed Tesseract language codes, separated by +. Independent of the interface language.")).changed() {
                    self.draft.ocr.languages = languages
                        .split(['+', ',', ' '])
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                        .collect();
                }
            }
            6 => {
                if ui.button(tr("Rebuild directory index")).clicked() {
                    self.send(Command::Refresh);
                }
                if ui.button(tr("Scan archive PDF hashes")).clicked() {
                    self.send(Command::HashScan);
                }
                ui.small(tr("Directory classification reads folder paths only. Optional hash scan reads PDF bytes locally, without LLM calls."));
                ui.small(tr(
                    "Duplicate coverage is incomplete until the optional scan finishes.",
                ));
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
            2 => &[],
            3 => &["naming"],
            4 => &["ocr"],
            5 => &["notifications"],
            6 => &["archive"],
            _ => &["advanced"],
        };
        if let Ok(mut value) = toml::Value::try_from(&self.draft) {
            for key in keys {
                if let Some(value) = value.get_mut(*key) {
                    ui.push_id(key, |ui| {
                        if let toml::Value::Table(table) = value {
                            for (field, value) in table {
                                let specialized = match *key {
                                    "general" => field == "setup_complete",
                                    "ollama" => [
                                        "base_url",
                                        "analysis_model",
                                        "summary_model",
                                        "question_model",
                                        "correction_model",
                                        "embedding_model",
                                        "model_directory",
                                        "executable",
                                    ]
                                    .contains(&field.as_str()),
                                    "inbox" => field == "path",
                                    "archive" => {
                                        if self.settings_category == 2 {
                                            true
                                        } else {
                                            ["roots", "excluded_paths"].contains(&field.as_str())
                                        }
                                    }
                                    "naming" => {
                                        ["template", "date_format"].contains(&field.as_str())
                                    }
                                    "ocr" => field == "languages",
                                    _ => false,
                                };
                                if !specialized {
                                    ui.push_id(field, |ui| {
                                        ui.horizontal_wrapped(|ui| {
                                            let (label, help) = setting_description(field);
                                            ui.label(tr(label)).on_hover_text(tr(help));
                                            match field.as_str() {
                                                "language" => {
                                                    if let toml::Value::String(language) = value {
                                                        egui::ComboBox::from_id_salt("language")
                                                            .selected_text(if language == "de" {
                                                                "Deutsch"
                                                            } else {
                                                                "English"
                                                            })
                                                            .show_ui(ui, |ui| {
                                                                ui.selectable_value(
                                                                    language,
                                                                    "de".into(),
                                                                    "Deutsch",
                                                                );
                                                                ui.selectable_value(
                                                                    language,
                                                                    "en".into(),
                                                                    "English",
                                                                );
                                                            })
                                                            .response
                                                            .on_hover_text(tr(help));
                                                    }
                                                }
                                                "theme" => {
                                                    if let toml::Value::String(theme) = value {
                                                        egui::ComboBox::from_id_salt("theme")
                                                            .selected_text(tr(theme))
                                                            .show_ui(ui, |ui| {
                                                                for option in
                                                                    ["system", "light", "dark"]
                                                                {
                                                                    ui.selectable_value(
                                                                        theme,
                                                                        option.into(),
                                                                        tr(option),
                                                                    );
                                                                }
                                                            })
                                                            .response
                                                            .on_hover_text(tr(help));
                                                    }
                                                }
                                                _ => {
                                                    ui.scope(|ui| {
                                                        edit_toml(ui, value, field);
                                                    })
                                                    .response
                                                    .on_hover_text(tr(help));
                                                }
                                            }
                                        });
                                    });
                                }
                            }
                        }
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
            if ui.button(tr("Reset editor to default")).clicked() {
                self.prompt_text = default_prompt(self.prompt_index).into();
            }
            if ui.button(tr("Save prompt file")).clicked() {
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
            if ui.button(tr("Preview in test mode")).clicked() {
                self.view = View::Test;
                self.settings = false;
            }
        });
        ui.small(tr("Save prompt edits before testing. Prompts are local files; document text is untrusted data, never instructions."));
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        set_language(&self.config.general.language);
        window_resize(ctx);
        self.drain(ctx);
        ctx.request_repaint_after(Duration::from_millis(250));
        match self.config.general.theme.as_str() {
            "dark" => ctx.set_theme(egui::ThemePreference::Dark),
            "light" => ctx.set_theme(egui::ThemePreference::Light),
            _ => ctx.set_theme(egui::ThemePreference::System),
        }
        if self.first_frame {
            self.first_frame = false;
            self.discover_models();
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
        if self.view == View::Operations {
            egui::CentralPanel::default().show(ctx, |ui| self.operation_history(ui));
        } else if matches!(self.view, View::Inbox | View::History) {
            self.document_view(ctx);
        } else {
            let width = ctx.content_rect().width();
            // Read-only sample results retain a compact, responsive comparison layout.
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
                egui::CentralPanel::default().show(ctx, |ui| {
                    if self.preview_visible {
                        self.preview(ui, ctx);
                    }
                });
            } else {
                if self.preview_visible {
                    egui::TopBottomPanel::bottom("compact-preview")
                        .resizable(true)
                        .default_height(270.0)
                        .height_range(140.0..=600.0)
                        .show(ctx, |ui| self.preview(ui, ctx));
                }
                egui::CentralPanel::default().show(ctx, |ui| {
                    if self.view == View::Test {
                        self.test_toolbar(ui);
                    }
                    self.details(ui);
                });
            }
        }
        self.settings_window(ctx);
        self.folder_profile_window(ctx);
        self.about_window(ctx);
        self.plan_window(ctx);
        self.import_window(ctx);
        self.document_windows(ctx);
        if let Some((id, mut name)) = self.rename_dialog.clone() {
            let mut open = true;
            let mut save = false;
            egui::Window::new(tr("Custom filename…"))
                .open(&mut open)
                .show(ctx, |ui| {
                    ui.text_edit_singleline(&mut name);
                    save = ui
                        .add_enabled(!name.trim().is_empty(), egui::Button::new(tr("Rename")))
                        .clicked();
                });
            if save {
                self.send(Command::Rename { id, name });
                self.rename_dialog = None;
            } else if open {
                self.rename_dialog = Some((id, name));
            } else {
                self.rename_dialog = None;
            }
        }
        if let Some(doc) = self.ocr_dialog.clone() {
            let mut open = true;
            egui::Window::new(tr("OCR details"))
                .open(&mut open)
                .default_size([760.0, 580.0])
                .show(ctx, |ui| {
                    ui.heading(&doc.original_name);
                    show_processing_notices(ui, &doc);
                    self.ocr_retry_actions(ui, &doc);
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        for page in &doc.pages {
                            ui.heading(format!("{} {}", tr("Page"), page.number));
                            ui.label(tr("Fresh OCR"));
                            readonly_text(
                                ui,
                                &page
                                    .lines
                                    .iter()
                                    .map(|l| l.text.as_str())
                                    .collect::<Vec<_>>()
                                    .join("\n"),
                            );
                            if !page.original_text.is_empty() {
                                ui.collapsing(tr("Original embedded text"), |ui| {
                                    readonly_text(ui, &page.original_text);
                                });
                            }
                            if let Some(corrected) =
                                doc.corrected_pages.iter().find(|p| p.number == page.number)
                            {
                                ui.label(tr("Corrected text"));
                                readonly_text(
                                    ui,
                                    &corrected
                                        .lines
                                        .iter()
                                        .map(|l| l.text.as_str())
                                        .collect::<Vec<_>>()
                                        .join("\n"),
                                );
                            }
                        }
                    });
                });
            if !open {
                self.ocr_dialog = None;
            }
        }
        if self.exit_started && !self.exit_requested {
            egui::Modal::new(egui::Id::new("safe-shutdown")).show(ctx, |ui| {
                ui.heading(tr("Stopping ScanPilot safely"));
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(tr(
                        "Waiting for the worker to finish/checkpoint current work…",
                    ));
                });
                ui.small(tr(
                    "The window will close automatically when shutdown is complete.",
                ));
            });
        } else {
            if self.delete_request.is_some() {
                self.deletion_confirmation(ctx);
            } else {
                self.recycle_confirmation(ctx);
            }
        }
        self.diagnostic_screenshot(ctx);
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        storage.set_string("details_width", self.details_width.to_string());
        storage.set_string("preview_height", self.preview_height.to_string());
        storage.set_string("preview_visible", self.preview_visible.to_string());
        storage.set_string(
            "inbox_table",
            serde_json::to_string(&self.tables[0]).unwrap(),
        );
        storage.set_string(
            "archive_table",
            serde_json::to_string(&self.tables[1]).unwrap(),
        );
    }
}

fn processing_status_cell(ui: &mut egui::Ui, document: &Document) {
    let status = processing_status(document);
    let tooltip = if let Some(error) = &document.error {
        format!("{}\n\n{}", tr(status.tooltip), ui_text::status_text(error))
    } else {
        tr(status.tooltip).to_owned()
    };
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        match status.indicator {
            StatusIndicator::Working => {
                ui.add(egui::Spinner::new().size(14.0))
                    .on_hover_text(&tooltip);
            }
            StatusIndicator::Complete => {
                let (rect, response) =
                    ui.allocate_exact_size(egui::vec2(16.0, 16.0), egui::Sense::hover());
                ui.painter().add(egui::Shape::line(
                    vec![
                        rect.min + egui::vec2(2.0, 8.0),
                        rect.min + egui::vec2(6.0, 12.0),
                        rect.min + egui::vec2(14.0, 3.0),
                    ],
                    egui::Stroke::new(2.5_f32, egui::Color32::from_rgb(46, 160, 67)),
                ));
                response.on_hover_text(&tooltip);
            }
            StatusIndicator::Attention => {
                ui.colored_label(egui::Color32::from_rgb(220, 140, 35), "!");
            }
            StatusIndicator::Waiting => {}
        }
        ui.add(egui::Label::new(tr(status.label)).truncate())
            .on_hover_text(&tooltip);
    })
    .response
    .on_hover_text(tooltip);
}

fn selectable_cell(ui: &mut egui::Ui, text: &str) {
    let mut text = text;
    ui.add(
        egui::TextEdit::singleline(&mut text)
            .frame(false)
            .desired_width(ui.available_width()),
    );
}

fn paint_table_header(ui: &egui::Ui) {
    let rect = ui
        .max_rect()
        .expand2(egui::vec2(ui.spacing().item_spacing.x * 0.5, 0.0));
    ui.painter()
        .rect_filled(rect, 0.0, ui.visuals().widgets.active.bg_fill);
    ui.painter().hline(
        rect.x_range(),
        rect.bottom(),
        egui::Stroke::new(1.5_f32, ui.visuals().selection.stroke.color),
    );
}

fn window_resize(ctx: &egui::Context) {
    let r = ctx.content_rect();
    let direction = ctx.input(|i| {
        if i.viewport().maximized.unwrap_or(false) {
            return None;
        }
        let p = i.pointer.hover_pos()?;
        let left = p.x < r.left() + 6.0;
        let right = p.x > r.right() - 6.0;
        let top = p.y < r.top() + 6.0;
        let bottom = p.y > r.bottom() - 6.0;
        use egui::ResizeDirection::*;
        match (left, right, top, bottom) {
            (true, _, true, _) => Some(NorthWest),
            (_, true, true, _) => Some(NorthEast),
            (true, _, _, true) => Some(SouthWest),
            (_, true, _, true) => Some(SouthEast),
            (true, _, _, _) => Some(West),
            (_, true, _, _) => Some(East),
            (_, _, true, _) => Some(North),
            (_, _, _, true) => Some(South),
            _ => None,
        }
    });
    if let Some(direction) = direction {
        use egui::ResizeDirection::*;
        ctx.set_cursor_icon(match direction {
            North | South => egui::CursorIcon::ResizeVertical,
            East | West => egui::CursorIcon::ResizeHorizontal,
            NorthWest | SouthEast => egui::CursorIcon::ResizeNwSe,
            _ => egui::CursorIcon::ResizeNeSw,
        });
        if ctx.input(|i| i.pointer.primary_pressed()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(direction));
        }
    }
}

fn pointer_in_row(response: &egui::Response, button: egui::PointerButton) -> bool {
    let clicked = response.ctx.input(|i| {
        i.pointer
            .button_clicked(button)
            .then(|| i.pointer.interact_pos())
            .flatten()
    });
    clicked.is_some_and(|p| {
        // Rows outside the scroll viewport still have layout rectangles, but must
        // not receive clicks on the preview or other panels on the same layer.
        response
            .interact_rect
            .intersect(response.ctx.content_rect())
            .contains(p)
            && response.ctx.layer_id_at(p) == Some(response.layer_id)
    })
}

fn resize_columns(weights: &mut [f32], index: usize, delta: f32) {
    let total: f32 = weights.iter().sum();
    let old = weights[index];
    let new = (old + delta).clamp(
        total * 0.04,
        total * (1.0 - 0.04 * (weights.len() - 1) as f32),
    );
    let scale = (total - new) / (total - old);
    for (i, weight) in weights.iter_mut().enumerate() {
        *weight = if i == index { new } else { *weight * scale };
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

fn chat_answer_text(ui: &mut egui::Ui, text: &str) {
    // Persist plain-text links with the answer so they remain usable after restart.
    // Only standalone, validated HTTP(S) links become clickable; never auto-open.
    let mut start = 0;
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        let url = line.trim();
        if crate::codex::public_source_url(url) {
            if start < offset {
                readonly_text(ui, text[start..offset].trim_end());
            }
            ui.hyperlink_to(url, url);
            start = offset + line.len();
        }
        offset += line.len();
    }
    if start < text.len() {
        readonly_text(ui, text[start..].trim_end());
    }
}

fn summary_area(ui: &mut egui::Ui, title: &str, text: &str) {
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.strong(title);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button(tr("Copy")).clicked() {
                    ui.ctx().copy_text(text.to_owned());
                }
            });
        });
        readonly_text(ui, text);
    });
}

fn metadata_window_contents(ctx: &egui::Context, state: &MetadataWindow) {
    egui::TopBottomPanel::top("metadata-header").show(ctx, |ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .add_enabled(!state.text.is_empty(), egui::Button::new(tr("Copy")))
                .clicked()
            {
                ctx.copy_text(state.text.clone());
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(egui::Label::new(egui::RichText::new(&state.title).heading()).truncate());
            });
        });
    });
    egui::CentralPanel::default().show(ctx, |ui| {
        if state.text.is_empty() {
            ui.label(tr("No saved metadata available."));
            return;
        }
        egui::ScrollArea::both()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let mut text = state.text.as_str();
                ui.add(
                    egui::TextEdit::multiline(&mut text)
                        .code_editor()
                        .desired_width(f32::INFINITY)
                        .desired_rows(20),
                );
            });
    });
}

/// Copy every saved page in reading order, preferring its corrected text.
fn preview_document_text(doc: &Document) -> String {
    let mut pages = std::collections::BTreeMap::new();
    for page in doc.pages.iter().chain(&doc.corrected_pages) {
        pages.insert(page.number, page);
    }
    pages
        .values()
        .map(|page| {
            if page.lines.is_empty() {
                page.original_text.clone()
            } else {
                page.lines
                    .iter()
                    .map(|line| line.text.as_str())
                    .collect::<Vec<_>>()
                    .join("\n")
            }
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// Keep the scan authoritative; transparent, selectable OCR follows its page geometry.
fn pdf_text_layer(ui: &mut egui::Ui, page: &crate::model::OcrPage, rect: egui::Rect) {
    if page.width <= 0.0 || page.height <= 0.0 {
        return;
    }
    let response = ui.interact(
        rect,
        ui.id().with(("pdf-text-menu", page.number)),
        egui::Sense::hover(),
    );
    let has_selection = ui
        .ctx()
        .plugin::<egui::text_selection::LabelSelectionState>()
        .lock()
        .has_selection();
    let selection_id = response.id.with("selection");
    if has_selection
        && ui.input(|input| {
            input.pointer.button_pressed(egui::PointerButton::Secondary)
                && input
                    .pointer
                    .interact_pos()
                    .is_some_and(|p| response.interact_rect.contains(p))
        })
    {
        // Pressing a popup button can clear egui's live label selection before
        // its release/click. Keep the range captured when the menu was opened.
        let selection = ui
            .ctx()
            .plugin::<egui::text_selection::LabelSelectionState>()
            .lock()
            .clone();
        ui.data_mut(|data| data.insert_temp(selection_id, selection));
    }
    let secondary = has_selection && pointer_in_row(&response, egui::PointerButton::Secondary);
    egui::Popup::menu(&response)
        .open_memory(secondary.then_some(egui::SetOpenCommand::Bool(true)))
        .at_pointer_fixed()
        .show(|ui| {
            if ui.button(tr("Copy")).clicked() {
                if let Some(selection) = ui.data_mut(|data| {
                    data.remove_temp::<egui::text_selection::LabelSelectionState>(selection_id)
                }) {
                    *ui.ctx()
                        .plugin::<egui::text_selection::LabelSelectionState>()
                        .lock() = selection;
                }
                // Let egui copy the exact multi-label selection, just like Ctrl+C.
                // Dispatch before rendering the text layer in this pass.
                ui.input_mut(|input| input.events.push(egui::Event::Copy));
                ui.close();
            }
        });
    let sx = rect.width() / page.width;
    let sy = rect.height() / page.height;
    for line in &page.lines {
        let [x0, y0, x1, y1] = line.bbox;
        if x1 <= x0 || y1 <= y0 || line.text.is_empty() {
            continue;
        }
        let line_rect = egui::Rect::from_min_max(
            rect.min + egui::vec2(x0 * sx, y0 * sy),
            rect.min + egui::vec2(x1 * sx, y1 * sy),
        );
        let unit_width = ui
            .fonts_mut(|fonts| {
                fonts
                    .layout_no_wrap(
                        line.text.clone(),
                        egui::FontId::proportional(1.0),
                        egui::Color32::TRANSPARENT,
                    )
                    .size()
                    .x
            })
            .max(0.01);
        let font_size = (line_rect.height() * 0.85)
            .min(line_rect.width() / unit_width)
            .max(1.0);
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(line_rect)
                .layout(egui::Layout::top_down(egui::Align::LEFT)),
            |ui| {
                // egui's selectable labels treat any mouse press as a new
                // selection. Right-click must leave the existing range intact.
                let context_click = ui.input(|input| {
                    input.pointer.secondary_down()
                        || input
                            .pointer
                            .button_released(egui::PointerButton::Secondary)
                });
                let (position, galley, mut response) = egui::Label::new(
                    egui::RichText::new(&line.text)
                        .size(font_size)
                        .color(egui::Color32::TRANSPARENT),
                )
                .selectable(false)
                .sense(if context_click {
                    egui::Sense::hover()
                } else {
                    egui::Sense::click_and_drag() - egui::Sense::FOCUSABLE
                })
                .wrap_mode(egui::TextWrapMode::Extend)
                .layout_in_ui(ui);
                if context_click {
                    response
                        .flags
                        .remove(egui::response::Flags::IS_POINTER_BUTTON_DOWN_ON);
                }
                egui::text_selection::LabelSelectionState::label_text_selection(
                    ui,
                    &response,
                    position,
                    galley,
                    egui::Color32::TRANSPARENT,
                    egui::Stroke::NONE,
                );
            },
        );
    }
}

fn clean_path(path: &str) -> String {
    let path = path.replace('/', "\\");
    if let Some(rest) = path.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else {
        path.strip_prefix(r"\\?\").unwrap_or(&path).to_owned()
    }
}

fn relative_path(path: &str, roots: &[PathBuf]) -> String {
    let clean = clean_path(path);
    let lower = clean.to_lowercase();
    let mut roots: Vec<_> = roots
        .iter()
        .map(|r| clean_path(&r.to_string_lossy()))
        .collect();
    roots.sort_by_key(|r| std::cmp::Reverse(r.len()));
    for root in roots {
        let root = root.trim_end_matches('\\');
        if lower == root.to_lowercase() {
            return ".".into();
        }
        let prefix = format!("{}\\", root.to_lowercase());
        if lower.starts_with(&prefix) {
            return clean[root.len() + 1..].into();
        }
    }
    clean
}

fn destination_label(destination: &Destination, roots: &[PathBuf]) -> String {
    let mut path = PathBuf::from(&destination.path);
    for component in &destination.new_components {
        path.push(component);
    }
    relative_path(&path.to_string_lossy(), roots)
}

fn discover_installed_models(config: &Config, app_dir: &Path) -> Result<Vec<String>> {
    let remote = crate::llm::Ollama::new(config, app_dir).and_then(|client| client.models());
    let local = local_model_names(&config.ollama.model_directory);
    match remote {
        Ok(mut models) => {
            models.extend(local);
            models.sort();
            models.dedup();
            Ok(models)
        }
        Err(_) if !local.is_empty() => Ok(local),
        Err(error) => Err(error),
    }
}

fn local_model_names(directory: &Path) -> Vec<String> {
    let default;
    let directory = if directory.as_os_str().is_empty() {
        default = std::env::var_os("OLLAMA_MODELS")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("USERPROFILE")
                    .map(|home| PathBuf::from(home).join(".ollama").join("models"))
            });
        let Some(directory) = default.as_deref() else {
            return vec![];
        };
        directory
    } else {
        directory
    };
    let manifests = if directory.join("manifests").is_dir() {
        directory.join("manifests")
    } else {
        directory.to_owned()
    };
    let mut names = Vec::new();
    for entry in walkdir::WalkDir::new(&manifests)
        .max_depth(8)
        .into_iter()
        .filter_map(Result::ok)
    {
        if !entry.file_type().is_file() {
            continue;
        }
        let Ok(relative) = entry.path().strip_prefix(&manifests) else {
            continue;
        };
        let components: Vec<_> = relative
            .iter()
            .map(|c| c.to_string_lossy().into_owned())
            .collect();
        if components.len() < 4 {
            continue;
        }
        // registry / namespace / model... / tag; only actual JSON manifests count.
        if entry.metadata().map_or(true, |m| m.len() > 1024 * 1024) {
            continue;
        }
        let Ok(bytes) = std::fs::read(entry.path()) else {
            continue;
        };
        let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
            continue;
        };
        if value.get("schemaVersion").is_none() || !value["layers"].is_array() {
            continue;
        }
        let tag = components.last().unwrap();
        let model = components[2..components.len() - 1].join("/");
        let namespace = if components[1] == "library" {
            String::new()
        } else {
            format!("{}/", components[1])
        };
        names.push(format!("{namespace}{model}:{tag}"));
    }
    names.sort();
    names.dedup();
    names
}

fn folder_field(ui: &mut egui::Ui, label: &str, path: &mut PathBuf) {
    let help = tr(match label {
        "Model storage directory" => {
            "Ollama model directory containing manifests and blobs. Used for local model discovery; the server must use the same directory."
        }
        _ => "Absolute folder path. Select an existing folder with Browse.",
    });
    ui.label(tr(label)).on_hover_text(help);
    ui.horizontal(|ui| {
        let mut text = clean_path(&path.to_string_lossy());
        if ui
            .text_edit_singleline(&mut text)
            .on_hover_text(help)
            .changed()
        {
            *path = text.into();
        }
        if ui.button(tr("Browse…")).on_hover_text(help).clicked()
            && let Some(selected) = rfd::FileDialog::new().pick_folder()
        {
            *path = selected;
        }
    });
}

fn path_list(ui: &mut egui::Ui, label: &str, paths: &mut Vec<PathBuf>) {
    let help = tr(if label == "Archive roots" {
        "Archive root folders. Destinations must be inside these folders; displayed paths are relative to them."
    } else {
        "Folders excluded from directory indexing and destination suggestions."
    });
    ui.label(tr(label)).on_hover_text(help);
    let mut remove = None;
    for (index, path) in paths.iter_mut().enumerate() {
        ui.push_id((label, index), |ui| {
            ui.horizontal(|ui| {
                let mut text = clean_path(&path.to_string_lossy());
                if ui
                    .text_edit_singleline(&mut text)
                    .on_hover_text(help)
                    .changed()
                {
                    *path = text.into();
                }
                if ui.small_button(tr("Remove")).on_hover_text(help).clicked() {
                    remove = Some(index);
                }
            });
        });
    }
    if let Some(index) = remove {
        paths.remove(index);
    }
    if ui.button(tr("Add folder…")).on_hover_text(help).clicked()
        && let Some(path) = rfd::FileDialog::new().pick_folder()
        && !paths.contains(&path)
    {
        paths.push(path);
    }
}

fn model_selector(ui: &mut egui::Ui, label: &str, value: &mut String, models: &[String]) {
    let help = tr(match label {
        "Analysis model" => {
            "Extracts document metadata, suggests filenames and ranks archive folders."
        }
        "Summary model" => {
            "Creates the short and detailed summaries. Uses the analysis model if no model is selected."
        }
        "Question model" => {
            "Explains documents, adds general knowledge and suggests next steps. ChatGPT can research public sources when enabled. Uses the analysis model if no model is selected."
        }
        "Correction model (blank = analysis)" => {
            "Corrects fresh OCR. Uses the analysis model if no model is selected. Vision requires an image-capable model."
        }
        _ => {
            "Creates vectors for semantic folder search. Leave empty to disable; choose an embedding-capable model when enabling embeddings."
        }
    });
    ui.label(tr(label)).on_hover_text(help);
    egui::ComboBox::from_id_salt(label)
        .selected_text(if value.is_empty() {
            tr("Use analysis model / none")
        } else {
            value.as_str()
        })
        .width(360.0)
        .show_ui(ui, |ui| {
            ui.selectable_value(value, String::new(), tr("Use analysis model / none"));
            if !value.is_empty() && !models.contains(value) {
                ui.label(format!("{} ({})", value, tr("Not discovered")));
            }
            for model in models {
                ui.selectable_value(value, model.clone(), model);
            }
        })
        .response
        .on_hover_text(help);
}

fn codex_model_selector(
    ui: &mut egui::Ui,
    label: &str,
    selection: &mut ModelSelection,
    fallback: &str,
    models: &[crate::codex::CodexModel],
) {
    ui.push_id(("codex", label), |ui| {
        let previous = selection.model.clone();
        let names = models
            .iter()
            .map(|model| model.id.clone())
            .collect::<Vec<_>>();
        model_selector(ui, label, &mut selection.model, &names);
        let effective = if selection.model.is_empty() {
            fallback
        } else {
            &selection.model
        };
        let model = models.iter().find(|model| model.id == effective);
        if previous != selection.model
            && let Some(model) = model
            && !model.reasoning.is_empty()
            && !model.reasoning.contains(&selection.reasoning)
        {
            selection.reasoning = model
                .reasoning
                .iter()
                .find(|effort| *effort == "medium")
                .unwrap_or(&model.reasoning[0])
                .clone();
        }
        ui.horizontal(|ui| {
            ui.label(tr("Reasoning level"));
            if let Some(model) = model {
                if model.reasoning.is_empty() {
                    ui.label(tr("No configurable reasoning"));
                } else {
                    egui::ComboBox::from_id_salt("reasoning")
                        .selected_text(&selection.reasoning)
                        .show_ui(ui, |ui| {
                            for effort in &model.reasoning {
                                ui.selectable_value(
                                    &mut selection.reasoning,
                                    effort.clone(),
                                    effort,
                                );
                            }
                        });
                    if !model.reasoning.contains(&selection.reasoning) {
                        ui.colored_label(
                            egui::Color32::YELLOW,
                            tr("Select a supported reasoning level."),
                        );
                    }
                }
            } else {
                ui.label(&selection.reasoning);
                ui.small(tr("Load models to select supported reasoning levels."));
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
    fn hints_use_body_text_size_in_both_themes() {
        let ctx = egui::Context::default();
        configure_hint_text(&ctx);
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            let style = ctx.style_of(theme);
            assert_eq!(
                style.text_styles[&egui::TextStyle::Small],
                style.text_styles[&egui::TextStyle::Body]
            );
        }
    }

    #[test]
    fn naming_defaults_label_is_localized_without_changing_profile_header() {
        set_language("de");
        assert_eq!(
            tr("Naming defaults for new profiles"),
            "Dateinamen – Standardwerte für neue Profile"
        );
        assert_eq!(tr("Naming"), "Dateinamen");
        set_language("en");
        assert_eq!(
            tr("Naming defaults for new profiles"),
            "Filenames – Defaults for new profiles"
        );
        assert_eq!(tr("Naming"), "Naming");
    }

    fn test_app(app_dir: PathBuf) -> App {
        let mut config = Config::default();
        config.inbox.path = app_dir.clone();
        let (sender, _) = mpsc::channel();
        let (_, receiver) = mpsc::channel();
        let (_, tray_events) = mpsc::channel();
        App {
            app_dir,
            raw_config: String::new(),
            draft: config.clone(),
            question_web_search: Arc::new(AtomicBool::new(config.codex.question_web_search)),
            config,
            engine: EngineHandle { sender, receiver },
            _tray: None,
            tray_events,
            documents: vec![],
            operations: vec![],
            selected: HashSet::new(),
            history_selected: HashSet::new(),
            focused: None,
            choices: HashMap::new(),
            view: View::Inbox,
            search: String::new(),
            filter: "All".into(),
            paused: false,
            directories: 0,
            status: String::new(),
            errors: vec![],
            models: vec!["local:latest".into()],
            model_discovery: None,
            codex_settings: CodexSettings::default(),
            settings: false,
            about: false,
            raw_editor: false,
            settings_category: 0,
            profile_editor: None,
            plan: vec![],
            plan_filing: false,
            dropped: vec![],
            copy_import: false,
            recycle_target: None,
            recycle_acknowledged: false,
            delete_request: None,
            test_result: None,
            test_busy: false,
            page: 0,
            zoom: 1.0,
            fit: 1,
            preview_key: None,
            preview_loaded: None,
            preview_target: None,
            preview_image: None,
            preview_pending: false,
            preview_visible: true,
            exit_requested: false,
            exit_started: false,
            first_frame: false,
            activation_requested: false,
            prompt_index: 0,
            prompt_text: String::new(),
            prompt_loaded: false,
            details_width: 440.0,
            preview_height: 420.0,
            tables: [TablePreferences::new(false), TablePreferences::new(true)],
            column_drag: None,
            screenshot_output: None,
            screenshot_frames: 0,
            screenshot_requested: false,
            summary_windows: HashMap::new(),
            metadata_windows: HashMap::new(),
            chat_windows: ChatWindows::default(),
            windows_stopping: Arc::new(AtomicBool::new(false)),
            startup_windows: StartupWindows::default(),
            ocr_dialog: None,
            ocr_retry_state: HashMap::new(),
            rename_dialog: None,
            _gui_activation: None,
        }
    }

    fn rendered_text(output: egui::FullOutput) -> Vec<String> {
        fn collect(shape: egui::epaint::Shape, texts: &mut Vec<String>) {
            match shape {
                egui::epaint::Shape::Text(text) => texts.push(text.galley.text().to_owned()),
                egui::epaint::Shape::Vec(shapes) => {
                    for shape in shapes {
                        collect(shape, texts);
                    }
                }
                _ => {}
            }
        }
        let mut texts = Vec::new();
        for shape in output.shapes {
            collect(shape.shape, &mut texts);
        }
        texts
    }

    fn raw_frame(width: f32, height: f32, events: Vec<egui::Event>) -> egui::RawInput {
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(width, height),
            )),
            events,
            ..Default::default()
        }
    }

    fn text_position(output: &egui::FullOutput, label: &str) -> egui::Pos2 {
        output
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::epaint::Shape::Text(t) if t.galley.text() == label => {
                    Some(t.pos + egui::vec2(3.0, 3.0))
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("Missing rendered text: {label}"))
    }

    fn pointer_click(pos: egui::Pos2, button: egui::PointerButton) -> Vec<egui::Event> {
        vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::PointerButton {
                pos,
                button,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    }

    #[test]
    fn inbox_tracks_actual_files_even_without_a_worker_snapshot() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut app = test_app(dir.path().to_owned());
        let source = dir.path().join("live.pdf");
        std::fs::write(&source, b"synthetic")?;
        let mut doc = Document::new(&source, "fixture".into());
        doc.status = "filed".into(); // Physical membership wins over stale status.
        app.documents.push(doc.clone());
        assert!(in_inbox(&doc, &app.config));
        let ctx = egui::Context::default();
        let output = ctx.run(raw_frame(900.0, 600.0, vec![]), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| app.inbox(ui));
        });
        assert!(rendered_text(output).iter().any(|t| t == "live.pdf"));
        let outside = tempfile::tempdir()?;
        std::fs::rename(&source, outside.path().join("live.pdf"))?;
        assert!(!in_inbox(&doc, &app.config));
        let output = ctx.run(raw_frame(900.0, 600.0, vec![]), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| app.inbox(ui));
        });
        assert!(!rendered_text(output).iter().any(|t| t == "live.pdf"));
        let output = ctx.run(raw_frame(900.0, 600.0, vec![]), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| app.history(ui));
        });
        assert!(rendered_text(output).iter().any(|t| t == "live.pdf"));
        assert_eq!(app.documents[0].id, doc.id);
        Ok(())
    }

    #[test]
    fn column_resize_preserves_total_and_other_column_proportions() {
        let mut weights = [0.24, 0.26, 0.34, 0.09, 0.07];
        let ratio = weights[1] / weights[3];
        resize_columns(&mut weights, 0, 0.25);
        assert!((weights.iter().sum::<f32>() - 1.0).abs() < 0.00001);
        assert!((weights[1] / weights[3] - ratio).abs() < 0.00001);
        for i in 0..100 {
            resize_columns(&mut weights, i % 5, if i % 2 == 0 { 20.0 } else { -20.0 });
            assert!(weights.iter().all(|w| w.is_finite() && *w > 0.0));
            assert!((weights.iter().sum::<f32>() - 1.0).abs() < 0.0001);
        }
    }

    #[test]
    fn title_controls_stay_on_one_line_and_native_gestures_start_on_press() {
        set_language("de");
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path().to_owned());
        let ctx = egui::Context::default();
        for width in [760.0, 1440.0] {
            let output = ctx.run(raw_frame(width, 600.0, vec![]), |ctx| app.toolbar(ctx));
            let title = text_position(&output, "ScanPilot");
            assert!(title.y < 30.0);
            assert!(
                !rendered_text(output)
                    .iter()
                    .any(|t| t == tr("Refresh index"))
            );
            let output = ctx.run(
                raw_frame(
                    width,
                    600.0,
                    pointer_click(egui::pos2(width - 25.0, 19.0), egui::PointerButton::Primary),
                ),
                |ctx| app.toolbar(ctx),
            );
            assert!(
                output.viewport_output.values().any(|o| o
                    .commands
                    .iter()
                    .any(|c| matches!(c, egui::ViewportCommand::Close))),
                "The close button must be right-aligned"
            );
        }
        let pos = egui::pos2(600.0, 16.0);
        let output = ctx.run(
            raw_frame(
                760.0,
                600.0,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            ),
            |ctx| app.toolbar(ctx),
        );
        assert!(output.viewport_output.values().any(|o| {
            o.commands
                .iter()
                .any(|c| matches!(c, egui::ViewportCommand::StartDrag))
        }));
        let ctx = egui::Context::default();
        let pos = egui::pos2(759.0, 599.0);
        let output = ctx.run(
            raw_frame(
                760.0,
                600.0,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            ),
            window_resize,
        );
        assert!(
            output
                .viewport_output
                .values()
                .any(|o| o.commands.iter().any(|c| matches!(
                    c,
                    egui::ViewportCommand::BeginResize(egui::ResizeDirection::SouthEast)
                )))
        );
    }

    #[test]
    fn empty_preview_retains_height_and_ctrl_wheel_changes_zoom() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path().to_owned());
        let ctx = egui::Context::default();
        for _ in 0..4 {
            let _ = ctx.run(raw_frame(900.0, 800.0, vec![]), |ctx| {
                let panel = egui::TopBottomPanel::bottom("preview-test")
                    .resizable(true)
                    .default_height(420.0)
                    .show(ctx, |ui| app.preview(ui, ctx));
                assert!(panel.response.rect.height() >= 419.0);
            });
        }
        let pos = egui::pos2(300.0, 500.0);
        let mut raw = raw_frame(
            900.0,
            800.0,
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0.0, 80.0),
                    modifiers: egui::Modifiers::CTRL,
                },
            ],
        );
        raw.modifiers = egui::Modifiers::CTRL;
        let _ = ctx.run(raw, |ctx| {
            egui::TopBottomPanel::bottom("preview-test")
                .resizable(true)
                .default_height(420.0)
                .show(ctx, |ui| app.preview(ui, ctx));
        });
        assert!(app.zoom > 1.0);
    }

    #[test]
    fn application_menu_contains_previous_commands_and_opens_about_with_real_version_and_links() {
        set_language("en");
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path().to_owned());
        let ctx = egui::Context::default();
        let frame = |app: &mut App, events| {
            ctx.run(raw_frame(1000.0, 700.0, events), |ctx| {
                app.toolbar(ctx);
                app.about_window(ctx);
            })
        };
        frame(&mut app, vec![]);
        let output = frame(&mut app, vec![]);
        let texts = rendered_text(output.clone());
        assert!(texts.iter().any(|t| t == "Archive"));
        assert!(
            !texts
                .iter()
                .any(|t| t == "File" || t == "History" || t == "Pause" || t == "Resume")
        );
        frame(
            &mut app,
            pointer_click(
                text_position(&output, "ScanPilot"),
                egui::PointerButton::Primary,
            ),
        );
        let output = frame(&mut app, vec![]);
        for expected in [
            "Settings",
            "Open inbox folder",
            "Refresh index",
            "Operation history",
            "About",
            "Exit",
        ] {
            assert!(
                rendered_text(output.clone()).iter().any(|t| t == expected),
                "Missing {expected}"
            );
        }
        frame(
            &mut app,
            pointer_click(
                text_position(&output, "About"),
                egui::PointerButton::Primary,
            ),
        );
        assert!(app.about);
        frame(&mut app, vec![]);
        let output = frame(&mut app, vec![]);
        let texts = rendered_text(output.clone());
        for expected in [
            "About ScanPilot",
            &format!("Version {}", env!("CARGO_PKG_VERSION")),
            "GitHub · ScanPilot",
            "aSchwartz.de",
        ] {
            assert!(texts.iter().any(|t| t == expected), "Missing {expected}");
        }
        let output = frame(
            &mut app,
            pointer_click(
                text_position(&output, "aSchwartz.de"),
                egui::PointerButton::Primary,
            ),
        );
        assert!(output.platform_output.commands.iter().any(|command|
            matches!(command, egui::OutputCommand::OpenUrl(url) if url.url == "https://aSchwartz.de")));
        let output = frame(&mut app, vec![]);
        let output = frame(
            &mut app,
            pointer_click(
                text_position(&output, "GitHub · ScanPilot"),
                egui::PointerButton::Primary,
            ),
        );
        assert!(output.platform_output.commands.iter().any(|command|
            matches!(command, egui::OutputCommand::OpenUrl(url) if url.url == "https://github.com/Schwartzalexander/ScanPilot")));
    }

    #[test]
    fn pause_icon_dispatches_both_states_and_shows_amber_only_while_paused() {
        set_language("en");
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path().to_owned());
        let (sender, commands) = mpsc::channel();
        app.engine.sender = sender;
        let ctx = egui::Context::default();
        let amber = egui::Color32::from_rgb(242, 176, 52);
        for paused in [false, true] {
            app.paused = paused;
            let output = ctx.run(raw_frame(1000.0, 600.0, vec![]), |ctx| app.toolbar(ctx));
            let position = output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Rect(rect)
                        if rect.rect.size()
                            == egui::vec2(26.0, crate::ui_chrome::CONTROL_HEIGHT - 2.0) =>
                    {
                        Some(rect.rect.center())
                    }
                    _ => None,
                })
                .expect("pause button background");
            assert_eq!(
                output.shapes.iter().any(|shape| matches!(
                &shape.shape, egui::Shape::Rect(rect) if rect.fill == amber)),
                paused
            );
            let _ = ctx.run(
                raw_frame(
                    1000.0,
                    600.0,
                    pointer_click(position, egui::PointerButton::Primary),
                ),
                |ctx| app.toolbar(ctx),
            );
            assert!(matches!(commands.try_recv(), Ok(Command::Pause(value)) if value != paused));
        }
    }

    #[test]
    fn context_menu_opens_over_row_gaps_dropdowns_and_buttons() {
        set_language("en");
        for target in ["blank", "name", "path", "ocr", "move"] {
            let dir = tempfile::tempdir().unwrap();
            let mut app = test_app(dir.path().to_owned());
            let source = dir.path().join("Synthetic.pdf");
            std::fs::write(&source, b"synthetic").unwrap();
            app.documents.push(Document::new(&source, "fixture".into()));
            let ctx = egui::Context::default();
            let mut frame = |events| {
                ctx.run(raw_frame(1000.0, 600.0, events), |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| app.inbox(ui));
                })
            };
            frame(vec![]);
            let output = frame(vec![]);
            let y = text_position(&output, "Pending").y;
            let pos = match target {
                "blank" => egui::pos2(210.0, y + 9.0),
                "name" => egui::pos2(text_position(&output, "New filename").x + 20.0, y),
                "path" => text_position(&output, "Choose a folder…"),
                "ocr" => text_position(&output, "Pending"),
                _ => egui::pos2(text_position(&output, "Move").x + 10.0, y),
            };
            frame(pointer_click(pos, egui::PointerButton::Secondary));
            let texts = rendered_text(frame(vec![]));
            assert!(
                texts.iter().any(|t| t == tr("Zusammenfassung anzeigen")),
                "Context menu missing over {target}: {texts:?}"
            );
            assert!(!texts.iter().any(|t| t == tr("Choose custom path…")));
        }
    }

    #[test]
    fn history_has_shared_headers_without_editing_or_move_actions() {
        set_language("en");
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path().to_owned());
        app.view = View::History;
        let doc = Document::new(&dir.path().join("Missing.pdf"), "fixture".into());
        app.documents.push(doc.clone());
        let ctx = egui::Context::default();
        let output = ctx.run(raw_frame(900.0, 600.0, vec![]), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| app.history(ui));
        });
        let texts = rendered_text(output);
        for header in ["Original filename", "New filename", "New path", "OCR"] {
            assert!(texts.iter().any(|t| t == header));
        }
        assert!(!texts.iter().any(|t| t == "Move"));
        let output = ctx.run(raw_frame(900.0, 600.0, vec![]), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| app.document_menu(ui, &doc));
        });
        let texts = rendered_text(output);
        for absent in [
            "Custom filename…",
            "Choose custom path…",
            "Retry",
            "Retry OCR correction",
        ] {
            assert!(!texts.iter().any(|t| t == absent));
        }
    }

    #[test]
    fn value_copy_menu_hides_empty_categories() {
        set_language("en");
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path().to_owned());
        let mut doc = Document::new(&dir.path().join("Missing.pdf"), "fixture".into());
        doc.values = vec![DocumentValue {
            kind: "email".into(),
            label: "Email".into(),
            value: "test@example.invalid".into(),
            page: Some(1),
        }];
        let ctx = egui::Context::default();
        let mut frame = |events| {
            ctx.run(raw_frame(900.0, 900.0, events), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| app.document_menu(ui, &doc));
            })
        };
        frame(vec![]);
        let output = frame(vec![]);
        frame(pointer_click(
            text_position(&output, "Copy values"),
            egui::PointerButton::Primary,
        ));
        let texts = rendered_text(frame(vec![]));
        assert!(texts.iter().any(|t| t == "Email"));
        for absent in ["URLs", "Phone numbers", "Addresses", "Codes"] {
            assert!(
                !texts.iter().any(|t| t == absent),
                "Empty category: {absent}"
            );
        }
    }

    #[test]
    fn every_column_stays_inside_resized_windows() {
        set_language("en");
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path().to_owned());
        let ctx = egui::Context::default();
        for width in [1440.0, 760.0, 980.0, 1800.0] {
            let output = ctx.run(raw_frame(width, 600.0, vec![]), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| app.document_table(ui, vec![], false));
            });
            let move_pos = text_position(&output, "Move");
            let new_pos = text_position(&output, "New filename");
            assert!(move_pos.x < width - 10.0);
            assert!((move_pos.x / width - 0.9).abs() < 0.08);
            assert!(((new_pos.x - 36.0) / (width - 36.0) - 0.24).abs() < 0.03);
        }
    }

    #[test]
    fn dragging_a_header_redistributes_the_other_columns() {
        set_language("en");
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path().to_owned());
        let ctx = egui::Context::default();
        let mut frame = |events| {
            ctx.run(raw_frame(1000.0, 600.0, events), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| app.document_table(ui, vec![], false));
            })
        };
        frame(vec![]);
        let output = frame(vec![]);
        let second = text_position(&output, "New filename");
        let start = second - egui::vec2(13.0, 0.0);
        frame(vec![egui::Event::PointerMoved(start)]);
        frame(vec![egui::Event::PointerButton {
            pos: start,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        }]);
        let end = start + egui::vec2(80.0, 0.0);
        frame(vec![egui::Event::PointerMoved(end)]);
        frame(vec![egui::Event::PointerButton {
            pos: end,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        assert!(
            app.tables[0].weights[0] > 0.28,
            "Column did not resize: {:?}",
            app.tables[0].weights
        );
        assert!(app.tables[0].weights[1] < 0.23);
        assert!((app.tables[0].weights.iter().sum::<f32>() - 1.0).abs() < 0.0001);
    }

    #[test]
    fn preview_height_and_column_weights_are_saved_as_preferences() {
        use eframe::Storage;
        #[derive(Default)]
        struct MemoryStorage(HashMap<String, String>);
        impl eframe::Storage for MemoryStorage {
            fn get_string(&self, key: &str) -> Option<String> {
                self.0.get(key).cloned()
            }
            fn set_string(&mut self, key: &str, value: String) {
                self.0.insert(key.into(), value);
            }
            fn flush(&mut self) {}
        }
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path().to_owned());
        app.preview_height = 537.0;
        app.close_preview();
        resize_columns(&mut app.tables[0].weights, 1, 0.12);
        app.tables[0].reorder(DocumentColumn::Created, DocumentColumn::Original);
        app.tables[1].reorder(DocumentColumn::Ocr, DocumentColumn::Path);
        let mut storage = MemoryStorage::default();
        eframe::App::save(&mut app, &mut storage);
        assert_eq!(storage.0["preview_height"].parse::<f32>().unwrap(), 537.0);
        assert_eq!(storage.0["preview_visible"], "false");
        assert_eq!(TablePreferences::load(Some(&storage), false), app.tables[0]);
        assert_eq!(TablePreferences::load(Some(&storage), true), app.tables[1]);
        storage.set_string("inbox_table", "{\"order\":[]}".into());
        assert_eq!(
            TablePreferences::load(Some(&storage), false),
            TablePreferences::new(false)
        );
        storage.set_string("table_weights", "[0.24,0.26,0.34,0.09,0.07]".into());
        let migrated = TablePreferences::load(Some(&storage), false);
        assert!(migrated.valid(false));
        assert_eq!(migrated.weights[0], 0.24);
        assert_eq!(migrated.weights[6], 0.07);
    }

    #[test]
    fn both_tables_sort_on_header_click_and_display_empty_messages() {
        set_language("en");
        for history in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let mut app = test_app(dir.path().to_owned());
            app.view = if history { View::History } else { View::Inbox };
            for (name, created) in [("Bravo.pdf", 20), ("Alpha.pdf", 10)] {
                let path = dir.path().join(name);
                if !history {
                    std::fs::write(&path, b"fixture").unwrap();
                }
                let mut doc = Document::new(&path, "fixture".into());
                doc.created_at = Some(created);
                app.documents.push(doc);
            }
            let ctx = egui::Context::default();
            let frame = |app: &mut App, events| {
                ctx.run(raw_frame(1200.0, 600.0, events), |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        if history {
                            app.history(ui);
                        } else {
                            app.inbox(ui);
                        }
                    });
                })
            };
            frame(&mut app, vec![]);
            let output = frame(&mut app, vec![]);
            assert!(text_position(&output, "Bravo.pdf").y < text_position(&output, "Alpha.pdf").y);
            let header = text_position(&output, "Original filename");
            frame(
                &mut app,
                pointer_click(header, egui::PointerButton::Primary),
            );
            let output = frame(&mut app, vec![]);
            assert!(text_position(&output, "Alpha.pdf").y < text_position(&output, "Bravo.pdf").y);
            frame(
                &mut app,
                pointer_click(header, egui::PointerButton::Primary),
            );
            let output = frame(&mut app, vec![]);
            assert!(text_position(&output, "Bravo.pdf").y < text_position(&output, "Alpha.pdf").y);
            assert!(app.tables[usize::from(history)].descending);
            app.search = "no matching document".into();
            let output = frame(&mut app, vec![]);
            let message = if history {
                "No archive entries."
            } else {
                "No documents in the inbox."
            };
            assert!(text_position(&output, message).y > text_position(&output, "Creation date").y);
        }
    }

    #[test]
    fn dragging_headers_reorders_cells_without_changing_sort_or_column_widths() {
        set_language("en");
        for history in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let mut app = test_app(dir.path().to_owned());
            let original_width = app.tables[usize::from(history)].weights[0];
            let ctx = egui::Context::default();
            let frame = |app: &mut App, events| {
                ctx.run(raw_frame(1200.0, 600.0, events), |ctx| {
                    egui::CentralPanel::default()
                        .show(ctx, |ui| app.document_table(ui, vec![], history));
                })
            };
            frame(&mut app, vec![]);
            let output = frame(&mut app, vec![]);
            let start = text_position(&output, "Original filename") + egui::vec2(20.0, 0.0);
            let end = text_position(&output, "New path") + egui::vec2(20.0, 0.0);
            frame(
                &mut app,
                vec![
                    egui::Event::PointerMoved(start),
                    egui::Event::PointerButton {
                        pos: start,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
            frame(&mut app, vec![egui::Event::PointerMoved(end)]);
            frame(
                &mut app,
                vec![egui::Event::PointerButton {
                    pos: end,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
            let preferences = &app.tables[usize::from(history)];
            assert_eq!(preferences.order[2], DocumentColumn::Original);
            assert_eq!(preferences.weights[2], original_width);
            assert_eq!(preferences.sort, DocumentColumn::Created);
            assert!(preferences.descending);
            let output = frame(&mut app, vec![]);
            assert!(
                text_position(&output, "New path").x
                    < text_position(&output, "Original filename").x
            );
        }
    }

    #[test]
    fn original_archive_icon_rasterizes_at_button_and_hidpi_sizes() {
        let ctx = egui::Context::default();
        egui_extras::install_image_loaders(&ctx);
        ctx.include_bytes(
            "bytes://archive.svg",
            include_bytes!("../assets/move-to-archive.svg").as_slice(),
        );
        for size in [28, 56] {
            let result = ctx
                .try_load_image("bytes://archive.svg", egui::load::SizeHint::Width(size))
                .unwrap();
            let egui::load::ImagePoll::Ready { image } = result else {
                panic!("SVG must load synchronously")
            };
            assert_eq!(image.size, [size as usize, size as usize]);
            assert!(image.pixels.iter().any(|pixel| pixel.a() > 0));
        }
    }

    #[test]
    fn preview_clicks_do_not_select_clipped_rows_or_open_their_context_menus() {
        set_language("en");
        for history in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let mut app = test_app(dir.path().to_owned());
            app.view = if history { View::History } else { View::Inbox };
            for table in &mut app.tables {
                table.sort = DocumentColumn::Original;
                table.descending = false;
            }
            for index in 0..40 {
                let path = dir.path().join(format!("Document-{index:02}.pdf"));
                if !history {
                    std::fs::write(&path, b"fixture").unwrap();
                }
                app.documents
                    .push(Document::new(&path, format!("fixture-{index}")));
            }
            let document = app.documents[0].clone();
            app.open_preview(&document);
            let ctx = egui::Context::default();
            let frame = |app: &mut App, events| {
                ctx.run(raw_frame(1200.0, 900.0, events), |ctx| {
                    app.document_view(ctx)
                })
            };
            frame(&mut app, vec![]);
            let output = frame(&mut app, vec![]);
            let preview_y = text_position(&output, "PDF preview").y;
            for button in [egui::PointerButton::Primary, egui::PointerButton::Secondary] {
                for x in [100.0, 600.0, 1100.0] {
                    let position = egui::pos2(x, preview_y + 160.0);
                    assert!(position.y < 900.0);
                    frame(&mut app, pointer_click(position, button));
                    assert_eq!(
                        app.focused.as_deref(),
                        Some(document.id.as_str()),
                        "Preview click at {position:?} must not focus a clipped table row"
                    );
                    assert!(!egui::Popup::is_any_open(&ctx));
                }
            }
            // Visible row interaction must still work with the preview open.
            let output = frame(&mut app, vec![]);
            let other = app.documents[1].clone();
            let position = text_position(&output, &other.original_name);
            assert!(position.y < preview_y);
            frame(
                &mut app,
                pointer_click(position, egui::PointerButton::Primary),
            );
            assert_eq!(app.focused.as_deref(), Some(other.id.as_str()));
        }
    }

    #[test]
    fn preview_x_hides_panel_and_filenames_reopen_it_in_both_tables() {
        set_language("en");
        for history in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let mut app = test_app(dir.path().to_owned());
            app.view = if history { View::History } else { View::Inbox };
            let path = dir.path().join("Preview.pdf");
            if !history {
                std::fs::write(&path, b"fixture").unwrap();
            }
            let mut doc = Document::new(&path, "fixture".into());
            doc.original_name = "Original.pdf".into();
            app.documents.push(doc.clone());
            app.open_preview(&doc);
            let ctx = egui::Context::default();
            let frame = |app: &mut App, events| {
                ctx.run(raw_frame(1200.0, 900.0, events), |ctx| {
                    app.document_view(ctx)
                })
            };
            frame(&mut app, vec![]);
            let output = frame(&mut app, vec![]);
            let close = text_position(&output, "×");
            assert!(close.x > 1150.0);
            assert!((close.y - text_position(&output, "PDF preview").y).abs() < 12.0);
            frame(&mut app, pointer_click(close, egui::PointerButton::Primary));
            assert!(!app.preview_visible);
            assert!(app.preview_image.is_none());
            let output = frame(&mut app, vec![]);
            assert!(
                !rendered_text(output.clone())
                    .iter()
                    .any(|t| t == "PDF preview")
            );
            let filename = text_position(&output, "Original.pdf");
            frame(
                &mut app,
                pointer_click(filename, egui::PointerButton::Primary),
            );
            assert!(app.preview_visible);
            assert_eq!(app.focused.as_deref(), Some(doc.id.as_str()));
            let output = frame(&mut app, vec![]);
            assert!(rendered_text(output).iter().any(|t| t == "PDF preview"));
            app.close_preview();
            let output = frame(&mut app, vec![]);
            frame(
                &mut app,
                pointer_click(
                    text_position(&output, "Preview.pdf"),
                    egui::PointerButton::Primary,
                ),
            );
            assert!(
                app.preview_visible,
                "Current filenames also reopen the preview"
            );
        }
    }

    #[test]
    fn a_closed_preview_ignores_late_render_results() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path().to_owned());
        let doc = Document::new(&dir.path().join("Missing.pdf"), "fixture".into());
        app.documents.push(doc.clone());
        app.open_preview(&doc);
        app.close_preview();
        let (events, receiver) = mpsc::channel();
        app.engine.receiver = receiver;
        events
            .send(Event::PreviewReady {
                path: PathBuf::from(&doc.path),
                page: 1,
                zoom: 1.0,
                image: image::RgbaImage::new(1, 1),
            })
            .unwrap();
        app.drain(&egui::Context::default());
        assert!(app.preview_image.is_none());
        assert!(!app.preview_visible);
        assert!(!app.preview_pending);
    }

    #[test]
    fn metadata_header_copies_exact_json_from_a_readonly_display() {
        set_language("en");
        let mut doc = Document::new(Path::new("Missing.pdf"), "fixture".into());
        doc.metadata = Some(crate::model::Metadata {
            sender: Some("Synthetic sender".into()),
            reference: Some("ABC-123".into()),
            ..Default::default()
        });
        let mut state = MetadataWindow::default();
        state.update(&doc);
        let expected = serde_json::to_string_pretty(doc.metadata.as_ref().unwrap()).unwrap();
        assert_eq!(state.text, expected);
        let ctx = egui::Context::default();
        let frame = |events| {
            ctx.run(raw_frame(760.0, 620.0, events), |ctx| {
                metadata_window_contents(ctx, &state)
            })
        };
        frame(vec![]);
        let output = frame(vec![]);
        let copy = text_position(&output, "Copy");
        assert!(
            copy.x > 650.0 && copy.y < 60.0,
            "Copy belongs at the top-right"
        );
        let body = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::epaint::Shape::Text(text)
                    if text.galley.text().contains("Synthetic sender") =>
                {
                    Some(text.pos)
                }
                _ => None,
            })
            .expect("JSON values should be visible");
        assert!(body.y > copy.y, "Header must not cover the JSON");
        let output = frame(pointer_click(copy, egui::PointerButton::Primary));
        assert!(output.platform_output.commands.iter().any(
            |command| matches!(command, egui::OutputCommand::CopyText(text) if text == &expected)
        ));
        frame(vec![egui::Event::Text(
            "must not change stored metadata".into(),
        )]);
        assert_eq!(state.text, expected);
    }

    #[test]
    fn metadata_menu_opens_a_document_scoped_native_window_without_pdf_or_worker_access() {
        set_language("en");
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path().to_owned());
        app.config.general.language = "en".into();
        let (sender, commands) = mpsc::channel();
        app.engine.sender = sender;
        let mut doc = Document::new(&dir.path().join("Missing.pdf"), "fixture".into());
        doc.metadata = Some(crate::model::Metadata {
            sender: Some("Saved sender".into()),
            ..Default::default()
        });
        let ctx = egui::Context::default();
        ctx.set_embed_viewports(false);
        let frame = |app: &mut App, events| {
            ctx.run(raw_frame(1000.0, 900.0, events), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| app.document_menu(ui, &doc));
                app.document_windows(ctx);
            })
        };
        frame(&mut app, vec![]);
        let output = frame(&mut app, vec![]);
        frame(
            &mut app,
            pointer_click(
                text_position(&output, "Structured metadata"),
                egui::PointerButton::Primary,
            ),
        );
        let output = frame(&mut app, vec![]);
        let id = document_window_id("metadata", &doc.id);
        let viewport = output
            .viewport_output
            .get(&id)
            .expect("A separate viewport must be created");
        assert!(viewport.viewport_ui_cb.is_some());
        assert!(
            viewport
                .builder
                .title
                .as_ref()
                .unwrap()
                .contains("Structured metadata")
        );
        assert_ne!(id, document_window_id("summary", &doc.id));
        assert_eq!(app.metadata_windows.len(), 1);
        let original = app.metadata_windows[&doc.id].clone();
        original.lock().unwrap().open = false;
        app.open_metadata(&ctx, &doc);
        assert!(Arc::ptr_eq(&original, &app.metadata_windows[&doc.id]));
        assert!(original.lock().unwrap().open);
        assert!(
            commands.try_recv().is_err(),
            "Metadata must never open the PDF or invoke the worker"
        );
    }

    #[test]
    fn metadata_windows_follow_profile_updates_and_close_when_profiles_are_removed() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path().to_owned());
        let doc = Document::new(&dir.path().join("Missing.pdf"), "fixture".into());
        let ctx = egui::Context::default();
        app.open_metadata(&ctx, &doc);
        assert!(
            app.metadata_windows[&doc.id]
                .lock()
                .unwrap()
                .text
                .is_empty()
        );
        let (events, receiver) = mpsc::channel();
        app.engine.receiver = receiver;
        let mut updated = doc.clone();
        updated.metadata = Some(crate::model::Metadata {
            reference: Some("Updated reference".into()),
            ..Default::default()
        });
        events
            .send(Event::Snapshot {
                documents: vec![updated],
                operations: vec![],
                directories: 0,
                paused: false,
            })
            .unwrap();
        app.drain(&ctx);
        assert!(
            app.metadata_windows[&doc.id]
                .lock()
                .unwrap()
                .text
                .contains("Updated reference")
        );
        events
            .send(Event::Snapshot {
                documents: vec![],
                operations: vec![],
                directories: 0,
                paused: false,
            })
            .unwrap();
        app.drain(&ctx);
        assert!(app.metadata_windows.is_empty());
    }

    #[test]
    fn ocr_details_retry_button_tracks_worker_feedback_and_refreshes_open_details() {
        set_language("en");
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("failed.pdf");
        std::fs::write(&source, b"synthetic").unwrap();
        let mut doc = Document::new(&source, "fixture".into());
        doc.status = "failed".into();
        doc.error = Some("Synthetic failure".into());
        let mut app = test_app(dir.path().to_owned());
        app.documents.push(doc.clone());
        app.ocr_dialog = Some(doc.clone());
        let (sender, commands) = mpsc::channel();
        app.engine.sender = sender;
        let ctx = egui::Context::default();
        let frame = |app: &mut App, events| {
            ctx.run(raw_frame(900.0, 600.0, events), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| app.ocr_retry_actions(ui, &doc));
            })
        };
        frame(&mut app, vec![]);
        let output = frame(&mut app, vec![]);
        let retry = text_position(&output, "Retry");
        frame(&mut app, pointer_click(retry, egui::PointerButton::Primary));
        assert!(matches!(
            commands.try_recv().unwrap(),
            Command::RetryFromDetails {
                correction: false,
                ..
            }
        ));
        assert!(app.ocr_retry_state[&doc.id].busy);
        frame(&mut app, pointer_click(retry, egui::PointerButton::Primary));
        assert!(
            commands.try_recv().is_err(),
            "Do not submit duplicate retries"
        );
        let (events, receiver) = mpsc::channel();
        app.engine.receiver = receiver;
        events
            .send(Event::OcrRetryFinished {
                id: doc.id.clone(),
                error: Some("Journal needs review".into()),
            })
            .unwrap();
        app.drain(&ctx);
        assert!(!app.ocr_retry_state[&doc.id].busy);
        assert!(rendered_text(frame(&mut app, vec![])).iter().any(|text|
            text == "Automatic recovery has not completed yet. Existing file versions are being kept safely."));
        assert_eq!(
            app.ocr_retry_state[&doc.id].error.as_deref(),
            Some("Journal needs review")
        );
        let mut updated = doc.clone();
        updated.status = "queued".into();
        updated.error = None;
        events
            .send(Event::Snapshot {
                documents: vec![updated],
                operations: vec![],
                directories: 0,
                paused: false,
            })
            .unwrap();
        app.drain(&ctx);
        assert_eq!(app.ocr_dialog.as_ref().unwrap().status, "queued");
        assert!(app.ocr_dialog.as_ref().unwrap().error.is_none());
    }

    #[test]
    fn fresh_ocr_fallback_offers_correction_retry_but_archived_or_missing_files_cannot_retry() {
        set_language("en");
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("fallback.pdf");
        std::fs::write(&source, b"synthetic").unwrap();
        let mut doc = Document::new(&source, "fixture".into());
        doc.status = "ready_to_file".into();
        doc.correction_state = CorrectionState::Fallback;
        let mut app = test_app(dir.path().to_owned());
        let (sender, commands) = mpsc::channel();
        app.engine.sender = sender;
        let ctx = egui::Context::default();
        let frame = |app: &mut App, events| {
            ctx.run(raw_frame(900.0, 600.0, events), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| app.ocr_retry_actions(ui, &doc));
            })
        };
        frame(&mut app, vec![]);
        let output = frame(&mut app, vec![]);
        frame(
            &mut app,
            pointer_click(
                text_position(&output, "Retry OCR correction"),
                egui::PointerButton::Primary,
            ),
        );
        assert!(matches!(
            commands.try_recv().unwrap(),
            Command::RetryFromDetails {
                correction: true,
                ..
            }
        ));
        app.ocr_retry_state.clear();
        std::fs::remove_file(&source).unwrap();
        let output = frame(&mut app, vec![]);
        frame(
            &mut app,
            pointer_click(
                text_position(&output, "Retry OCR correction"),
                egui::PointerButton::Primary,
            ),
        );
        assert!(commands.try_recv().is_err());
    }

    #[test]
    fn move_tooltip_explains_every_blocker_and_fresh_ocr_is_not_a_blocker() {
        let mut doc = Document::new(Path::new("fixture.pdf"), "fixture".into());
        let mut choice = Choice::default();
        for language in ["de", "en"] {
            set_language(language);
            doc.status = "failed".into();
            doc.error = Some("Synthetic failure".into());
            let reason = move_disabled_reason(&doc, &choice, false, false).unwrap();
            assert!(reason.contains(tr("Choose a destination in the New path dropdown.")));
            assert!(!reason.contains(tr("Document is not ready to move")));
            doc.correction_state = CorrectionState::Fallback;
            choice.destination = Some(Destination {
                directory_id: "fixture".into(),
                path: "Archive".into(),
                reason: "Synthetic".into(),
                new_components: vec!["New folder".into()],
            });
            let reason = move_disabled_reason(&doc, &choice, false, false).unwrap();
            assert!(reason.contains(tr(
                "Approve the new folder first: enable Create folder in the New path dropdown."
            )));
            assert!(reason.contains("New folder"));
            choice.approve_new = true;
            assert!(
                move_disabled_reason(&doc, &choice, false, false).is_none(),
                "Failed OCR must not block an explicitly approved move"
            );
            assert!(move_disabled_reason(&doc, &choice, false, true).unwrap().contains(tr(
                "An interrupted file operation must be resolved first. Open OCR details and choose Retry.")));
            assert!(
                move_disabled_reason(&doc, &choice, true, false)
                    .unwrap()
                    .contains(tr(
                        "The application is closing; no more files can be moved."
                    ))
            );
            choice = Choice::default();
        }
    }

    #[test]
    fn hovering_the_disabled_move_icon_actually_renders_its_explanation() {
        set_language("en");
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path().to_owned());
        let mut doc = Document::new(&dir.path().join("Synthetic.pdf"), "fixture".into());
        doc.status = "ready_to_file".into();
        doc.destinations.push(Destination {
            directory_id: "fixture".into(),
            path: "Archive".into(),
            reason: "Synthetic".into(),
            new_components: vec!["Needs approval".into()],
        });
        let ctx = egui::Context::default();
        ctx.style_mut(|style| {
            style.interaction.tooltip_delay = 0.0;
            style.interaction.show_tooltips_only_when_still = false;
        });
        let mut frame = |events| {
            ctx.run(raw_frame(1000.0, 600.0, events), |ctx| {
                egui::CentralPanel::default()
                    .show(ctx, |ui| app.document_table(ui, vec![doc.clone()], false));
            })
        };
        frame(vec![]);
        let output = frame(vec![]);
        let pos = egui::pos2(
            text_position(&output, "Move").x + 8.0,
            text_position(&output, "Pending").y + 3.0,
        );
        frame(vec![egui::Event::PointerMoved(pos)]);
        let texts = rendered_text(frame(vec![]));
        assert!(
            texts
                .iter()
                .any(|text| text.contains("Approve the new folder first")),
            "The explanation must be visible even though the button is disabled: {texts:?}"
        );
    }

    #[test]
    fn zoom_keeps_the_texture_visible_and_debounces_sharper_background_renders() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path().to_owned());
        let (sender, commands) = mpsc::channel();
        app.engine.sender = sender;
        let mut doc = Document::new(&dir.path().join("zoom.pdf"), "fixture".into());
        doc.pages = vec![crate::model::OcrPage {
            number: 1,
            width: 100.0,
            height: 140.0,
            ..Default::default()
        }];
        app.focused = Some(doc.id.clone());
        app.documents.push(doc.clone());
        app.fit = 0;
        let ctx = egui::Context::default();
        let texture = ctx.load_texture(
            "fixture",
            egui::ColorImage::filled([100, 140], egui::Color32::WHITE),
            egui::TextureOptions::LINEAR,
        );
        app.preview_image = Some(texture.clone());
        app.preview_loaded = Some((PathBuf::from(&doc.path), 1, 10));
        app.preview_key = app.preview_loaded.clone();
        let frame = |app: &mut App| {
            ctx.run(raw_frame(900.0, 700.0, vec![]), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| app.preview(ui, ctx));
            })
        };
        for zoom in [1.5, 1.8, 2.0] {
            app.zoom = zoom;
            let output = frame(&mut app);
            assert_eq!(app.preview_image.as_ref().unwrap().id(), texture.id());
            assert!(
                ctx.tessellate(output.shapes, output.pixels_per_point)
                    .iter()
                    .any(|primitive| matches!(&primitive.primitive,
                egui::epaint::Primitive::Mesh(mesh) if mesh.texture_id == texture.id())),
                "Existing page must be painted on every zoom frame"
            );
            assert!(
                commands.try_recv().is_err(),
                "Do not render every wheel/slider step"
            );
        }
        app.preview_target.as_mut().unwrap().1 = Instant::now() - Duration::from_millis(250);
        frame(&mut app);
        assert!(
            matches!(commands.try_recv().unwrap(), Command::Preview { page: 1, zoom, .. } if zoom == 2.5)
        );
        assert!(app.preview_pending);
        assert_eq!(app.preview_image.as_ref().unwrap().id(), texture.id());
        frame(&mut app);
        assert!(
            commands.try_recv().is_err(),
            "Only one request per settled target"
        );
        // A sharper cached image also covers zooming back out without any new render.
        app.preview_loaded.as_mut().unwrap().2 = 30;
        app.zoom = 0.5;
        frame(&mut app);
        assert!(commands.try_recv().is_err());
        assert!(app.preview_image.is_some());
    }

    #[test]
    fn in_flight_preview_results_improve_current_page_without_showing_an_old_page() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path().to_owned());
        let mut doc = Document::new(&dir.path().join("current.pdf"), "fixture".into());
        doc.pages = (1..=2)
            .map(|number| crate::model::OcrPage {
                number,
                width: 100.0,
                height: 140.0,
                ..Default::default()
            })
            .collect();
        app.focused = Some(doc.id.clone());
        app.documents.push(doc.clone());
        let path = PathBuf::from(&doc.path);
        app.preview_key = Some((path.clone(), 1, 30));
        app.preview_pending = true;
        let (events, receiver) = mpsc::channel();
        app.engine.receiver = receiver;
        let ctx = egui::Context::default();
        let result = |path, page, zoom| Event::PreviewReady {
            path,
            page,
            zoom,
            image: image::RgbaImage::from_pixel(100, 140, image::Rgba([255, 255, 255, 255])),
        };
        events.send(result(path.clone(), 1, 1.0)).unwrap();
        app.drain(&ctx);
        assert!(
            app.preview_image.is_some(),
            "An earlier useful render should already be visible"
        );
        assert!(
            app.preview_pending,
            "The sharper requested render is still running"
        );
        events.send(result(path.clone(), 1, 3.0)).unwrap();
        app.drain(&ctx);
        assert!(!app.preview_pending);
        let sharp_id = app.preview_image.as_ref().unwrap().id();
        events.send(result(path.clone(), 1, 1.0)).unwrap();
        events
            .send(result(PathBuf::from("other.pdf"), 1, 6.0))
            .unwrap();
        events.send(result(path.clone(), 2, 6.0)).unwrap();
        app.drain(&ctx);
        assert_eq!(
            app.preview_image.as_ref().unwrap().id(),
            sharp_id,
            "Ignore stale/lower-resolution results"
        );
        app.page = 1;
        let _ = ctx.run(raw_frame(900.0, 700.0, vec![]), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| app.preview(ui, ctx));
        });
        assert!(
            app.preview_image.is_none(),
            "Never show page one under the page-two controls"
        );
    }

    #[test]
    fn inbox_delete_actions_keep_confirmation_open_until_confirmed() {
        set_language("en");
        for context_menu in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let mut app = test_app(dir.path().to_owned());
            let source = dir.path().join("Synthetic.pdf");
            std::fs::write(&source, b"synthetic").unwrap();
            let doc = Document::new(&source, "fixture".into());
            app.selected.insert(doc.id.clone());
            app.documents.push(doc);
            let (sender, commands) = mpsc::channel();
            app.engine.sender = sender;
            let ctx = egui::Context::default();
            let frame = |app: &mut App, events| {
                ctx.run(raw_frame(1000.0, 800.0, events), |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| app.inbox(ui));
                    app.deletion_confirmation(ctx);
                })
            };
            frame(&mut app, vec![]);
            let mut output = frame(&mut app, vec![]);
            if context_menu {
                let position = text_position(&output, "Pending");
                frame(
                    &mut app,
                    pointer_click(position, egui::PointerButton::Secondary),
                );
                output = frame(&mut app, vec![]);
            }
            frame(
                &mut app,
                pointer_click(
                    text_position(
                        &output,
                        if context_menu {
                            "Delete file…"
                        } else {
                            "Delete selected…"
                        },
                    ),
                    egui::PointerButton::Primary,
                ),
            );
            assert!(app.delete_request.is_some(), "context menu: {context_menu}");
            assert!(commands.try_recv().is_err());
            let output = frame(&mut app, vec![]);
            frame(
                &mut app,
                pointer_click(
                    text_position(&output, "Confirm: move to Recycle Bin"),
                    egui::PointerButton::Primary,
                ),
            );
            assert!(app.delete_request.is_none());
            assert!(matches!(
                commands.try_recv(),
                Ok(Command::DeleteInbox { .. })
            ));
        }
    }

    #[test]
    fn deletion_dialogs_explain_scope_and_never_send_commands_before_confirmation() {
        set_language("en");
        for history in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let mut app = test_app(dir.path().to_owned());
            let (sender, commands) = mpsc::channel();
            app.engine.sender = sender;
            let mut doc = Document::new(&dir.path().join("Synthetic.pdf"), "fixture".into());
            doc.path = r"\\?\D:\Cloud\ScanSnap\Synthetic.pdf".into();
            let request = DeleteRequest {
                documents: vec![doc],
                history,
            };
            app.delete_request = Some(request.clone());
            let ctx = egui::Context::default();
            let frame = |app: &mut App, events| {
                ctx.run(raw_frame(1000.0, 800.0, events), |ctx| {
                    app.deletion_confirmation(ctx)
                })
            };
            frame(&mut app, vec![]);
            let output = frame(&mut app, vec![]);
            let texts = rendered_text(output.clone());
            assert!(
                texts
                    .iter()
                    .any(|text| text == r"D:\Cloud\ScanSnap\Synthetic.pdf")
            );
            assert!(!texts.iter().any(|text| text.contains(r"\\?\")));
            assert!(output.shapes.iter().any(|shape| matches!(
                &shape.shape, egui::Shape::Text(text)
                    if text.galley.text() == tr("Original PDF backups and recovery checkpoints are retained in ScanPilot's backup folder.")
                        && text.galley.job.sections.iter().all(|section|
                            section.format.font_id.size >= egui::TextStyle::Body.resolve(&ctx.style()).size)
            )));
            assert!(
                texts
                    .iter()
                    .any(|t| t.contains(if history { "NOT" } else { "Recycle Bin" }))
            );
            assert!(commands.try_recv().is_err());
            frame(
                &mut app,
                pointer_click(
                    text_position(&output, "Cancel"),
                    egui::PointerButton::Primary,
                ),
            );
            assert!(app.delete_request.is_none());
            assert!(commands.try_recv().is_err());
            app.delete_request = Some(request);
            frame(&mut app, vec![]);
            let output = frame(&mut app, vec![]);
            frame(
                &mut app,
                pointer_click(
                    text_position(
                        &output,
                        if history {
                            "Confirm: remove entries only"
                        } else {
                            "Confirm: move to Recycle Bin"
                        },
                    ),
                    egui::PointerButton::Primary,
                ),
            );
            assert!(app.delete_request.is_none());
            let command = commands.try_recv().unwrap();
            assert!(if history {
                matches!(command, Command::ForgetHistory(_))
            } else {
                matches!(command, Command::DeleteInbox { .. })
            });
        }
    }

    #[test]
    fn master_checkbox_has_its_own_column_and_only_toggles_visible_rows() {
        set_language("en");
        for history in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let mut app = test_app(dir.path().to_owned());
            let a = Document::new(&dir.path().join("a.pdf"), "a".into());
            let b = Document::new(&dir.path().join("b.pdf"), "b".into());
            let docs = vec![a.clone(), b.clone()];
            let ctx = egui::Context::default();
            let frame = |app: &mut App, docs: Vec<Document>, events| {
                ctx.run(raw_frame(1000.0, 600.0, events), |ctx| {
                    egui::CentralPanel::default()
                        .show(ctx, |ui| app.document_table(ui, docs.clone(), history));
                })
            };
            frame(&mut app, docs.clone(), vec![]);
            let output = frame(&mut app, docs.clone(), vec![]);
            let header = text_position(&output, "Original filename");
            let master = egui::pos2(17.0, header.y + 3.0);
            assert!(header.x > master.x + 20.0);
            frame(
                &mut app,
                docs.clone(),
                pointer_click(master, egui::PointerButton::Primary),
            );
            let selected = if history {
                &app.history_selected
            } else {
                &app.selected
            };
            assert!(selected.contains(&a.id) && selected.contains(&b.id));
            frame(&mut app, vec![a.clone()], vec![]);
            frame(
                &mut app,
                vec![a.clone()],
                pointer_click(master, egui::PointerButton::Primary),
            );
            let selected = if history {
                &app.history_selected
            } else {
                &app.selected
            };
            assert!(!selected.contains(&a.id));
            assert!(
                selected.contains(&b.id),
                "Filtered-out rows must be untouched"
            );
        }
    }

    #[test]
    fn move_all_ignores_selection_and_requires_explicit_dialog_confirmation() {
        set_language("en");
        let dir = tempfile::tempdir().unwrap();
        let archive = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path().to_owned());
        let (sender, commands) = mpsc::channel();
        app.engine.sender = sender;
        for (name, status) in [
            ("a.pdf", "ready_to_file"),
            ("b.pdf", "duplicate"),
            ("pending.pdf", "queued"),
            ("failed.pdf", "failed"),
        ] {
            let source = dir.path().join(name);
            std::fs::write(&source, b"synthetic").unwrap();
            let mut doc = Document::new(&source, name.into());
            doc.status = status.into();
            doc.destinations.push(Destination {
                directory_id: "fixture".into(),
                path: archive.path().to_string_lossy().into(),
                reason: "Synthetic".into(),
                new_components: vec![],
            });
            app.documents.push(doc);
        }
        app.selected.insert("unrelated-hidden-selection".into());
        app.prepare_move_all();
        assert_eq!(app.plan.len(), 4);
        assert!(app.selected.contains("unrelated-hidden-selection"));
        assert!(commands.try_recv().is_err());
        let ctx = egui::Context::default();
        let frame = |app: &mut App, events| {
            ctx.run(raw_frame(1100.0, 800.0, events), |ctx| app.plan_window(ctx))
        };
        frame(&mut app, vec![]);
        let output = frame(&mut app, vec![]);
        assert!(commands.try_recv().is_err());
        frame(
            &mut app,
            pointer_click(
                text_position(&output, "Cancel"),
                egui::PointerButton::Primary,
            ),
        );
        assert!(app.plan.is_empty());
        assert!(commands.try_recv().is_err());
        app.prepare_move_all();
        frame(&mut app, vec![]);
        let output = frame(&mut app, vec![]);
        frame(
            &mut app,
            pointer_click(
                text_position(&output, "Confirm operations (4)"),
                egui::PointerButton::Primary,
            ),
        );
        for _ in 0..4 {
            assert!(matches!(commands.try_recv().unwrap(), Command::File { .. }));
        }
        assert!(commands.try_recv().is_err());
    }

    #[test]
    fn status_cell_renders_inline_spinner_tooltip_and_green_completion() {
        set_language("de");
        let mut document = Document::new(Path::new("fixture.pdf"), "fixture".into());
        document.status = "analyzing".into();
        let ctx = egui::Context::default();
        ctx.style_mut(|style| {
            style.interaction.tooltip_delay = 0.0;
            style.interaction.show_tooltips_only_when_still = false;
        });
        let frame = |document: &Document, events| {
            ctx.run(raw_frame(1000.0, 600.0, events), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    processing_status_cell(ui, document);
                });
            })
        };
        frame(&document, vec![]);
        let output = frame(&document, vec![]);
        let label = text_position(&output, "Analyse");
        assert!(
            output.shapes.iter().any(|shape| matches!(
                &shape.shape, egui::Shape::Path(path)
                    if path.points.len() > 5 && path.points.iter().all(|p| p.x < label.x)
            )),
            "The spinner must appear inline before the status label"
        );
        frame(&document, vec![egui::Event::PointerMoved(label)]);
        let texts = rendered_text(frame(&document, vec![]));
        assert!(
            texts
                .iter()
                .any(|text| text.contains("Dokumentinformationen")),
            "{texts:?}"
        );
        document.status = "ready_to_file".into();
        let output = frame(&document, vec![egui::Event::PointerGone]);
        let texts = rendered_text(output.clone());
        assert!(texts.iter().any(|text| text == "fertig"));
        assert!(output.shapes.iter().any(|shape| matches!(
            &shape.shape, egui::Shape::Path(path)
                if path.points.len() == 3
                    && path.stroke.color == egui::epaint::ColorMode::Solid(egui::Color32::from_rgb(46, 160, 67))
                    && path.stroke.width == 2.5
                    && path.points[0].x < path.points[1].x
                    && path.points[1].x < path.points[2].x
                    && path.points[0].y < path.points[1].y
                    && path.points[2].y < path.points[0].y
        )));
        assert!(!output.shapes.iter().any(
            |shape| matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == "✓")
        ));
    }

    #[test]
    fn inbox_is_a_localized_table_and_ollama_fields_are_visible_once() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path().to_owned());
        let source = dir.path().join("Synthetic.pdf");
        std::fs::write(&source, b"synthetic").unwrap();
        let mut doc = Document::new(&source, "fixture".into());
        doc.status = "ready_to_file".into();
        doc.processing_warnings
            .push("This warning belongs only in the OCR dialog.".into());
        app.documents.push(doc);
        let ctx = egui::Context::default();
        for language in ["de", "en"] {
            set_language(language);
            let raw = || egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1440.0, 1000.0),
                )),
                ..Default::default()
            };
            let output = ctx.run(raw(), |ctx| {
                app.toolbar(ctx);
                egui::CentralPanel::default().show(ctx, |ui| app.inbox(ui));
            });
            let texts = rendered_text(output);
            for header in [
                "Original filename",
                "New filename",
                "New path",
                "OCR",
                "Status",
                "Move",
            ] {
                assert!(
                    texts.iter().any(|t| t == tr(header)),
                    "Missing table header: {header}"
                );
            }
            assert!(!texts.iter().any(|t| t.contains("ready_to_file")
                || t.contains("This warning")
                || t == "Document details"));
            app.settings_category = 1;
            let output = ctx.run(raw(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| app.settings_fields(ui));
            });
            let texts = rendered_text(output);
            for label in [
                "Analysis model",
                "Summary model",
                "Question model",
                "Correction model (blank = analysis)",
                "Embedding model (optional)",
            ] {
                assert_eq!(
                    texts.iter().filter(|t| *t == tr(label)).count(),
                    1,
                    "Duplicate or hidden model field: {label}"
                );
            }
            assert!(!texts.iter().any(|t| t.contains("All ollama settings")));
        }
        set_language("de");
    }

    #[test]
    fn table_filename_selection_renames_but_path_selection_waits_for_move_click() {
        set_language("en");
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path().to_owned());
        let (sender, commands) = mpsc::channel();
        app.engine.sender = sender;
        app.config.archive.roots = vec![PathBuf::from(r"D:\Archive")];
        let source = dir.path().join("Synthetic.pdf");
        std::fs::write(&source, b"synthetic").unwrap();
        let mut doc = Document::new(&source, "fixture".into());
        doc.status = "ready_to_file".into();
        doc.names = vec!["Chosen.pdf".into(), "Alternative.pdf".into()];
        doc.destinations = ["Auto", "Taxes"]
            .into_iter()
            .map(|name| Destination {
                directory_id: name.into(),
                path: format!(r"D:\Archive\{name}"),
                reason: "Synthetic destination".into(),
                new_components: vec![],
            })
            .collect();
        app.documents.push(doc);
        let ctx = egui::Context::default();
        let mut frame = |events: Vec<egui::Event>| {
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1440.0, 900.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| app.inbox(ui));
                },
            )
        };
        let position = |output: &egui::FullOutput, label: &str| {
            output
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::epaint::Shape::Text(t) if t.galley.text() == label => {
                        Some(t.pos + egui::vec2(3.0, 3.0))
                    }
                    _ => None,
                })
                .max_by(|a, b| a.x.total_cmp(&b.x))
                .unwrap_or_else(|| panic!("Widget not rendered: {label}"))
        };
        let click = |pos| {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        frame(vec![]);
        let output = frame(vec![]);
        frame(click(position(&output, "Synthetic.pdf")));
        let popup = frame(vec![]);
        frame(click(position(&popup, "Chosen.pdf")));
        assert!(
            matches!(commands.try_recv().unwrap(), Command::Rename { name, .. } if name == "Chosen.pdf")
        );
        let output = frame(vec![]);
        frame(click(position(&output, "Auto")));
        let popup = frame(vec![]);
        frame(click(position(&popup, "Taxes")));
        assert!(
            commands.try_recv().is_err(),
            "Choosing a path alone must not move files"
        );
        let output = frame(vec![]);
        let move_pos = egui::pos2(
            position(&output, "Move").x + 8.0,
            position(&output, "Pending").y,
        );
        frame(click(move_pos));
        assert!(
            matches!(commands.try_recv().unwrap(), Command::File { destination, .. } if destination.path == r"D:\Archive\Taxes")
        );
        set_language("de");
    }

    #[test]
    fn preview_sizing_buttons_restore_zoom_and_copy_all_pages() {
        set_language("en");
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path().to_owned());
        let mut doc = Document::new(&dir.path().join("Preview.pdf"), "fixture".into());
        let page = |number, text: &str| crate::model::OcrPage {
            number,
            width: 400.0,
            height: 600.0,
            lines: vec![crate::model::OcrLine {
                text: text.into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        // Deliberately unordered: copying must follow page order and prefer
        // corrected text without losing pages that have no corrected version.
        doc.pages = vec![page(2, "Zweite Seite €"), page(1, "Uncorrected")];
        doc.corrected_pages = vec![page(1, "Korrigiert äöü")];
        doc.pages.push(crate::model::OcrPage {
            number: 3,
            original_text: "Embedded text".into(),
            ..Default::default()
        });
        app.documents.push(doc.clone());
        app.open_preview(&doc);
        let ctx = egui::Context::default();
        let frame = |app: &mut App, events| {
            ctx.run(raw_frame(1400.0, 900.0, events), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| app.preview(ui, ctx));
            })
        };
        frame(&mut app, vec![]);
        for (fit, label) in [(0, "Actual"), (1, "Fit width"), (2, "Fit page")] {
            for zoom in [0.25, 2.5] {
                app.zoom = zoom;
                let output = frame(&mut app, vec![]);
                frame(
                    &mut app,
                    pointer_click(text_position(&output, label), egui::PointerButton::Primary),
                );
                assert_eq!(app.fit, fit);
                assert_eq!(
                    app.zoom, 1.0,
                    "{label} must reset even when already selected"
                );
            }
        }
        let output = frame(&mut app, vec![]);
        let output = frame(
            &mut app,
            pointer_click(
                text_position(&output, "Copy all text"),
                egui::PointerButton::Primary,
            ),
        );
        assert!(
            output
                .platform_output
                .commands
                .iter()
                .any(|command| matches!(
                    command, egui::OutputCommand::CopyText(text)
                        if text == "Korrigiert äöü\n\nZweite Seite €\n\nEmbedded text"
                ))
        );
        app.documents[0].pages.clear();
        app.documents[0].corrected_pages.clear();
        let output = frame(&mut app, vec![]);
        let output = frame(
            &mut app,
            pointer_click(
                text_position(&output, "Copy all text"),
                egui::PointerButton::Primary,
            ),
        );
        assert!(
            !output
                .platform_output
                .commands
                .iter()
                .any(|command| matches!(command, egui::OutputCommand::CopyText(_)))
        );
    }

    #[test]
    fn preview_ocr_text_can_be_selected_and_copied_on_the_page() {
        set_language("en");
        let ctx = egui::Context::default();
        let page = crate::model::OcrPage {
            number: 1,
            width: 400.0,
            height: 200.0,
            lines: vec![
                crate::model::OcrLine {
                    id: "p1-l1".into(),
                    text: "Synthetic selectable text".into(),
                    bbox: [20.0, 20.0, 360.0, 50.0],
                },
                crate::model::OcrLine {
                    id: "p1-l2".into(),
                    text: "Second selected line".into(),
                    bbox: [20.0, 70.0, 360.0, 130.0],
                },
            ],
            ..Default::default()
        };
        let frame = |events: Vec<egui::Event>| {
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(500.0, 300.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        pdf_text_layer(
                            ui,
                            &page,
                            egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 200.0)),
                        )
                    });
                },
            )
        };
        frame(vec![]);
        frame(vec![
            egui::Event::PointerMoved(egui::pos2(21.0, 30.0)),
            egui::Event::PointerButton {
                pos: egui::pos2(21.0, 30.0),
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
        frame(vec![egui::Event::PointerMoved(egui::pos2(359.0, 80.0))]);
        frame(vec![egui::Event::PointerButton {
            pos: egui::pos2(359.0, 80.0),
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        let output = frame(vec![egui::Event::Copy]);
        // The drag ends within the final word: copy only the marked characters.
        let expected = "Synthetic selectable text\nSecond selected lin";
        assert!(
            output.platform_output.commands.iter().any(
                |command| matches!(command, egui::OutputCommand::CopyText(text) if text == expected)
            ),
            "Dragging over the preview OCR must copy its complete text: {:?}",
            output.platform_output.commands
        );
        frame(vec![
            egui::Event::PointerMoved(egui::pos2(100.0, 30.0)),
            egui::Event::PointerButton {
                pos: egui::pos2(100.0, 30.0),
                button: egui::PointerButton::Secondary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
        frame(vec![egui::Event::PointerButton {
            pos: egui::pos2(100.0, 30.0),
            button: egui::PointerButton::Secondary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        let output = frame(vec![]);
        let copy = text_position(&output, "Copy");
        frame(vec![
            egui::Event::PointerMoved(copy),
            egui::Event::PointerButton {
                pos: copy,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
        let output = frame(vec![egui::Event::PointerButton {
            pos: copy,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        assert!(
            output.platform_output.commands.iter().any(
                |command| matches!(command, egui::OutputCommand::CopyText(text) if text == expected)
            ),
            "The context menu must copy the existing selection, not the clicked word or whole page: {:?}",
            output.platform_output.commands
        );
    }

    #[test]
    fn windows_display_paths_are_clean_relative_and_component_bounded() {
        let roots = vec![PathBuf::from(r"D:\Documents")];
        assert_eq!(
            relative_path(r"\\?\D:\Documents\Auto\2026\Record.pdf", &roots),
            r"Auto\2026\Record.pdf"
        );
        assert_eq!(
            relative_path(r"d:/documents/Auto/2026", &roots),
            r"Auto\2026"
        );
        assert_eq!(
            relative_path(r"D:\Documents-other\File.pdf", &roots),
            r"D:\Documents-other\File.pdf"
        );
        assert_eq!(
            clean_path(r"\\?\UNC\server\share\file.pdf"),
            r"\\server\share\file.pdf"
        );
        let destination = Destination {
            directory_id: "a".into(),
            path: r"\\?\D:\Documents\Auto".into(),
            reason: String::new(),
            new_components: vec!["2026".into()],
        };
        assert_eq!(destination_label(&destination, &roots), r"Auto\2026");
        assert_eq!(
            destination.path, r"\\?\D:\Documents\Auto",
            "Display formatting must never mutate filesystem paths"
        );
    }

    #[test]
    fn local_ollama_discovery_reads_manifest_tags_not_directory_names() {
        let dir = tempfile::tempdir().unwrap();
        for path in [
            "registry.ollama.ai/library/qwen4/32b",
            "registry.ollama.ai/library/qwen4/latest",
            "registry.ollama.ai/alex/custom/7b",
        ] {
            let path = dir.path().join("manifests").join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, r#"{"schemaVersion":2,"layers":[]}"#).unwrap();
        }
        std::fs::create_dir_all(dir.path().join("blobs")).unwrap();
        std::fs::write(dir.path().join("blobs").join("ignored"), "not a manifest").unwrap();
        assert_eq!(
            local_model_names(dir.path()),
            vec!["alex/custom:7b", "qwen4:32b", "qwen4:latest"]
        );
        let mut config = Config::default();
        config.ollama.base_url = "http://127.0.0.1:1".into();
        config.ollama.timeout_seconds = 1;
        config.ollama.retries = 0;
        config.ollama.model_directory = dir.path().to_owned();
        assert_eq!(
            discover_installed_models(&config, dir.path()).unwrap(),
            local_model_names(dir.path())
        );
    }

    #[test]
    fn provider_radio_buttons_switch_exclusively_and_preserve_model_choices() {
        set_language("en");
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path().to_owned());
        app.settings_category = 1;
        app.draft.provider = LlmProvider::Local;
        app.draft.ollama.analysis_model = "retained-local".into();
        app.draft.codex.analysis.model = "retained-cloud".into();
        app.codex_settings.checked = true;
        app.codex_settings.connected = Some(false);
        let ctx = egui::Context::default();
        let frame = |app: &mut App, events| {
            ctx.run(raw_frame(1440.0, 1200.0, events), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| app.settings_fields(ui));
            })
        };
        frame(&mut app, vec![]);
        let output = frame(&mut app, vec![]);
        let radio_centers: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Circle(circle) if circle.radius > 4.0 && circle.center.y < 40.0 => {
                    Some(circle.center)
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            radio_centers.len(),
            2,
            "Both providers must have circular radio controls"
        );
        frame(
            &mut app,
            pointer_click(radio_centers[1], egui::PointerButton::Primary),
        );
        assert_eq!(app.draft.provider, LlmProvider::Codex);
        let output = frame(&mut app, vec![]);
        assert!(
            !rendered_text(output.clone())
                .iter()
                .any(|text| text == "Ollama base URL")
        );
        frame(
            &mut app,
            pointer_click(
                text_position(&output, "Local LLM"),
                egui::PointerButton::Primary,
            ),
        );
        assert_eq!(app.draft.provider, LlmProvider::Local);
        assert_eq!(app.draft.ollama.analysis_model, "retained-local");
        assert_eq!(app.draft.codex.analysis.model, "retained-cloud");
    }

    #[test]
    fn codex_settings_are_bilingual_provider_specific_and_preserve_local_choices() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path().to_owned());
        app.settings_category = 1;
        app.draft.ollama.analysis_model = "retained-local".into();
        app.draft.provider = LlmProvider::Codex;
        app.draft.codex.analysis.model = "account-model".into();
        app.codex_settings.checked = true;
        app.codex_settings.connected = Some(true);
        app.codex_settings.models = vec![crate::codex::CodexModel {
            id: "account-model".into(),
            reasoning: vec!["low".into(), "medium".into(), "high".into(), "max".into()],
            vision: true,
        }];
        let ctx = egui::Context::default();
        let raw = || egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1440.0, 1200.0),
            )),
            ..Default::default()
        };
        for language in ["de", "en"] {
            set_language(language);
            let texts = rendered_text(ctx.run(raw(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| app.settings_fields(ui));
            }));
            for label in [
                "Local LLM",
                "Connected to ChatGPT",
                "Link OpenAI account…",
                "Disconnect account",
                "Analysis model",
                "Summary model",
                "Question model",
                "Web research for questions when appropriate",
                "Correction model (blank = analysis)",
            ] {
                assert!(
                    texts.iter().any(|text| text == tr(label)),
                    "Missing Codex control: {label}"
                );
            }
            assert_eq!(
                texts
                    .iter()
                    .filter(|text| *text == tr("Reasoning level"))
                    .count(),
                4
            );
            assert!(
                !texts.iter().any(|text| text == tr("Ollama base URL")
                    || text == tr("Embedding model (optional)"))
            );
        }
        app.draft.codex.question.reasoning = "max".into();
        app.draft.provider = LlmProvider::Local;
        let texts = rendered_text(ctx.run(raw(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| app.settings_fields(ui));
        }));
        assert!(texts.iter().any(|text| text == tr("Ollama base URL")));
        assert!(!texts.iter().any(|text| text == tr("Link OpenAI account…")));
        assert!(
            !texts
                .iter()
                .any(|text| text == tr("Web research for questions when appropriate"))
        );
        assert_eq!(app.draft.ollama.analysis_model, "retained-local");
        assert_eq!(app.draft.codex.question.reasoning, "max");
        set_language("de");
    }

    #[test]
    fn chat_sources_are_clickable_only_on_user_request_and_unsafe_links_stay_text() {
        let ctx = egui::Context::default();
        let answer = "Explanation\n\nOfficial source\nhttps://www.muenchen.de/\nfile:///C:/private.pdf\nhttp://127.0.0.1/";
        let frame = |events| {
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(900.0, 900.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| chat_answer_text(ui, answer));
                },
            )
        };
        frame(vec![]);
        let output = frame(vec![]);
        assert!(
            !output
                .platform_output
                .commands
                .iter()
                .any(|command| matches!(command, egui::OutputCommand::OpenUrl(_)))
        );
        let texts = rendered_text(output.clone());
        assert!(
            texts
                .iter()
                .any(|text| text.contains("file:///C:/private.pdf"))
        );
        let output = frame(pointer_click(
            text_position(&output, "https://www.muenchen.de/"),
            egui::PointerButton::Primary,
        ));
        assert!(output.platform_output.commands.iter().any(|command| matches!(
            command, egui::OutputCommand::OpenUrl(url) if url.url == "https://www.muenchen.de/"
        )));
    }

    #[test]
    fn codex_question_web_research_setting_can_be_disabled_in_the_ui() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path().to_owned());
        let (sender, commands) = mpsc::channel();
        app.engine.sender = sender;
        app.codex_settings.checked = true;
        app.draft.provider = LlmProvider::Codex;
        let ctx = egui::Context::default();
        let frame = |app: &mut App, events| {
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1440.0, 1400.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| app.codex_fields(ui));
                },
            )
        };
        frame(&mut app, vec![]);
        let output = frame(&mut app, vec![]);
        let position = text_position(&output, tr("Web research for questions when appropriate"));
        assert!(app.draft.codex.question_web_search);
        frame(
            &mut app,
            pointer_click(position, egui::PointerButton::Primary),
        );
        assert!(!app.draft.codex.question_web_search);
        assert!(!app.config.codex.question_web_search);
        assert!(!app.question_web_search.load(Ordering::Acquire));
        assert!(matches!(
            commands.try_recv().unwrap(),
            Command::SetQuestionWebSearch(false)
        ));
    }

    #[test]
    fn chat_header_hides_notices_and_opens_information_dialog() {
        set_language("de");
        let ctx = egui::Context::default();
        let mut state = ChatWindow {
            title: "Neuer Dateiname.pdf".into(),
            ..Default::default()
        };
        let research = AtomicBool::new(true);
        let (sender, _) = mpsc::channel();
        let frame = |state: &mut ChatWindow, events| {
            ctx.run(raw_frame(900.0, 700.0, events), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    chat_header(ui, state, &research, &sender, false);
                });
            })
        };
        frame(&mut state, vec![]);
        let output = frame(&mut state, vec![]);
        let texts = rendered_text(output.clone());
        assert!(texts.iter().any(|text| text == "Neuer Dateiname.pdf"));
        for notice in [CHAT_CONTEXT_INFO, CHAT_RESEARCH_INFO, CHAT_HISTORY_INFO] {
            assert!(!texts.iter().any(|text| text.contains(tr(notice))));
        }
        frame(
            &mut state,
            pointer_click(text_position(&output, "ℹ"), egui::PointerButton::Primary),
        );
        assert!(state.info_open);
        let output = frame(&mut state, vec![]);
        let texts = rendered_text(output.clone());
        assert!(
            texts
                .iter()
                .any(|text| text.contains(tr(CHAT_CONTEXT_INFO)))
        );
        assert!(
            texts
                .iter()
                .any(|text| text.contains(tr(CHAT_HISTORY_INFO)))
        );
        frame(
            &mut state,
            pointer_click(
                text_position(&output, tr("Close")),
                egui::PointerButton::Primary,
            ),
        );
        assert!(!state.info_open);
    }

    #[test]
    fn chat_research_info_button_shows_explanation_only_on_hover() {
        set_language("de");
        let ctx = egui::Context::default();
        ctx.style_mut(|style| {
            style.interaction.tooltip_delay = 0.0;
            style.interaction.show_tooltips_only_when_still = false;
        });
        let research = AtomicBool::new(true);
        let (sender, _commands) = mpsc::channel();
        let mut state = ChatWindow {
            title: "Dokument.pdf".into(),
            ..Default::default()
        };
        let mut frame = |events| {
            ctx.run(raw_frame(900.0, 700.0, events), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    chat_header(ui, &mut state, &research, &sender, false);
                });
            })
        };
        frame(vec![]);
        let output = frame(vec![]);
        let pos = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::epaint::Shape::Text(text) if text.galley.text() == "ℹ" => {
                    Some(text.pos + egui::vec2(3.0, 3.0))
                }
                _ => None,
            })
            .next_back()
            .unwrap();
        frame(vec![egui::Event::PointerMoved(pos)]);
        let texts = rendered_text(frame(vec![]));
        assert!(
            texts
                .iter()
                .any(|text| text.contains(tr(CHAT_RESEARCH_INFO)))
        );
        assert!(!state.info_open);
    }

    #[test]
    fn chat_research_checkbox_updates_settings_without_overwriting_other_drafts() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path().to_owned());
        app.draft.codex.timeout_seconds = 123;
        let ctx = egui::Context::default();
        let (sender, commands) = mpsc::channel();
        let mut state = ChatWindow::default();
        let frame = |state: &mut ChatWindow, events| {
            ctx.run(raw_frame(900.0, 700.0, events), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    chat_header(ui, state, &app.question_web_search, &sender, false);
                });
            })
        };
        frame(&mut state, vec![]);
        let output = frame(&mut state, vec![]);
        frame(
            &mut state,
            pointer_click(
                text_position(&output, tr("Web research for questions when appropriate")),
                egui::PointerButton::Primary,
            ),
        );
        assert!(matches!(
            commands.try_recv().unwrap(),
            Command::SetQuestionWebSearch(false)
        ));
        app.drain(&ctx);
        assert!(!app.config.codex.question_web_search);
        assert!(!app.draft.codex.question_web_search);
        assert_eq!(app.draft.codex.timeout_seconds, 123);
    }

    #[test]
    fn chat_window_uses_new_filename_without_original_name() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path().to_owned());
        let (sender, _commands) = mpsc::channel();
        app.engine.sender = sender;
        let mut doc = Document::new(&dir.path().join("renamed.pdf"), "fixture".into());
        doc.original_name = "original.pdf".into();
        let ctx = egui::Context::default();
        app.open_chat(&ctx, &doc);
        let window = app
            .chat_windows
            .lock()
            .unwrap()
            .get(&doc.id)
            .unwrap()
            .clone();
        assert_eq!(window.lock().unwrap().title, "renamed.pdf");
        window.lock().unwrap().open = false;
        app.choices.insert(
            doc.id.clone(),
            Choice {
                name: "selected.pdf".into(),
                ..Default::default()
            },
        );
        app.open_chat(&ctx, &doc);
        assert_eq!(window.lock().unwrap().title, "selected.pdf");
    }

    #[test]
    fn codex_model_results_never_overwrite_local_model_discovery() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path().to_owned());
        let (sender, receiver) = mpsc::channel();
        app.codex_settings.pending = Some(receiver);
        sender
            .send(Ok(CodexUpdate::Models(vec![crate::codex::CodexModel {
                id: "cloud-model".into(),
                reasoning: vec!["high".into()],
                vision: false,
            }])))
            .unwrap();
        app.drain(&egui::Context::default());
        assert_eq!(app.models, vec!["local:latest"]);
        assert_eq!(app.codex_settings.models[0].id, "cloud-model");
        assert_eq!(app.codex_settings.connected, Some(true));
        assert!(app.codex_settings.pending.is_none());
    }

    #[test]
    fn all_visible_config_fields_have_bilingual_labels_and_explanations() {
        let value = toml::Value::try_from(Config::default()).unwrap();
        for (section, value) in value.as_table().unwrap() {
            // Codex has a specialized editor covered by its own provider UI test.
            if section == "codex" {
                continue;
            }
            let Some(table) = value.as_table() else {
                continue;
            };
            for key in table.keys() {
                if [
                    "setup_complete",
                    "path",
                    "roots",
                    "excluded_paths",
                    "base_url",
                    "analysis_model",
                    "summary_model",
                    "question_model",
                    "correction_model",
                    "embedding_model",
                    "model_directory",
                    "executable",
                    "template",
                    "date_format",
                    "languages",
                ]
                .contains(&key.as_str())
                {
                    continue;
                }
                let (label, help) = setting_description(key);
                assert_ne!(label, key, "{section}.{key} has no readable label");
                assert!(
                    help.len() > label.len(),
                    "{section}.{key} needs an explanatory tooltip"
                );
                set_language("de");
                let german = (tr(label).to_owned(), tr(help).to_owned());
                set_language("en");
                assert_ne!(
                    german.0,
                    tr(label),
                    "{section}.{key}: missing English label"
                );
                assert_ne!(
                    german.1,
                    tr(help),
                    "{section}.{key}: missing English tooltip"
                );
            }
        }
        set_language("de");
    }

    #[test]
    fn folder_settings_table_opens_row_editor_and_ev_preset_without_changing_live_config() {
        set_language("en");
        let directory = tempfile::tempdir().unwrap();
        let mut app = test_app(directory.path().to_owned());
        app.settings_category = 2;
        app.draft.inbox.recursive = true;
        let ctx = egui::Context::default();
        let frame = |app: &mut App, events| {
            ctx.run(raw_frame(2000.0, 1000.0, events), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| app.settings_fields(ui));
            })
        };
        frame(&mut app, vec![]);
        let output = frame(&mut app, vec![]);
        for header in [
            "Input folder profiles",
            "Profile",
            "Input folder",
            "OCR",
            "Destination",
            "Naming",
            "File settle time (seconds)",
        ] {
            text_position(&output, header);
        }
        let position = text_position(&output, "Determine archive subfolder");
        frame(
            &mut app,
            pointer_click(position, egui::PointerButton::Primary),
        );
        let editor = app
            .profile_editor
            .as_mut()
            .expect("Clicking a non-name cell must open its row");
        assert_eq!(editor.profile.id, "legacy-scan");
        assert!(editor.profile.inbox.recursive);
        editor.profile.name = "Unsaved change".into();
        assert_eq!(app.draft.folder_profiles[0].name, "Scan");
        assert!(app.config.folder_profiles.is_empty());
        app.profile_editor = None;
        let output = frame(&mut app, vec![]);
        frame(
            &mut app,
            pointer_click(
                text_position(&output, "Add EV charging invoices…"),
                egui::PointerButton::Primary,
            ),
        );
        let preset = app.profile_editor.as_ref().unwrap();
        assert!(preset.is_new && !preset.profile.perform_ocr);
        assert_eq!(preset.profile.target_mode, TargetMode::Fixed);
        assert!(preset.profile.naming.instructions.contains("kWh"));
        assert_eq!(app.draft.folder_profiles.len(), 1);
        set_language("de");
    }

    #[test]
    fn recipient_editor_add_edit_select_and_confirm_delete() {
        set_language("en");
        let ctx = egui::Context::default();
        let mut editor = FolderProfileEditor::default();
        let frame = |editor: &mut FolderProfileEditor, events| {
            ctx.run(raw_frame(900.0, 700.0, events), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| editor.persons_ui(ui));
                editor.person_dialogs(ctx);
            })
        };
        frame(&mut editor, vec![]);
        let output = frame(&mut editor, vec![]);
        frame(
            &mut editor,
            pointer_click(
                text_position(&output, "Add new person…"),
                egui::PointerButton::Primary,
            ),
        );
        assert!(editor.person_editor.is_some());
        let output = frame(&mut editor, vec![]);
        text_position(&output, "First name");
        text_position(&output, "Last name");
        frame(
            &mut editor,
            pointer_click(text_position(&output, "Save"), egui::PointerButton::Primary),
        );
        assert!(editor.person_editor.as_ref().unwrap().error.is_some());
        assert!(editor.profile.persons.is_empty());
        let person = &mut editor.person_editor.as_mut().unwrap().person;
        person.first_name = " Jenny ".into();
        person.last_name = " Mustermann ".into();
        let output = frame(&mut editor, vec![]);
        frame(
            &mut editor,
            pointer_click(text_position(&output, "Save"), egui::PointerButton::Primary),
        );
        assert_eq!(editor.profile.persons[0].display_name(), "Jenny Mustermann");
        assert_eq!(editor.selected_person, Some(0));
        editor.profile.persons[0].instructions = "Add (Jenny).".into();
        editor.profile.persons.push(crate::config::PersonRule {
            first_name: "Alex".into(),
            last_name: "Mustermann".into(),
            instructions: "Add (Alex).".into(),
        });
        let output = frame(&mut editor, vec![]);
        let name_pos = text_position(&output, "Jenny Mustermann");
        let rule_pos = text_position(&output, "Special instructions for the LLM");
        assert!(
            name_pos.x < rule_pos.x,
            "List must be left of the rule editor"
        );
        frame(
            &mut editor,
            pointer_click(
                text_position(&output, "Alex Mustermann"),
                egui::PointerButton::Primary,
            ),
        );
        assert_eq!(editor.selected_person, Some(1));
        let output = frame(&mut editor, vec![]);
        frame(
            &mut editor,
            pointer_click(
                text_position(&output, "Edit person…"),
                egui::PointerButton::Primary,
            ),
        );
        editor.person_editor.as_mut().unwrap().person.first_name = "Alexander".into();
        let output = frame(&mut editor, vec![]);
        frame(
            &mut editor,
            pointer_click(text_position(&output, "Save"), egui::PointerButton::Primary),
        );
        assert_eq!(
            editor.profile.persons[1].display_name(),
            "Alexander Mustermann"
        );
        assert_eq!(editor.profile.persons[1].instructions, "Add (Alex).");
        assert_eq!(editor.profile.persons[0].instructions, "Add (Jenny).");
        let output = frame(&mut editor, vec![]);
        frame(
            &mut editor,
            pointer_click(
                text_position(&output, "Delete person"),
                egui::PointerButton::Primary,
            ),
        );
        assert_eq!(
            editor.profile.persons.len(),
            2,
            "Opening confirmation must not delete"
        );
        let output = frame(&mut editor, vec![]);
        text_position(&output, "Delete person?");
        frame(
            &mut editor,
            pointer_click(
                text_position(&output, "Cancel"),
                egui::PointerButton::Primary,
            ),
        );
        assert_eq!(editor.profile.persons.len(), 2);
        assert!(editor.delete_person.is_none());
        let output = frame(&mut editor, vec![]);
        frame(
            &mut editor,
            pointer_click(
                text_position(&output, "Delete person"),
                egui::PointerButton::Primary,
            ),
        );
        let output = frame(&mut editor, vec![]);
        frame(
            &mut editor,
            pointer_click(
                text_position(&output, "Confirm deletion"),
                egui::PointerButton::Primary,
            ),
        );
        assert_eq!(editor.profile.persons.len(), 1);
        assert_eq!(editor.selected_person, Some(0));
        assert_eq!(editor.profile.persons[0].instructions, "Add (Jenny).");
        set_language("de");
    }

    #[test]
    fn profile_editor_applies_only_to_draft_and_cancel_preserves_it() {
        let directory = tempfile::tempdir().unwrap();
        let mut app = test_app(directory.path().to_owned());
        app.settings = true;
        app.config.general.language = "en".into();
        app.draft.materialize_profiles();
        let mut profile = app.draft.folder_profiles[0].clone();
        profile.name = "Edited Scan".into();
        app.profile_editor = Some(FolderProfileEditor {
            profile,
            is_new: false,
            error: None,
            confirm_delete: false,
            ..Default::default()
        });
        let ctx = egui::Context::default();
        // Headless fallback exercises the editor controls, not OS window behavior.
        ctx.set_embed_viewports(true);
        let frame = |app: &mut App, events| {
            ctx.run(raw_frame(1000.0, 1000.0, events), |ctx| {
                app.folder_profile_window(ctx)
            })
        };
        frame(&mut app, vec![]);
        let output = frame(&mut app, vec![]);
        for label in [
            "Profile name",
            "Perform OCR",
            "Naming rules (optional)",
            "Excluded folders",
            "Process existing files",
            "Watch subdirectories",
        ] {
            text_position(&output, label);
        }
        frame(
            &mut app,
            pointer_click(
                text_position(&output, "Apply to settings draft"),
                egui::PointerButton::Primary,
            ),
        );
        assert!(app.profile_editor.is_none());
        assert_eq!(app.draft.folder_profiles[0].name, "Edited Scan");
        assert!(app.config.folder_profiles.is_empty());
        let mut profile = app.draft.folder_profiles[0].clone();
        profile.name = "Cancelled edit".into();
        app.profile_editor = Some(FolderProfileEditor {
            profile,
            is_new: false,
            error: None,
            confirm_delete: false,
            ..Default::default()
        });
        let output = frame(&mut app, vec![]);
        frame(
            &mut app,
            pointer_click(
                text_position(&output, "Cancel"),
                egui::PointerButton::Primary,
            ),
        );
        assert!(app.profile_editor.is_none());
        assert_eq!(app.draft.folder_profiles[0].name, "Edited Scan");
        set_language("de");
    }

    #[test]
    fn summaries_render_stacked_copy_headers_without_covering_text() {
        let ctx = egui::Context::default();
        let output = ctx.run(egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(720.0, 900.0))), ..Default::default() }, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                summary_area(ui, "Short summary", "A short synthetic abstract.");
                summary_area(ui, "Detailed summary", "A substantially longer synthetic document summary.\nA second paragraph for selection and copying.");
            });
        });
        let mut labels = Vec::new();
        for shape in output.shapes {
            if let egui::epaint::Shape::Text(text) = shape.shape {
                labels.push((text.galley.text().to_owned(), text.pos));
            }
        }
        let first = labels.iter().find(|(t, _)| t == "Short summary").unwrap().1;
        let second = labels
            .iter()
            .find(|(t, _)| t == "Detailed summary")
            .unwrap()
            .1;
        let short_text = labels
            .iter()
            .find(|(t, _)| t.contains("short synthetic"))
            .unwrap()
            .1;
        let copies: Vec<_> = labels.iter().filter(|(t, _)| t == tr("Copy")).collect();
        assert_eq!(copies.len(), 2);
        assert!(copies[0].1.x > first.x && copies[0].1.y < short_text.y);
        assert!(second.y > short_text.y);
    }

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
    fn manual_filing_does_not_depend_on_successful_ocr() {
        let mut document = Document::new(Path::new("missing.pdf"), "fixture".into());
        document.status = "failed".into();
        assert!(!can_use_fresh_ocr(&document));
        document.pages.push(crate::model::OcrPage {
            number: 1,
            ..Default::default()
        });
        assert!(can_use_fresh_ocr(&document));
        assert!(can_file(&document));
        document.status = "retry_pending".into();
        assert!(can_use_fresh_ocr(&document));
        assert!(can_file(&document));
        document.correction_state = CorrectionState::Fallback;
        document.status = "ready_to_file".into();
        assert!(can_file(&document));
        document.status = "duplicate".into();
        assert!(can_file(&document));
        document.status = "filed".into();
        assert!(!can_file(&document));
        document.status = "deleted".into();
        assert!(!can_file(&document));
    }

    #[test]
    fn failed_ocr_row_can_move_to_a_manually_selected_folder() {
        set_language("en");
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("Scanner original.pdf");
        std::fs::write(&source, b"synthetic").unwrap();
        let mut doc = Document::new(&source, "fixture".into());
        doc.status = "failed".into();
        doc.error = Some("OCR failed before producing any text".into());
        let mut app = test_app(dir.path().to_owned());
        app.documents.push(doc.clone());
        let manual = Destination {
            directory_id: String::new(),
            path: "Archive".into(),
            reason: "Manual selection".into(),
            new_components: vec![],
        };
        app.choice(&doc).destination = Some(manual.clone());
        let (sender, commands) = mpsc::channel();
        app.engine.sender = sender;
        let ctx = egui::Context::default();
        let mut frame = |events| {
            ctx.run(raw_frame(1000.0, 700.0, events), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| app.inbox(ui));
            })
        };
        frame(vec![]);
        let output = frame(vec![]);
        let pos = egui::pos2(
            text_position(&output, "Move").x + 8.0,
            text_position(&output, "Pending").y + 3.0,
        );
        frame(pointer_click(pos, egui::PointerButton::Primary));
        let Command::File {
            id,
            destination,
            approve_new,
        } = commands.try_recv().unwrap()
        else {
            panic!("Expected an explicit File command")
        };
        assert_eq!(id, doc.id);
        assert_eq!(destination.path, manual.path);
        assert!(!approve_new);
        assert!(
            commands.try_recv().is_err(),
            "Moving must not implicitly retry OCR"
        );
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
    fn chat_history_loading_does_not_block_or_complete_a_submitted_question() {
        let mut state = ChatWindow {
            loading: true,
            input: "Can I send immediately?".into(),
            ..Default::default()
        };
        assert!(!state.busy && !state.input.trim().is_empty());
        state.busy = true;
        state.submitted = Some(state.input.clone());
        state.started = Some(Instant::now());
        state.status = "Preparing question and saved text…".into();
        state.loaded(vec![], None);
        assert!(!state.loading);
        assert!(state.busy);
        assert!(state.submitted.is_some());
        assert!(state.started.is_some());
        assert_eq!(state.input, "Can I send immediately?");
        state.updated(vec![], false, None);
        assert!(state.input.is_empty());
        assert!(state.started.is_none());
    }

    #[test]
    fn ctrl_enter_submission_uses_the_same_guards_and_state_as_send_button() {
        let (sender, receiver) = mpsc::channel();
        let mut state = ChatWindow {
            input: "  Wer ist der Absender?  ".into(),
            ..Default::default()
        };
        assert!(send_chat_question(&mut state, &sender, "document", false));
        assert!(state.busy);
        assert_eq!(
            state.submitted.as_deref(),
            Some("  Wer ist der Absender?  ")
        );
        assert!(matches!(
            receiver.recv().unwrap(),
            Command::AskQuestion { id, question }
                if id == "document" && question == "  Wer ist der Absender?  "
        ));
        assert!(!send_chat_question(&mut state, &sender, "document", false));

        let mut state = ChatWindow::default();
        assert!(!send_chat_question(&mut state, &sender, "document", false));
        state.input = "Question".into();
        assert!(!send_chat_question(&mut state, &sender, "document", true));
    }

    #[test]
    fn chat_events_update_and_repaint_child_without_any_root_event_processing() {
        let windows = ChatWindows::default();
        let state = Arc::new(Mutex::new(ChatWindow {
            open: true,
            busy: true,
            loading: true,
            input: "Who sent it?".into(),
            submitted: Some("Who sent it?".into()),
            started: Some(Instant::now()),
            ..Default::default()
        }));
        windows
            .lock()
            .unwrap()
            .insert("document".into(), state.clone());
        let ctx = egui::Context::default();
        let (repainted, repaints) = mpsc::channel();
        ctx.set_request_repaint_callback(move |info| {
            let _ = repainted.send(info.viewport_id);
        });
        let (commands, _command_rx) = mpsc::channel();
        let (events, receiver) = mpsc::channel();
        let handle = route_chat_events(
            EngineHandle {
                sender: commands,
                receiver,
            },
            windows,
            ctx,
        );
        let viewport = document_window_id("chat", "document");

        events
            .send(Event::ChatLoaded {
                id: "document".into(),
                messages: vec![],
                error: None,
            })
            .unwrap();
        assert_eq!(
            repaints.recv_timeout(Duration::from_secs(2)).unwrap(),
            viewport
        );
        assert!(!state.lock().unwrap().loading);
        assert!(state.lock().unwrap().busy);

        events
            .send(Event::ChatStatus {
                id: "document".into(),
                status: "Saving answer…",
            })
            .unwrap();
        // egui coalesces repaint requests until the viewport renders a frame.
        // An ordered forwarded event provides a deterministic delivery barrier.
        events
            .send(Event::Status("Phase delivered".into()))
            .unwrap();
        assert!(
            matches!(handle.receiver.recv_timeout(Duration::from_secs(2)).unwrap(),
            Event::Status(status) if status == "Phase delivered")
        );
        assert_eq!(state.lock().unwrap().status, "Saving answer…");

        events
            .send(Event::ChatUpdated {
                id: "document".into(),
                messages: vec![ChatMessage {
                    id: "answer".into(),
                    document_id: "document".into(),
                    role: "assistant".into(),
                    content: "Synthetic sender (page 1).".into(),
                    created_at: "2026-12-28".into(),
                }],
                busy: false,
                error: None,
            })
            .unwrap();
        events
            .send(Event::Status("Answer delivered".into()))
            .unwrap();
        assert!(
            matches!(handle.receiver.recv_timeout(Duration::from_secs(2)).unwrap(),
            Event::Status(status) if status == "Answer delivered")
        );
        {
            let state = state.lock().unwrap();
            assert!(!state.busy);
            assert!(state.input.is_empty());
            assert!(state.started.is_none());
            assert_eq!(state.messages[0].content, "Synthetic sender (page 1).");
        }
        // No root drain/update has run. Non-chat events must still be forwarded.
        events
            .send(Event::Status("Main-window event".into()))
            .unwrap();
        events.send(Event::Finished).unwrap();
        assert!(
            matches!(handle.receiver.recv_timeout(Duration::from_secs(2)).unwrap(),
            Event::Status(status) if status == "Main-window event")
        );
        assert!(matches!(
            handle
                .receiver
                .recv_timeout(Duration::from_secs(2))
                .unwrap(),
            Event::Finished
        ));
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

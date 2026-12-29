use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub schema_version: u32,
    pub general: General,
    pub inbox: Inbox,
    pub archive: Archive,
    pub ollama: OllamaConfig,
    pub provider: LlmProvider,
    pub codex: CodexConfig,
    pub ocr: Ocr,
    pub naming: Naming,
    pub notifications: Notifications,
    pub advanced: Advanced,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LlmProvider {
    #[default]
    Local,
    Codex,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct CodexConfig {
    pub analysis: ModelSelection,
    pub correction: ModelSelection,
    pub summary: ModelSelection,
    pub question: ModelSelection,
    pub question_web_search: bool,
    pub timeout_seconds: u64,
    pub context_tokens: usize,
    pub retries: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelSelection {
    pub model: String,
    pub reasoning: String,
}

impl Default for ModelSelection {
    fn default() -> Self {
        Self {
            model: String::new(),
            reasoning: "medium".into(),
        }
    }
}

impl From<String> for ModelSelection {
    fn from(model: String) -> Self {
        Self {
            model,
            ..Self::default()
        }
    }
}

pub(crate) fn valid_reasoning(effort: &str) -> bool {
    !effort.is_empty()
        && effort.len() <= 64
        && effort
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_' || c == b'-')
}

impl Default for CodexConfig {
    fn default() -> Self {
        Self {
            analysis: ModelSelection::default(),
            correction: ModelSelection::default(),
            summary: ModelSelection::default(),
            question: ModelSelection::default(),
            question_web_search: true,
            timeout_seconds: 180,
            context_tokens: 30000,
            retries: 2,
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct General {
    pub autostart: bool,
    pub start_minimized: bool,
    pub minimize_to_tray: bool,
    pub close_to_tray: bool,
    pub theme: String,
    pub language: String,
    pub setup_complete: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Inbox {
    pub path: PathBuf,
    pub process_existing: bool,
    pub recursive: bool,
    pub settle_seconds: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Archive {
    pub roots: Vec<PathBuf>,
    pub excluded_paths: Vec<PathBuf>,
    pub allow_new_directory_suggestions: bool,
    pub candidate_limit: usize,
    pub use_embeddings: bool,
    pub refresh_seconds: u64,
    pub hash_scan_enabled: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct OllamaConfig {
    pub base_url: String,
    pub analysis_model: String,
    pub correction_model: String,
    pub summary_model: String,
    pub question_model: String,
    pub embedding_model: String,
    pub timeout_seconds: u64,
    pub max_concurrent_requests: usize,
    pub context_tokens: usize,
    pub temperature: f32,
    pub retries: u32,
    pub executable: PathBuf,
    pub model_directory: PathBuf,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Ocr {
    pub mode: String,
    pub dpi: u32,
    pub languages: Vec<String>,
    pub llm_correction: bool,
    pub use_vision_when_available: bool,
    pub replace_pdf_text_layer: bool,
    pub max_pages: usize,
    pub max_pdf_mb: u64,
    pub process_timeout_seconds: u64,
    pub page_batch_size: usize,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Naming {
    pub template: String,
    pub date_format: String,
    pub max_filename_chars: usize,
    pub alternative_count: usize,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Notifications {
    pub enabled: bool,
    pub on_rename: bool,
    pub on_error: bool,
    pub on_duplicate: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Advanced {
    pub reconcile_seconds: u64,
    pub max_retries: u32,
    pub log_level: String,
    pub log_retention_days: usize,
}
impl Default for General {
    fn default() -> Self {
        Self {
            autostart: false,
            start_minimized: true,
            minimize_to_tray: true,
            close_to_tray: true,
            theme: "system".into(),
            language: "de".into(),
            setup_complete: false,
        }
    }
}
impl Default for Inbox {
    fn default() -> Self {
        let default = PathBuf::from(r"D:\Cloud\OneDrive\ScanSnap");
        Self {
            path: if default.exists() {
                default
            } else {
                PathBuf::new()
            },
            process_existing: true,
            recursive: false,
            settle_seconds: 3,
        }
    }
}
impl Default for Archive {
    fn default() -> Self {
        Self {
            roots: vec![],
            excluded_paths: vec![],
            allow_new_directory_suggestions: true,
            candidate_limit: 20,
            use_embeddings: false,
            refresh_seconds: 300,
            hash_scan_enabled: false,
        }
    }
}
impl Default for OllamaConfig {
    fn default() -> Self {
        Self {
            base_url: "http://localhost:11434".into(),
            analysis_model: String::new(),
            correction_model: String::new(),
            summary_model: String::new(),
            question_model: String::new(),
            embedding_model: String::new(),
            timeout_seconds: 180,
            max_concurrent_requests: 1,
            context_tokens: 30000,
            temperature: 0.1,
            retries: 2,
            executable: PathBuf::new(),
            model_directory: PathBuf::new(),
        }
    }
}
impl Default for Ocr {
    fn default() -> Self {
        Self {
            mode: "always".into(),
            dpi: 300,
            languages: vec!["deu".into(), "eng".into()],
            llm_correction: true,
            use_vision_when_available: true,
            replace_pdf_text_layer: false,
            max_pages: 500,
            max_pdf_mb: 250,
            process_timeout_seconds: 600,
            page_batch_size: 4,
        }
    }
}
impl Default for Naming {
    fn default() -> Self {
        Self {
            template: "{date} {description}".into(),
            date_format: "yyyy-MM-dd".into(),
            max_filename_chars: 79,
            alternative_count: 3,
        }
    }
}
impl Default for Notifications {
    fn default() -> Self {
        Self {
            enabled: true,
            on_rename: true,
            on_error: true,
            on_duplicate: true,
        }
    }
}
impl Default for Advanced {
    fn default() -> Self {
        Self {
            reconcile_seconds: 30,
            max_retries: 5,
            log_level: "info".into(),
            log_retention_days: 14,
        }
    }
}
impl Default for Config {
    fn default() -> Self {
        Self {
            schema_version: 1,
            general: General::default(),
            inbox: Inbox::default(),
            archive: Archive::default(),
            ollama: OllamaConfig::default(),
            provider: LlmProvider::default(),
            codex: CodexConfig::default(),
            ocr: Ocr::default(),
            naming: Naming::default(),
            notifications: Notifications::default(),
            advanced: Advanced::default(),
        }
    }
}
impl Config {
    pub fn analysis_model(&self) -> &str {
        match self.provider {
            LlmProvider::Local => &self.ollama.analysis_model,
            LlmProvider::Codex => &self.codex.analysis.model,
        }
    }
    pub fn load(app_dir: &Path) -> Result<Self> {
        let path = app_dir.join("config.toml");
        if !path.exists() {
            let config = Self::default();
            config.save(app_dir)?;
            return Ok(config);
        }
        let mut config: Self = toml::from_str(&std::fs::read_to_string(&path)?)
            .context("Invalid config.toml. Original file was left unchanged")?;
        config.validate()?;
        if !config.general.setup_complete && config.inbox.path.as_os_str().is_empty() {
            // A shipped generic template can still offer the real first-run
            // default. Nothing is monitored until the user completes setup.
            config.inbox.path = Inbox::default().path;
        }
        Ok(config)
    }
    pub fn validate(&self) -> Result<()> {
        if self.schema_version != 1 {
            bail!("Unsupported config schema version");
        }
        if !(1..=86400).contains(&self.codex.timeout_seconds)
            || !(2048..=1_048_576).contains(&self.codex.context_tokens)
            || self.codex.retries > 8
        {
            bail!("Invalid Codex timeout, context or retry limit");
        }
        for selection in [
            &self.codex.analysis,
            &self.codex.correction,
            &self.codex.summary,
            &self.codex.question,
        ] {
            if selection.model.len() > 256
                || selection.model.chars().any(char::is_control)
                || !valid_reasoning(&selection.reasoning)
            {
                bail!("Invalid Codex model or reasoning level");
            }
        }
        if self.provider == LlmProvider::Local {
            let url = reqwest::Url::parse(&self.ollama.base_url).context("Invalid Ollama URL")?;
            if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
                bail!("Ollama URL must use HTTP or HTTPS");
            }
            if !url.username().is_empty()
                || url.password().is_some()
                || url.query().is_some()
                || url.fragment().is_some()
            {
                bail!("Ollama URL must not contain credentials, query parameters or fragments");
            }
        }
        if !["system", "light", "dark"].contains(&self.general.theme.as_str()) {
            bail!("Theme must be system, light or dark");
        }
        if !["de", "en"].contains(&self.general.language.as_str()) {
            bail!("Language must be de or en");
        }
        if (self.provider == LlmProvider::Local
            && (!self.ollama.temperature.is_finite()
                || !(0.0..=2.0).contains(&self.ollama.temperature)
                || self.ollama.retries > 8
                || self.ollama.context_tokens > 1_048_576
                || self.ollama.timeout_seconds > 86400))
            || self.ocr.process_timeout_seconds > 86400
            || self.ocr.max_pages > 10000
            || self.ocr.max_pdf_mb > 16384
        {
            bail!("Resource limits exceed supported bounds; check Ollama and OCR settings");
        }
        if !(72..=600).contains(&self.ocr.dpi) {
            bail!("OCR DPI must be between 72 and 600");
        }
        if self.ocr.languages.is_empty()
            || self
                .ocr
                .languages
                .iter()
                .any(|l| !l.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        {
            bail!("Select valid installed OCR language codes");
        }
        if self.ocr.mode != "always" {
            bail!("Only fresh OCR mode 'always' is supported");
        }
        if self.ocr.max_pages == 0
            || self.ocr.max_pdf_mb == 0
            || self.ocr.page_batch_size == 0
            || self.ocr.process_timeout_seconds == 0
            || (self.provider == LlmProvider::Local
                && (self.ollama.timeout_seconds == 0 || self.ollama.context_tokens < 2048))
            || self.archive.candidate_limit == 0
            || self.advanced.reconcile_seconds < 3
            || self.inbox.settle_seconds == 0
        {
            bail!("Resource limits must be positive; reconciliation >= 3 seconds, context >= 2048");
        }
        if self.provider == LlmProvider::Local && self.ollama.max_concurrent_requests != 1 {
            bail!("This release processes one Ollama request at a time");
        }
        if !self.inbox.path.as_os_str().is_empty() && !self.inbox.path.is_absolute() {
            bail!("Inbox must be an absolute path");
        }
        if self.archive.excluded_paths.iter().any(|p| !p.is_absolute()) {
            bail!("Archive exclusions must be absolute paths");
        }
        if self.archive.candidate_limit > 256 {
            bail!("Directory candidate limit must be at most 256");
        }
        if self.provider == LlmProvider::Local
            && self.archive.use_embeddings
            && self.ollama.embedding_model.trim().is_empty()
        {
            bail!("Select an installed embedding model before enabling embeddings");
        }
        if !(24..=240).contains(&self.naming.max_filename_chars) {
            bail!("Filename limit must be 24–240 characters");
        }
        if self.naming.alternative_count > 3 {
            bail!("At most three alternative names are supported");
        }
        crate::naming::validate_template(&self.naming)?;
        for root in &self.archive.roots {
            if !root.is_absolute() {
                bail!("Archive roots must be absolute paths");
            }
            if !self.inbox.path.as_os_str().is_empty()
                && (root.starts_with(&self.inbox.path) || self.inbox.path.starts_with(root))
            {
                bail!("Inbox and archive roots must not overlap");
            }
        }
        Ok(())
    }
    pub fn save(&self, app_dir: &Path) -> Result<()> {
        self.validate()?;
        std::fs::create_dir_all(app_dir)?;
        let target = app_dir.join("config.toml");
        let temp = app_dir.join(format!("config.{}.tmp", uuid::Uuid::new_v4()));
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        use std::io::Write;
        file.write_all(toml::to_string_pretty(self)?.as_bytes())?;
        file.sync_all()?;
        drop(file);
        // Windows rename atomically replaces an existing regular file.
        if let Err(e) = std::fs::rename(&temp, &target) {
            let _ = std::fs::remove_file(&temp);
            return Err(e).context("Cannot atomically save portable configuration");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn provider_defaults_local_and_independent_task_choices_roundtrip() {
        let mut config: Config =
            toml::from_str("[ollama]\nanalysis_model = 'retained-local'\n").unwrap();
        assert_eq!(config.provider, LlmProvider::Local);
        assert!(config.codex.question_web_search);
        assert_eq!(config.analysis_model(), "retained-local");
        config.provider = LlmProvider::Codex;
        config.codex.analysis = ModelSelection {
            model: "cloud-analysis".into(),
            reasoning: "high".into(),
        };
        config.codex.question = ModelSelection {
            model: "cloud-chat".into(),
            reasoning: "low".into(),
        };
        config.codex.question_web_search = false;
        config.archive.use_embeddings = true;
        config.ollama.base_url = "unused-invalid-local-url".into();
        config.validate().unwrap();
        let serialized = toml::to_string(&config).unwrap();
        assert!(!serialized.contains("refresh_token") && !serialized.contains("access_token"));
        let restored: Config = toml::from_str(&serialized).unwrap();
        assert_eq!(restored.analysis_model(), "cloud-analysis");
        assert_eq!(restored.codex.question.reasoning, "low");
        assert!(!restored.codex.question_web_search);
        assert_eq!(restored.codex.analysis.reasoning, "high");
        assert_eq!(restored.ollama.analysis_model, "retained-local");
        let mut invalid = restored;
        invalid.codex.question.reasoning = "invalid effort\n".into();
        assert!(invalid.validate().is_err());
    }
    #[test]
    fn existing_configuration_defaults_new_language_and_job_models() {
        let config: Config =
            toml::from_str("[ollama]\nanalysis_model = 'existing:latest'\n").unwrap();
        assert_eq!(config.general.language, "de");
        assert!(config.ollama.summary_model.is_empty());
        assert!(config.ollama.question_model.is_empty());
        assert_eq!(config.ollama.analysis_model, "existing:latest");
        config.validate().unwrap();
        let mut invalid = config;
        invalid.general.language = "unknown".into();
        assert!(invalid.validate().is_err());
    }
    #[test]
    fn roundtrip_and_preserve_corrupt() {
        let dir = tempfile::tempdir().unwrap();
        let c = Config::load(dir.path()).unwrap();
        c.save(dir.path()).unwrap();
        assert_eq!(Config::load(dir.path()).unwrap().ocr.dpi, 300);
        std::fs::write(dir.path().join("config.toml"), "bad = [").unwrap();
        assert!(Config::load(dir.path()).is_err());
        assert_eq!(
            std::fs::read_to_string(dir.path().join("config.toml")).unwrap(),
            "bad = ["
        );
    }
}

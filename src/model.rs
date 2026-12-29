use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Metadata {
    pub document_date: Option<String>,
    pub sender: Option<String>,
    pub recipient: Option<String>,
    pub document_type: Option<String>,
    pub subject: Option<String>,
    pub reference: Option<String>,
    pub description: String,
    #[serde(default)]
    pub alternative_descriptions: Vec<String>,
    #[serde(default)]
    pub classification_terms: Vec<String>,
    #[serde(default)]
    pub summary: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detailed_summary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Destination {
    pub directory_id: String,
    pub path: String,
    pub reason: String,
    #[serde(default)]
    pub new_components: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct OcrLine {
    pub id: String,
    pub text: String,
    pub bbox: [f32; 4],
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct OcrPage {
    pub number: usize,
    pub width: f32,
    pub height: f32,
    pub original_text: String,
    pub lines: Vec<OcrLine>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentValue {
    pub kind: String,
    pub label: String,
    pub value: String,
    pub page: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub id: String,
    pub document_id: String,
    pub role: String,
    pub content: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CorrectionState {
    #[default]
    Pending,
    Completed,
    Fallback,
    Disabled,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Document {
    pub id: String,
    #[serde(default)]
    pub folder_profile_id: String,
    pub original_name: String,
    pub path: String,
    pub original_hash: String,
    pub current_hash: String,
    pub fallback_date: String,
    pub status: String,
    pub error: Option<String>,
    pub pages: Vec<OcrPage>,
    pub corrected_pages: Vec<OcrPage>,
    #[serde(default)]
    pub correction_state: CorrectionState,
    #[serde(default)]
    pub correction_fallback_pages: Vec<usize>,
    #[serde(default)]
    pub processing_warnings: Vec<String>,
    #[serde(default)]
    pub text_layer_rewrite_skipped: bool,
    pub metadata: Option<Metadata>,
    #[serde(default)]
    pub values: Vec<DocumentValue>,
    #[serde(default)]
    pub values_version: u32,
    pub names: Vec<String>,
    pub destinations: Vec<Destination>,
    pub duplicate_paths: Vec<String>,
    pub attempts: u32,
    pub retry_after: i64,
    pub modified_at: i64,
    #[serde(default)]
    pub created_at: Option<i64>,
}

impl Document {
    pub fn has_ocr_text(&self) -> bool {
        self.pages
            .iter()
            .chain(&self.corrected_pages)
            .any(|page| page.lines.iter().any(|line| !line.text.trim().is_empty()))
    }

    pub fn new(path: &std::path::Path, hash: String) -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            folder_profile_id: String::new(),
            original_name: path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into(),
            path: path.to_string_lossy().into(),
            original_hash: hash.clone(),
            current_hash: hash,
            fallback_date: chrono::Local::now().format("%Y-%m-%d").to_string(),
            status: "queued".into(),
            error: None,
            pages: vec![],
            corrected_pages: vec![],
            correction_state: CorrectionState::Pending,
            correction_fallback_pages: vec![],
            processing_warnings: vec![],
            text_layer_rewrite_skipped: false,
            metadata: None,
            values: vec![],
            values_version: 0,
            names: vec![],
            destinations: vec![],
            duplicate_paths: vec![],
            attempts: 0,
            retry_after: 0,
            modified_at: chrono::Utc::now().timestamp(),
            created_at: file_creation_timestamp(path),
        }
    }
}

pub(crate) fn file_creation_timestamp(path: &std::path::Path) -> Option<i64> {
    std::fs::metadata(path)
        .ok()?
        .created()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_secs()).ok())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Operation {
    pub id: String,
    pub document_id: String,
    pub kind: String,
    pub source: String,
    pub destination: String,
    pub hash: String,
    pub status: String,
    pub timestamp: String,
}

//! Profile-persisted table layouts, independent of the displayed column order.
use crate::model::Document;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Column {
    Original,
    Filename,
    Path,
    Ocr,
    Status,
    Created,
    Move,
}

impl Column {
    pub fn title(self) -> &'static str {
        match self {
            Self::Original => "Original filename",
            Self::Filename => "New filename",
            Self::Path => "New path",
            Self::Ocr => "OCR",
            Self::Status => "Status",
            Self::Created => "Creation date",
            Self::Move => "Move",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct TablePreferences {
    pub order: Vec<Column>,
    pub weights: Vec<f32>,
    pub sort: Column,
    pub descending: bool,
}

impl TablePreferences {
    pub fn new(history: bool) -> Self {
        let mut order = vec![
            Column::Original,
            Column::Filename,
            Column::Path,
            Column::Ocr,
            Column::Created,
        ];
        let mut weights = vec![0.22, 0.23, 0.27, 0.08, 0.13];
        if !history {
            order.swap(3, 4);
            weights = vec![0.22, 0.21, 0.23, 0.08, 0.08];
            order.push(Column::Status);
            weights.push(0.11);
            order.push(Column::Move);
            weights.push(0.07);
        }
        Self {
            order,
            weights,
            sort: Column::Created,
            descending: true,
        }
    }

    pub fn load(storage: Option<&dyn eframe::Storage>, history: bool) -> Self {
        let defaults = Self::new(history);
        let key = if history {
            "archive_table"
        } else {
            "inbox_table"
        };
        if let Some(saved) = storage
            .and_then(|s| s.get_string(key))
            .and_then(|s| serde_json::from_str::<Self>(&s).ok())
            .map(|mut saved| {
                if !history && !saved.order.contains(&Column::Status) {
                    let mut upgraded = saved.clone();
                    if let Some(index) = upgraded.order.iter().position(|c| *c == Column::Move) {
                        upgraded.order.insert(index, Column::Status);
                        upgraded
                            .weights
                            .insert(index.min(upgraded.weights.len()), 0.14);
                        if upgraded.valid(history) {
                            saved = upgraded;
                        }
                    }
                }
                saved
            })
            .filter(|s| s.valid(history))
        {
            return saved;
        }
        // Retain previously adjusted widths when upgrading the five-column UI.
        let mut result = defaults;
        if let Some(old) = storage
            .and_then(|s| s.get_string("table_weights"))
            .and_then(|s| serde_json::from_str::<[f32; 5]>(&s).ok())
            .filter(|w| w.iter().all(|v| v.is_finite() && *v > 0.0))
        {
            let columns = [
                Column::Original,
                Column::Filename,
                Column::Path,
                Column::Ocr,
                Column::Move,
            ];
            for (column, weight) in columns.into_iter().zip(old) {
                if let Some(index) = result.order.iter().position(|c| *c == column) {
                    result.weights[index] = weight;
                }
            }
        }
        result
    }

    pub fn valid(&self, history: bool) -> bool {
        let expected = Self::new(history).order;
        self.order.len() == expected.len()
            && expected
                .iter()
                .all(|c| self.order.iter().filter(|v| *v == c).count() == 1)
            && self.weights.len() == expected.len()
            && self.weights.iter().all(|v| v.is_finite() && *v > 0.0)
            && self.weights.iter().sum::<f32>().is_finite()
            && self.order.contains(&self.sort)
    }

    pub fn toggle_sort(&mut self, column: Column) {
        if self.sort == column {
            self.descending = !self.descending;
        } else {
            self.sort = column;
            self.descending = false;
        }
    }

    pub fn reorder(&mut self, column: Column, target: Column) {
        if let (Some(from), Some(to)) = (
            self.order.iter().position(|c| *c == column),
            self.order.iter().position(|c| *c == target),
        ) {
            let column = self.order.remove(from);
            let weight = self.weights.remove(from);
            self.order.insert(to, column);
            self.weights.insert(to, weight);
        }
    }
}

pub(super) fn creation_date(document: &Document) -> String {
    document
        .created_at
        .and_then(|t| chrono::DateTime::from_timestamp(t, 0))
        .map(|t| {
            t.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_else(|| "—".into())
}

pub(super) fn ocr_status(document: &Document) -> &'static str {
    if document.pages.is_empty() {
        "Pending"
    } else if document.correction_state == crate::model::CorrectionState::Fallback {
        "Fallback"
    } else {
        "Available"
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StatusIndicator {
    Waiting,
    Working,
    Complete,
    Attention,
}

pub(super) struct ProcessingStatus {
    pub label: &'static str,
    pub tooltip: &'static str,
    pub indicator: StatusIndicator,
}

pub(super) fn processing_status(document: &Document) -> ProcessingStatus {
    use StatusIndicator::*;
    let (label, tooltip, indicator) = match document.status.as_str() {
        "queued" => (
            "queued",
            "The document is waiting for processing to start.",
            Waiting,
        ),
        "importing" => (
            "Importing",
            "The PDF is being imported into the input folder.",
            Working,
        ),
        "OCR" | "ocr" => (
            "ocr",
            "Text is being recognized from the PDF pages using local OCR.",
            Working,
        ),
        "extracting_text" => (
            "Reading text",
            "Embedded text is being extracted from the digital PDF without OCR.",
            Working,
        ),
        "correcting" => (
            "correcting",
            "AI is checking and correcting the recognized text against the PDF pages.",
            Working,
        ),
        "analyzing" => (
            "analyzing",
            "The model is extracting document information and generating filename suggestions.",
            Working,
        ),
        "rewriting" => (
            "Updating PDF",
            "The recognized text layer is being written into a protected working copy of the PDF.",
            Working,
        ),
        "renaming" => (
            "Renaming",
            "The validated filename is being applied in the input folder with collision protection.",
            Working,
        ),
        "classifying" => (
            "Finding folder",
            "Archive folders are being evaluated to determine a suitable destination.",
            Working,
        ),
        "ready_to_file" | "duplicate" if document.error.is_none() => (
            "done",
            if document.status == "duplicate" {
                "Processing is complete. A duplicate was found; review it before moving the document."
            } else {
                "Processing is complete. Review the filename and destination; moving still requires your confirmation."
            },
            Complete,
        ),
        "retry_pending" => (
            "Retry pending",
            "Processing encountered a problem. An automatic retry is scheduled.",
            Waiting,
        ),
        "failed" => (
            "failed",
            "Processing failed. Review the error and retry when the problem is resolved.",
            Attention,
        ),
        "missing" => (
            "File missing",
            "The PDF can no longer be found at its saved location.",
            Attention,
        ),
        "ready_to_file" | "duplicate" => (
            "Review needed",
            "Processing finished with a problem. Review the details before moving the document.",
            Attention,
        ),
        _ => (
            "Review needed",
            "Review the document details for its current processing state.",
            Attention,
        ),
    };
    ProcessingStatus {
        label,
        tooltip,
        indicator,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::Storage;

    #[derive(Default)]
    struct MemoryStorage(std::collections::HashMap<String, String>);

    impl eframe::Storage for MemoryStorage {
        fn get_string(&self, key: &str) -> Option<String> {
            self.0.get(key).cloned()
        }
        fn set_string(&mut self, key: &str, value: String) {
            self.0.insert(key.into(), value);
        }
        fn flush(&mut self) {}
    }

    #[test]
    fn inbox_adds_status_between_ocr_and_move_without_changing_history() {
        let inbox = TablePreferences::new(false);
        assert_eq!(
            &inbox.order[4..],
            &[Column::Ocr, Column::Status, Column::Move]
        );
        assert!(!TablePreferences::new(true).order.contains(&Column::Status));
    }

    #[test]
    fn saved_inbox_layout_retains_order_widths_and_sort_when_status_is_added() {
        let mut old = TablePreferences::new(false);
        let index = old.order.iter().position(|c| *c == Column::Status).unwrap();
        old.order.remove(index);
        old.weights.remove(index);
        old.reorder(Column::Created, Column::Original);
        old.weights[0] = 0.42;
        old.sort = Column::Filename;
        old.descending = false;
        let mut storage = MemoryStorage::default();
        storage.set_string("inbox_table", serde_json::to_string(&old).unwrap());
        let upgraded = TablePreferences::load(Some(&storage), false);
        assert!(upgraded.valid(false));
        assert_eq!(upgraded.sort, old.sort);
        assert_eq!(upgraded.descending, old.descending);
        for (column, width) in old.order.iter().zip(&old.weights) {
            let index = upgraded.order.iter().position(|c| c == column).unwrap();
            assert_eq!(upgraded.weights[index], *width);
        }
        assert_eq!(
            upgraded
                .order
                .iter()
                .filter(|c| **c != Column::Status)
                .copied()
                .collect::<Vec<_>>(),
            old.order
        );
        storage.set_string("inbox_table", serde_json::to_string(&upgraded).unwrap());
        assert_eq!(TablePreferences::load(Some(&storage), false), upgraded);
    }

    #[test]
    fn phases_have_short_localized_labels_and_only_success_shows_a_checkmark() {
        let mut document = Document::new(std::path::Path::new("fixture.pdf"), "hash".into());
        for state in [
            "queued",
            "importing",
            "OCR",
            "ocr",
            "extracting_text",
            "correcting",
            "analyzing",
            "rewriting",
            "renaming",
            "classifying",
            "ready_to_file",
            "duplicate",
            "retry_pending",
            "failed",
            "missing",
            "unknown",
        ] {
            document.status = state.into();
            let status = processing_status(&document);
            assert_eq!(
                status.indicator == StatusIndicator::Complete,
                matches!(state, "ready_to_file" | "duplicate")
            );
            for language in ["de", "en"] {
                crate::ui_text::set_language(language);
                let label = crate::ui_text::tr(status.label);
                assert!(label.split_whitespace().count() <= 2, "{state}: {label}");
                assert!(crate::ui_text::tr(status.tooltip).len() > label.len());
                if language == "de" {
                    assert_ne!(crate::ui_text::tr(status.tooltip), status.tooltip);
                }
            }
        }
        document.status = "ready_to_file".into();
        document.error = Some("Destination lookup failed".into());
        assert_eq!(
            processing_status(&document).indicator,
            StatusIndicator::Attention
        );
        crate::ui_text::set_language("de");
    }

    #[test]
    fn layouts_require_a_complete_unique_column_set_and_valid_widths() {
        for history in [false, true] {
            let mut layout = TablePreferences::new(history);
            assert!(layout.valid(history));
            let width = layout.weights[0];
            layout.reorder(Column::Original, Column::Created);
            assert!(layout.valid(history));
            let index = layout
                .order
                .iter()
                .position(|c| *c == Column::Original)
                .unwrap();
            assert_eq!(layout.weights[index], width);
            layout.toggle_sort(Column::Filename);
            assert!(!layout.descending);
            layout.toggle_sort(Column::Filename);
            assert!(layout.descending);
            layout.order[0] = layout.order[1];
            assert!(!layout.valid(history));
            let mut layout = TablePreferences::new(history);
            layout.weights[0] = f32::NAN;
            assert!(!layout.valid(history));
            layout.weights[0] = 0.0;
            assert!(!layout.valid(history));
        }
    }

    #[test]
    fn legacy_documents_keep_working_and_creation_dates_survive_serialization() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("created.pdf");
        std::fs::write(&path, b"fixture").unwrap();
        let document = Document::new(&path, "fixture".into());
        assert_eq!(
            document.created_at,
            crate::model::file_creation_timestamp(&path)
        );
        let mut saved = serde_json::to_value(&document).unwrap();
        saved.as_object_mut().unwrap().remove("created_at");
        let legacy: Document = serde_json::from_value(saved).unwrap();
        assert_eq!(legacy.created_at, None);
        assert_eq!(creation_date(&legacy), "—");
        let restored: Document =
            serde_json::from_str(&serde_json::to_string(&document).unwrap()).unwrap();
        assert_eq!(restored.created_at, document.created_at);
    }
}

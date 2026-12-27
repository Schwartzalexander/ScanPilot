//! Profile-persisted table layouts, independent of the displayed column order.
use crate::model::Document;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Column {
    Original,
    Filename,
    Path,
    Ocr,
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
            let indices = if history {
                vec![0, 1, 2, 3]
            } else {
                vec![0, 1, 2, 3, 5]
            };
            for (index, weight) in indices.into_iter().zip(old) {
                result.weights[index] = weight;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layouts_require_a_complete_unique_column_set_and_valid_widths() {
        for history in [false, true] {
            let mut layout = TablePreferences::new(history);
            assert!(layout.valid(history));
            let width = layout.weights[0];
            layout.reorder(Column::Original, Column::Created);
            assert!(layout.valid(history));
            assert_eq!(layout.weights[4], width);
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

//! Correction is an optional enrichment, never a reason to discard fresh OCR.
//! Unverified model output is discarded in full for the affected page(s).
use crate::{
    config::Config,
    index,
    llm::LlmBackend,
    model::{CorrectionState, OcrPage},
    pdf::{PdfBackend, validate_pages},
};
use anyhow::{Result, ensure};
use std::path::{Path, PathBuf};

pub struct CorrectionResult {
    pub pages: Vec<OcrPage>,
    pub state: CorrectionState,
    pub fallback_pages: Vec<usize>,
    pub warnings: Vec<String>,
}

struct TemporaryImage(PathBuf);
impl Drop for TemporaryImage {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

pub fn validate_coverage(original: &[OcrPage], corrected: &[OcrPage]) -> Result<()> {
    validate_pages(original)?;
    validate_pages(corrected)?;
    ensure!(
        original.len() == corrected.len(),
        "Corrected OCR has incomplete page coverage"
    );
    for (before, after) in original.iter().zip(corrected) {
        ensure!(
            before.number == after.number
                && before.width == after.width
                && before.height == after.height
                && before.original_text == after.original_text
                && before.lines.len() == after.lines.len(),
            "Corrected OCR changed page identity or geometry"
        );
        ensure!(
            before
                .lines
                .iter()
                .zip(&after.lines)
                .all(|(a, b)| a.id == b.id && a.bbox == b.bbox),
            "Corrected OCR changed line identity, coverage or geometry"
        );
    }
    Ok(())
}

/// Checkpoint errors (cancellation/source changes) always propagate; they are
/// never treated as harmless model failures.
pub fn correct_document(
    pages: &[OcrPage],
    config: &Config,
    pdf: &dyn PdfBackend,
    llm: &dyn LlmBackend,
    source: &Path,
    app_dir: &Path,
    checkpoint: impl Fn() -> Result<()>,
) -> Result<CorrectionResult> {
    validate_pages(pages)?;
    checkpoint()?;
    if !config.ocr.llm_correction {
        return Ok(CorrectionResult {
            pages: pages.to_vec(),
            state: CorrectionState::Disabled,
            fallback_pages: vec![],
            warnings: vec![],
        });
    }
    let mut warnings = Vec::new();
    let vision = if config.ocr.use_vision_when_available {
        match llm.supports_vision() {
            Ok(supported) => supported,
            Err(_) => {
                checkpoint()?;
                warnings.push("Page-image correction is unavailable. Text-only correction was attempted instead.".into());
                false
            }
        }
    } else {
        false
    };
    let mut fallback_pages = Vec::new();
    let corrected = if vision {
        let workspace = app_dir.join("work");
        let mut corrected = Vec::with_capacity(pages.len());
        for page in pages {
            checkpoint()?;
            let rendered = (|| -> Result<Vec<u8>> {
                std::fs::create_dir_all(&workspace)?;
                index::canonical_directory(&workspace)?;
                let image = TemporaryImage(
                    workspace.join(format!(".scanpilot-vision-{}.png", uuid::Uuid::new_v4())),
                );
                std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&image.0)?;
                pdf.preview(source, page.number, 1.5, &image.0)?;
                ensure!(
                    std::fs::metadata(&image.0)?.len() <= 8 * 1024 * 1024,
                    "Page-image correction exceeds its resource limit"
                );
                Ok(std::fs::read(&image.0)?)
            })();
            checkpoint()?;
            let result = rendered.and_then(|png| {
                let changed = llm.correct_with_image(page, &png)?;
                // A single original page can have a non-one global number.
                let mut before = page.clone();
                let mut after = changed.clone();
                before.number = 1;
                after.number = 1;
                ensure!(changed.number == page.number, "Corrected page ID changed");
                validate_coverage(&[before], &[after])?;
                Ok(changed)
            });
            checkpoint()?;
            match result {
                Ok(page) => corrected.push(page),
                Err(_) => {
                    fallback_pages.push(page.number);
                    corrected.push(page.clone());
                }
            }
        }
        corrected
    } else {
        let result = llm.correct(pages).and_then(|corrected| {
            validate_coverage(pages, &corrected)?;
            Ok(corrected)
        });
        checkpoint()?;
        match result {
            Ok(corrected) => corrected,
            Err(_) => {
                fallback_pages.extend(pages.iter().map(|page| page.number));
                pages.to_vec()
            }
        }
    };
    checkpoint()?;
    validate_coverage(pages, &corrected)?;
    let state = if fallback_pages.is_empty() {
        CorrectionState::Completed
    } else {
        warnings.push(format!(
            "AI OCR correction could not be verified on page(s) {}. Complete fresh OCR is used instead; analysis, naming and filing remain available.",
            fallback_pages.iter().map(usize::to_string).collect::<Vec<_>>().join(", ")
        ));
        CorrectionState::Fallback
    };
    Ok(CorrectionResult {
        pages: corrected,
        state,
        fallback_pages,
        warnings,
    })
}

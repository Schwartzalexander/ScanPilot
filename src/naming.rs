use crate::{config::Naming, model::Metadata};
use anyhow::{Result, bail};
use chrono::{Datelike, NaiveDate};
use std::path::Path;

const FIELDS: &[&str] = &[
    "date",
    "description",
    "sender",
    "subject",
    "type",
    "reference",
    "year",
];

/// Default descriptions must not gain an addressee suffix merely because
/// recipient rules exist. Keep all factual metadata and meaningful wording.
pub(crate) fn without_recipient_suffixes(metadata: &Metadata) -> Result<Metadata> {
    let mut result = metadata.clone();
    let Some(recipient) = &metadata.recipient else {
        return Ok(result);
    };
    let separator = regex::Regex::new(r"(?i)\s+(?:und|and)\s+|[;&]")?;
    let title = regex::Regex::new(r"(?i)^(?:(?:herr|frau|mr|mrs|ms|dr|prof)\.?\s+)+")?;
    let mut suffixes = Vec::new();
    for name in separator.split(recipient) {
        let name = title.replace(name.trim(), "");
        let words: Vec<_> = name.split_whitespace().map(regex::escape).collect();
        if words.len() >= 2 {
            suffixes.push(regex::Regex::new(&format!(
                r"(?i)(?:\s+(?:(?:für|for|an|und|and)\s+)?\(?|\s*[-–—,:;(]\s*){}[). ]*$",
                words.join(r"\s+")
            ))?);
        }
    }
    for description in
        std::iter::once(&mut result.description).chain(result.alternative_descriptions.iter_mut())
    {
        for _ in 0..suffixes.len() {
            for pattern in &suffixes {
                if let Some(found) = pattern.find(description) {
                    let prefix = description[..found.start()]
                        .trim_end_matches([' ', '-', '–', '—', ',', ';', ':']);
                    if !prefix.is_empty() {
                        *description = prefix.to_owned();
                    }
                }
            }
        }
    }
    Ok(result)
}

pub fn validate_template(c: &Naming) -> Result<()> {
    if c.instructions.len() > 16384 {
        bail!("Naming rules must not exceed 16 KB");
    }
    let mut remaining = c.template.as_str();
    while let Some(start) = remaining.find('{') {
        let rest = &remaining[start + 1..];
        let Some(end) = rest.find('}') else {
            bail!("Unclosed template placeholder")
        };
        if !FIELDS.contains(&&rest[..end]) {
            bail!("Unknown template placeholder: {}", &rest[..end]);
        }
        remaining = &rest[end + 1..];
    }
    if remaining.contains('}') {
        bail!("Unexpected closing template brace");
    }
    if !["yyyy-MM-dd", "dd.MM.yyyy", "yyyyMMdd"].contains(&c.date_format.as_str()) {
        bail!("Date format must be yyyy-MM-dd, dd.MM.yyyy or yyyyMMdd");
    }
    Ok(())
}
pub fn valid_date(value: &str) -> Option<NaiveDate> {
    if value.len() != 10 {
        return None;
    }
    NaiveDate::parse_from_str(value, "%Y-%m-%d").ok()
}
/// Conservative fallback for a model that omits an explicitly labelled header
/// date. Only corrected/fresh first-page OCR is evidence, never scanner names or
/// the old PDF layer. Conflicting labelled dates remain ambiguous.
pub fn explicit_document_date(pages: &[crate::model::OcrPage]) -> Option<String> {
    let page = pages.first()?;
    let mut dates = std::collections::BTreeSet::new();
    for line in page.lines.iter().take(20) {
        if line.bbox[1] > page.height * 0.45 {
            continue;
        }
        let Some((label, value)) = line.text.split_once(':') else {
            continue;
        };
        let label = label.trim().to_lowercase();
        if ![
            "datum",
            "rechnungsdatum",
            "belegdatum",
            "ausstellungsdatum",
            "briefdatum",
            "date",
            "issue date",
            "invoice date",
            "document date",
        ]
        .contains(&label.as_str())
        {
            continue;
        }
        let value = value.trim().trim_end_matches(['.', ',', ';']);
        // The entire labelled value must be one date, not explanatory prose,
        // deadlines or an ambiguous range.
        let date = ["%d.%m.%Y", "%Y-%m-%d", "%d/%m/%Y"]
            .iter()
            .find_map(|format| NaiveDate::parse_from_str(value, format).ok());
        if let Some(date) = date {
            dates.insert(date.format("%Y-%m-%d").to_string());
        }
    }
    if dates.len() == 1 {
        dates.into_iter().next()
    } else {
        None
    }
}
pub fn sanitize(value: &str) -> String {
    let replaced = value
        .chars()
        .map(|c| {
            if c.is_control() || "<>:\"/\\|?*".contains(c) {
                ' '
            } else if ['–', '—', '‑'].contains(&c) {
                '-'
            } else {
                c
            }
        })
        .collect::<String>();
    let mut parts = Vec::new();
    for token in replaced.split_whitespace() {
        if ["-", "_"].contains(&token) && parts.last().is_some_and(|p| ["-", "_"].contains(p)) {
            continue;
        }
        parts.push(token);
    }
    parts.join(" ").trim_matches([' ', '.']).to_string()
}
pub fn validate_manual(value: &str, max: usize) -> Result<String> {
    if value.trim() != value
        || value.ends_with('.')
        || value.contains(['/', '\\'])
        || value
            .chars()
            .any(|c| c.is_control() || "<>:\"|?*".contains(c))
    {
        bail!("Filename contains invalid Windows characters or trailing whitespace");
    }
    let stem = without_pdf_extension(value);
    if stem.is_empty() || stem.ends_with([' ', '.']) || stem == "." || stem == ".." {
        bail!("Filename is empty or invalid");
    }
    let device = stem
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_uppercase();
    if ["CON", "PRN", "AUX", "NUL", "CLOCK$"].contains(&device.as_str())
        || (device.starts_with("COM") || device.starts_with("LPT"))
            && ["1", "2", "3", "4", "5", "6", "7", "8", "9", "¹", "²", "³"].contains(&&device[3..])
    {
        bail!("Reserved Windows device name");
    }
    let result = format!("{stem}.pdf");
    if result.encode_utf16().count() > max {
        bail!("Filename exceeds {max} UTF-16 characters");
    }
    Ok(result)
}
fn without_pdf_extension(mut value: &str) -> &str {
    while value.to_ascii_lowercase().ends_with(".pdf") {
        value = &value[..value.len() - 4];
    }
    value
}
fn shorten(value: &str, limit: usize) -> String {
    let mut n = 0;
    let truncated: String = value
        .chars()
        .take_while(|c| {
            n += c.len_utf16();
            n <= limit
        })
        .collect();
    if truncated.len() < value.len()
        && let Some(i) = truncated.rfind(' ')
        && i > truncated.len() / 2
    {
        return truncated[..i].trim_end_matches([' ', '.', '-']).into();
    }
    truncated.trim_end_matches([' ', '.', '-']).into()
}
pub fn generate(metadata: &Metadata, fallback: &str, config: &Naming) -> Result<Vec<String>> {
    validate_template(config)?;
    if metadata.description.trim().is_empty() {
        bail!("Model returned an empty description");
    }
    let date = metadata
        .document_date
        .as_deref()
        .and_then(valid_date)
        .or_else(|| valid_date(fallback))
        .ok_or_else(|| anyhow::anyhow!("Invalid persisted fallback date"))?;
    let date_format = match config.date_format.as_str() {
        "dd.MM.yyyy" => "%d.%m.%Y",
        "yyyyMMdd" => "%Y%m%d",
        _ => "%Y-%m-%d",
    };
    let mut names = vec![];
    for desc in std::iter::once(&metadata.description).chain(
        metadata
            .alternative_descriptions
            .iter()
            .take(config.alternative_count),
    ) {
        let mut value = if config.instructions.trim().is_empty() {
            config.template.clone()
        } else {
            without_pdf_extension(desc).to_string()
        };
        for (field, replacement) in [
            ("date", date.format(date_format).to_string()),
            ("year", date.year().to_string()),
            ("description", without_pdf_extension(desc).to_string()),
            ("sender", metadata.sender.clone().unwrap_or_default()),
            ("subject", metadata.subject.clone().unwrap_or_default()),
            ("type", metadata.document_type.clone().unwrap_or_default()),
            ("reference", metadata.reference.clone().unwrap_or_default()),
        ] {
            value = value.replace(&format!("{{{field}}}"), &replacement);
        }
        let stem = sanitize(&value);
        let stem = stem.trim_matches([' ', '-', '_', '.']);
        let name = validate_manual(
            &format!("{}.pdf", shorten(stem, config.max_filename_chars - 4)),
            config.max_filename_chars,
        )?;
        if !names
            .iter()
            .any(|n: &String| n.to_lowercase() == name.to_lowercase())
        {
            names.push(name);
        }
    }
    Ok(names)
}
pub fn available_path(
    dir: &Path,
    name: &str,
    max: usize,
    current: Option<&Path>,
) -> Result<std::path::PathBuf> {
    let name = validate_manual(name, max)?;
    let entries: Vec<_> = std::fs::read_dir(dir)?
        .filter_map(Result::ok)
        .filter(|e| current.is_none_or(|p| e.path() != p))
        .map(|e| e.file_name().to_string_lossy().to_lowercase())
        .collect();
    for i in 0..10000 {
        let candidate = if i == 0 {
            name.clone()
        } else {
            let suffix = format!(" ({i}).pdf");
            format!(
                "{}{}",
                shorten(&name[..name.len() - 4], max - suffix.len()),
                suffix
            )
        };
        if !entries.contains(&candidate.to_lowercase()) {
            return Ok(dir.join(candidate));
        }
    }
    bail!("Too many filename collisions")
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn default_recipient_suffix_cleanup_preserves_facts_and_description_content() {
        let metadata = Metadata {
            recipient: Some("Herr Alex Example und Frau Jennifer Maiden".into()),
            description: "Ladeanbieter Ladekarte Alex Example".into(),
            alternative_descriptions: vec![
                "Mobilfunk Tarifinformation für Alex Example".into(),
                "Bank Mitteilung (Jennifer Maiden)".into(),
                "Bank Mitteilung Alex Example und Jennifer Maiden".into(),
                "Unveränderte Beschreibung".into(),
                "Verein Alex Example Jahresbericht".into(),
                "Alex Example".into(),
            ],
            summary: "Factual summary naming Alex Example".into(),
            ..Default::default()
        };
        let cleaned = without_recipient_suffixes(&metadata).unwrap();
        assert_eq!(cleaned.description, "Ladeanbieter Ladekarte");
        assert_eq!(
            cleaned.alternative_descriptions,
            [
                "Mobilfunk Tarifinformation",
                "Bank Mitteilung",
                "Bank Mitteilung",
                "Unveränderte Beschreibung",
                "Verein Alex Example Jahresbericht",
                "Alex Example",
            ]
        );
        assert_eq!(cleaned.recipient, metadata.recipient);
        assert_eq!(cleaned.summary, metadata.summary);
        assert_eq!(metadata.description, "Ladeanbieter Ladekarte Alex Example");
    }

    #[test]
    fn descriptive_rules_use_complete_stem_without_a_second_date_and_still_validate() {
        let config = Naming {
            instructions: "Datum - Betreiber - Betrag - Preis pro kWh".into(),
            max_filename_chars: 160,
            ..Default::default()
        };
        let metadata = Metadata {
            description: "2026-12-29 - Ladeanbieter - 42,50 EUR - 0,49 EUR pro kWh.pdf".into(),
            ..Default::default()
        };
        assert_eq!(
            generate(&metadata, "2026-12-28", &config).unwrap()[0],
            metadata.description
        );
        let unsafe_metadata = Metadata {
            description: "CON".into(),
            ..Default::default()
        };
        assert!(generate(&unsafe_metadata, "2026-12-28", &config).is_err());
        let unsafe_metadata = Metadata {
            description: "../../Provider: 42,50 EUR".into(),
            ..Default::default()
        };
        let name = generate(&unsafe_metadata, "2026-12-28", &config)
            .unwrap()
            .remove(0);
        assert!(!name.contains(['/', '\\', ':']));
    }
    #[test]
    fn windows_safety() {
        for name in [
            "CON.pdf",
            "../x.pdf",
            "foo\\x",
            "NUL.txt.pdf",
            "test. ",
            "LPT¹.pdf",
            "a?.pdf",
        ] {
            assert!(validate_manual(name, 79).is_err(), "{name}");
        }
        assert_eq!(
            validate_manual("Überweisung.PDF", 79).unwrap(),
            "Überweisung.pdf"
        );
        assert_eq!(
            validate_manual("Invoice.pdf.PDF", 79).unwrap(),
            "Invoice.pdf"
        );
    }
    #[test]
    fn dates_unicode_and_collisions() {
        let m = Metadata {
            description: "Jahresabrechnung DKB Girokonto – Überweisung ".repeat(5),
            document_date: Some("2025-02-30".into()),
            ..Default::default()
        };
        let names = generate(&m, "2026-12-25", &Naming::default()).unwrap();
        assert!(names[0].starts_with("2026-12-25 "));
        assert!(names[0].encode_utf16().count() <= 79);
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("TEST.pdf"), "").unwrap();
        assert_eq!(
            available_path(d.path(), "test.pdf", 79, None)
                .unwrap()
                .file_name()
                .unwrap(),
            "test (1).pdf"
        );
    }
    #[test]
    fn missing_fields_do_not_leave_repeated_separators() {
        let config = Naming {
            template: "{date} - {sender} - {description} - {reference}".into(),
            ..Default::default()
        };
        let m = Metadata {
            description: "Rechnung".into(),
            ..Default::default()
        };
        assert_eq!(
            generate(&m, "2026-12-25", &config).unwrap()[0],
            "2026-12-25 - Rechnung.pdf"
        );
    }
    #[test]
    fn labelled_header_date_uses_only_unambiguous_fresh_evidence() {
        use crate::model::{OcrLine, OcrPage};
        let mut page = OcrPage {
            number: 1,
            width: 595.0,
            height: 842.0,
            original_text: "Datum: 01.01.1999".into(),
            lines: vec![OcrLine {
                id: "p1-l1".into(),
                text: "Datum: 17.11.2025".into(),
                bbox: [10.0, 100.0, 200.0, 115.0],
            }],
        };
        assert_eq!(
            explicit_document_date(&[page.clone()]).as_deref(),
            Some("2025-11-17")
        );
        page.lines.push(OcrLine {
            id: "p1-l2".into(),
            text: "Rechnungsdatum: 18.11.2025".into(),
            bbox: [10.0, 120.0, 200.0, 130.0],
        });
        assert_eq!(explicit_document_date(&[page.clone()]), None);
        page.lines[0].text = "Geburtsdatum: 17.11.2025".into();
        page.lines[1].text = "Fälligkeitsdatum: 18.11.2025".into();
        assert_eq!(explicit_document_date(&[page]), None);
    }
    #[test]
    fn model_descriptions_never_add_a_second_case_insensitive_pdf_extension() {
        let metadata = Metadata {
            description: "Rechnung.PDF".into(),
            ..Default::default()
        };
        assert_eq!(
            generate(&metadata, "2026-12-25", &Naming::default()).unwrap()[0],
            "2026-12-25 Rechnung.pdf"
        );
    }
}

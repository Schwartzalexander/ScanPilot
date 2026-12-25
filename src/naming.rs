use crate::{config::Naming, model::Metadata};
use anyhow::{Result, bail};
use chrono::{Datelike, NaiveDate};
use std::path::Path;

const FIELDS: &[&str] = &["date", "description", "sender", "subject", "type", "reference", "year"];
pub fn validate_template(c: &Naming) -> Result<()> {
    let mut remaining = c.template.as_str();
    while let Some(start) = remaining.find('{') {
        let rest = &remaining[start + 1..];
        let Some(end) = rest.find('}') else { bail!("Unclosed template placeholder") };
        if !FIELDS.contains(&&rest[..end]) { bail!("Unknown template placeholder: {}", &rest[..end]); }
        remaining = &rest[end + 1..];
    }
    if remaining.contains('}') { bail!("Unexpected closing template brace"); }
    if !["yyyy-MM-dd", "dd.MM.yyyy", "yyyyMMdd"].contains(&c.date_format.as_str()) {
        bail!("Date format must be yyyy-MM-dd, dd.MM.yyyy or yyyyMMdd");
    }
    Ok(())
}
pub fn valid_date(value: &str) -> Option<NaiveDate> {
    if value.len() != 10 { return None; }
    NaiveDate::parse_from_str(value, "%Y-%m-%d").ok()
}
pub fn sanitize(value: &str) -> String {
    value.chars().map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { ' ' } else { c })
        .collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ")
        .trim_matches([' ', '.']).to_string()
}
pub fn validate_manual(value: &str, max: usize) -> Result<String> {
    if value.trim() != value || value.ends_with('.') || value.contains(['/', '\\'])
        || value.chars().any(|c| c.is_control() || "<>:\"|?*".contains(c)) {
        bail!("Filename contains invalid Windows characters or trailing whitespace");
    }
    let stem = if value.to_lowercase().ends_with(".pdf") { &value[..value.len()-4] } else { value };
    if stem.is_empty() || stem.ends_with([' ', '.']) || stem == "." || stem == ".." {
        bail!("Filename is empty or invalid");
    }
    let device = stem.split('.').next().unwrap_or("").trim_end().to_uppercase();
    if ["CON", "PRN", "AUX", "NUL", "CLOCK$"].contains(&device.as_str())
        || (device.starts_with("COM") || device.starts_with("LPT")) &&
            ["1","2","3","4","5","6","7","8","9","¹","²","³"].contains(&&device[3..]) {
        bail!("Reserved Windows device name");
    }
    let result = format!("{stem}.pdf");
    if result.encode_utf16().count() > max { bail!("Filename exceeds {max} UTF-16 characters"); }
    Ok(result)
}
fn shorten(value: &str, limit: usize) -> String {
    let mut n = 0;
    let truncated: String = value.chars().take_while(|c| {
        n += c.len_utf16(); n <= limit
    }).collect();
    if truncated.len() < value.len() {
        if let Some(i) = truncated.rfind(' ') {
            if i > truncated.len()/2 { return truncated[..i].trim_end_matches([' ', '.', '-']).into(); }
        }
    }
    truncated.trim_end_matches([' ', '.', '-']).into()
}
pub fn generate(metadata: &Metadata, fallback: &str, config: &Naming) -> Result<Vec<String>> {
    validate_template(config)?;
    if metadata.description.trim().is_empty() { bail!("Model returned an empty description"); }
    let date = metadata.document_date.as_deref().and_then(valid_date)
        .or_else(|| valid_date(fallback)).ok_or_else(|| anyhow::anyhow!("Invalid persisted fallback date"))?;
    let date_format = match config.date_format.as_str() {
        "dd.MM.yyyy" => "%d.%m.%Y", "yyyyMMdd" => "%Y%m%d", _ => "%Y-%m-%d",
    };
    let mut names = vec![];
    for desc in std::iter::once(&metadata.description)
        .chain(metadata.alternative_descriptions.iter().take(config.alternative_count)) {
        let mut value = config.template.clone();
        for (field, replacement) in [
            ("date", date.format(date_format).to_string()), ("year", date.year().to_string()),
            ("description", desc.trim_end_matches(".pdf").to_string()),
            ("sender", metadata.sender.clone().unwrap_or_default()),
            ("subject", metadata.subject.clone().unwrap_or_default()),
            ("type", metadata.document_type.clone().unwrap_or_default()),
            ("reference", metadata.reference.clone().unwrap_or_default()),
        ] { value = value.replace(&format!("{{{field}}}"), &replacement); }
        let stem = sanitize(&value);
        let stem = stem.trim_matches([' ', '-', '_', '.']);
        let name = validate_manual(&format!("{}.pdf", shorten(stem, config.max_filename_chars - 4)),
            config.max_filename_chars)?;
        if !names.iter().any(|n: &String| n.to_lowercase() == name.to_lowercase()) { names.push(name); }
    }
    Ok(names)
}
pub fn available_path(dir: &Path, name: &str, max: usize, current: Option<&Path>) -> Result<std::path::PathBuf> {
    let name = validate_manual(name, max)?;
    let entries: Vec<_> = std::fs::read_dir(dir)?.filter_map(Result::ok)
        .filter(|e| current.is_none_or(|p| e.path() != p))
        .map(|e| e.file_name().to_string_lossy().to_lowercase()).collect();
    for i in 0..10000 {
        let candidate = if i == 0 { name.clone() } else {
            let suffix = format!(" ({i}).pdf");
            format!("{}{}", shorten(&name[..name.len()-4], max - suffix.len()), suffix)
        };
        if !entries.contains(&candidate.to_lowercase()) { return Ok(dir.join(candidate)); }
    }
    bail!("Too many filename collisions")
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn windows_safety() {
        for name in ["CON.pdf", "../x.pdf", "foo\\x", "NUL.txt.pdf", "test. ", "LPT¹.pdf", "a?.pdf"] {
            assert!(validate_manual(name,79).is_err(), "{name}");
        }
        assert_eq!(validate_manual("Überweisung.PDF",79).unwrap(),"Überweisung.pdf");
    }
    #[test]
    fn dates_unicode_and_collisions() {
        let m = Metadata { description: "Jahresabrechnung DKB Girokonto – Überweisung ".repeat(5),
            document_date: Some("2025-02-30".into()), ..Default::default() };
        let names = generate(&m,"2026-12-25",&Naming::default()).unwrap();
        assert!(names[0].starts_with("2026-12-25 "));
        assert!(names[0].encode_utf16().count() <= 79);
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("TEST.pdf"),"").unwrap();
        assert_eq!(available_path(d.path(),"test.pdf",79,None).unwrap().file_name().unwrap(),"test (1).pdf");
    }
}

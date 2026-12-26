//! Conservative, local extraction from the current OCR lines, never the stale
//! `original_text` retained alongside corrected OCR.
use crate::model::{DocumentValue, Metadata, OcrPage};
use regex::Regex;
use std::{collections::HashSet, sync::OnceLock};

pub const VERSION: u32 = 1;
const MAX_VALUES: usize = 1_000;
const MAX_TEXT: usize = 32 * 1024 * 1024;

struct Patterns {
    url: Regex,
    email: Regex,
    street: Regex,
    city: Regex,
    context: Regex,
    iban: Regex,
    bic: Regex,
    mixed: Regex,
    phone: Regex,
    date: Regex,
}

fn patterns() -> &'static Patterns {
    static PATTERNS: OnceLock<Patterns> = OnceLock::new();
    PATTERNS.get_or_init(|| Patterns {
        url: Regex::new(r#"(?i)\b(?:https?://|ftp://|www\.)[^\s<>"‘’“”]+"#).unwrap(),
        email: Regex::new(r"(?i)\b[A-Z0-9.!#$%&'*+/=?^_`{|}~-]+@[A-Z0-9](?:[A-Z0-9.-]*[A-Z0-9])?\.[A-Z]{2,63}\b").unwrap(),
        street: Regex::new(r"(?i)(?:[\p{L}][\p{L}.'’\-]*[ \t]+){0,5}(?:[\p{L}.'’\-]*(?:straße|strasse|str\.|weg|platz|allee|gasse|ring|ufer|chaussee|steig)|(?:am|an der|auf dem|unter den|in der)[ \t]+[\p{L}][\p{L}.'’ \t\-]{1,60})[ \t]+\d{1,5}[ \t]?[a-z]?(?:[ \t]*[-/][ \t]*\d{1,5}[a-z]?)?").unwrap(),
        city: Regex::new(r"(?i)^(?:(?:D|DE|A|AT|CH)[ -])?\d{4,5}[ \t]+[\p{L}][\p{L}.'’() /-]{1,80}$").unwrap(),
        context: Regex::new(r"(?i)(?P<label>\b(?:rechnungs(?:nummer|nr\.?|[- ]nr\.?)|invoice[ \t]*(?:number|no\.?|#)|kunden(?:nummer|nr\.?|[- ]nr\.?)|customer[ \t]*(?:number|id|no\.?)|vertrags(?:nummer|nr\.?|[- ]nr\.?)|contract[ \t]*(?:number|id|no\.?)|aktenzeichen|geschäftszeichen|vorgangs(?:nummer|nr\.?)|bestell(?:nummer|nr\.?)|order[ \t]*(?:number|id|no\.?)|referenz(?:nummer)?|reference|steuer(?:nummer|[- ]id)|ust[.-]?[ \t]*id(?:nr\.?)?|umsatzsteuer[ -]identifikationsnummer|tax[ \t]*(?:id|number)|iban|bic|swift|tan|pin|(?:aktivierungs|zugangs|sicherheits|bestätigungs|gutschein|tracking|sendungs)[- ]?(?:code|nummer)|code|id))(?:(?:[ \t]*[:=#][ \t]*)|[ \t]+)(?P<value>[^;\n|]{1,160})").unwrap(),
        iban: Regex::new(r"\b[A-Z]{2}[0-9]{2}(?:[ \t]?[A-Z0-9]){11,30}\b").unwrap(),
        bic: Regex::new(r"\b[A-Z]{6}[A-Z0-9]{2}(?:[A-Z0-9]{3})?\b").unwrap(),
        mixed: Regex::new(r"\b[A-Za-z0-9]+(?:[-_/.][A-Za-z0-9]+)*\b").unwrap(),
        phone: Regex::new(r"(?:\+|00)?[0-9](?:[0-9 \t()./-]{4,}[0-9])").unwrap(),
        date: Regex::new(r"^(?:\d{1,2}[./-]\d{1,2}[./-]\d{2,4}|\d{4}-\d{1,2}-\d{1,2})$").unwrap(),
    })
}

struct Collector {
    values: Vec<DocumentValue>,
    seen: HashSet<(String, String)>,
}

impl Collector {
    fn add(&mut self, kind: &str, label: &str, value: &str, page: usize) {
        let value = value.trim();
        if value.is_empty() || self.values.len() >= MAX_VALUES {
            return;
        }
        let mut key = value.split_whitespace().collect::<Vec<_>>().join(" ");
        if matches!(kind, "email" | "address") {
            key = key.to_lowercase();
        } else if kind == "phone" {
            key = value.chars().filter(|c| c.is_ascii_digit()).collect();
            if let Some(rest) = key.strip_prefix("00") {
                key = rest.to_owned();
            }
        } else if label == "IBAN" {
            key.retain(|c| !c.is_whitespace());
        }
        if self.seen.insert((kind.to_owned(), key)) {
            self.values.push(DocumentValue {
                kind: kind.to_owned(),
                label: label.to_owned(),
                value: value.to_owned(),
                page: Some(page),
            });
        }
    }
}

/// Extracts only text actually present in `pages.lines`. Callers choose corrected
/// pages when available; the historical `original_text` is deliberately ignored.
pub fn extract(pages: &[OcrPage], metadata: Option<&Metadata>) -> Vec<DocumentValue> {
    let p = patterns();
    let mut out = Collector {
        values: Vec::new(),
        seen: HashSet::new(),
    };
    let mut budget = MAX_TEXT;
    for page in pages {
        if budget == 0 || out.values.len() >= MAX_VALUES {
            break;
        }
        let mut text = String::new();
        for line in &page.lines {
            if budget == 0 {
                break;
            }
            let mut end = line.text.len().min(budget);
            while !line.text.is_char_boundary(end) {
                end -= 1;
            }
            text.push_str(&line.text[..end]);
            budget -= end;
            if budget > 0 {
                text.push('\n');
                budget -= 1;
            }
        }
        let mut occupied: Vec<(usize, usize)> = Vec::new();
        for m in p.url.find_iter(&text) {
            let value = trim_url(m.as_str());
            out.add("url", "URL", value, page.number);
            occupied.push((m.start(), m.end()));
        }
        for m in p.email.find_iter(&text) {
            if !overlaps(&occupied, m.start(), m.end()) {
                out.add("email", "Email", m.as_str(), page.number);
                occupied.push((m.start(), m.end()));
            }
        }
        addresses(&text, page.number, &mut out, &mut occupied);
        let mut cursor = 0;
        while let Some(caps) = p.context.captures(&text[cursor..]) {
            let m = caps.name("value").unwrap();
            let start = cursor + m.start();
            let end = cursor + m.end();
            cursor = end;
            let raw = m.as_str();
            let field_end = p.context.find(raw).map_or(raw.len(), |m| m.start());
            if field_end < raw.len() {
                cursor = start + field_end;
            }
            if overlaps(&occupied, start, start + field_end) {
                continue;
            }
            let label = code_label(&caps["label"]);
            let value = raw[..field_end].trim().trim_end_matches([',', ';']);
            let value = if label == "IBAN" {
                iban_prefix(value).unwrap_or(value)
            } else if label == "BIC" {
                p.bic.find(value).map_or(value, |m| m.as_str())
            } else {
                value
            };
            if !value.is_empty()
                && (value.chars().any(|c| c.is_ascii_digit())
                    || (label == "BIC" && p.bic.is_match(value))
                    || (label == "Code" && value.chars().any(char::is_alphanumeric)))
            {
                out.add("code", label, value, page.number);
                occupied.push((start, start + value.len()));
            }
        }
        for m in p.iban.find_iter(&text) {
            if overlaps(&occupied, m.start(), m.end()) {
                continue;
            }
            if let Some(value) = iban_prefix(m.as_str()) {
                out.add("code", "IBAN", value, page.number);
                occupied.push((m.start(), m.start() + value.len()));
            }
        }
        for m in p.mixed.find_iter(&text) {
            if overlaps(&occupied, m.start(), m.end()) {
                continue;
            }
            let value = m.as_str();
            let letters = value.chars().filter(|c| c.is_ascii_alphabetic()).count();
            let digits = value.chars().filter(|c| c.is_ascii_digit()).count();
            if value.len() >= 4
                && value.len() <= 100
                && letters > 0
                && digits > 0
                && (value.contains(['-', '_', '/'])
                    || value.chars().all(|c| !c.is_ascii_lowercase())
                    || (letters >= 2 && digits >= 2))
            {
                out.add("code", "Code", value, page.number);
                occupied.push((m.start(), m.end()));
            }
        }
        for m in p.phone.find_iter(&text) {
            if overlaps(&occupied, m.start(), m.end()) {
                continue;
            }
            let value = m.as_str().trim();
            let digits = value.chars().filter(|c| c.is_ascii_digit()).count();
            let line_start = text[..m.start()].rfind('\n').map_or(0, |i| i + 1);
            let prefix = text[line_start..m.start()].to_lowercase();
            let contextual = ["tel", "telefon", "phone", "mobil", "fax", "hotline"]
                .iter()
                .any(|word| prefix.contains(word));
            let formatted = value.starts_with('+')
                || value.starts_with("00")
                || (value.starts_with('0')
                    && (contextual || value.contains([' ', '/', '-', '(']) || value.len() >= 9));
            let line_end = text[m.end()..]
                .find('\n')
                .map_or(text.len(), |i| m.end() + i);
            let suffix = text[m.end()..line_end].trim_start();
            if (7..=15).contains(&digits)
                && (contextual || formatted)
                && !p.date.is_match(value)
                && !suffix.starts_with(['€', '%'])
                && !suffix.starts_with("EUR")
                && !suffix.starts_with(',')
                && !value.contains(',')
            {
                out.add("phone", "Phone", value, page.number);
            }
        }
        if let Some(reference) = metadata.and_then(|m| m.reference.as_deref()) {
            let reference = reference.trim();
            if !reference.is_empty()
                && reference.len() <= 160
                && let Some(start) = text.find(reference)
                && !overlaps(&occupied, start, start + reference.len())
                && !out.values.iter().any(|v| v.value == reference)
            {
                out.add("code", "Reference", reference, page.number);
            }
        }
    }
    out.values
}

fn overlaps(spans: &[(usize, usize)], start: usize, end: usize) -> bool {
    spans.iter().any(|&(a, b)| start < b && a < end)
}

fn trim_url(mut value: &str) -> &str {
    loop {
        let previous = value;
        value = value.trim_end_matches(['.', ',', ';', ':', '!', '?', '\'', '’']);
        for (open, close) in [('(', ')'), ('[', ']'), ('{', '}')] {
            if value.ends_with(close) && value.matches(close).count() > value.matches(open).count()
            {
                value = &value[..value.len() - close.len_utf8()];
            }
        }
        if value == previous {
            return value;
        }
    }
}

fn code_label(label: &str) -> &'static str {
    let label = label.to_lowercase();
    if label == "iban" {
        "IBAN"
    } else if label == "bic" || label == "swift" {
        "BIC"
    } else if label == "pin" {
        "PIN"
    } else if label == "tan" {
        "TAN"
    } else if label.starts_with("rechnung") || label.starts_with("invoice") {
        "Invoice number"
    } else if label.starts_with("kunden") || label.starts_with("customer") {
        "Customer number"
    } else if label.starts_with("vertrag") || label.starts_with("contract") {
        "Contract number"
    } else if label.contains("steuer") || label.starts_with("ust") || label.starts_with("tax") {
        "Tax identifier"
    } else if label.starts_with("refer") {
        "Reference"
    } else {
        "Code"
    }
}

fn iban_prefix(value: &str) -> Option<&str> {
    if value.len() < 4
        || !value.as_bytes()[..2].iter().all(u8::is_ascii_uppercase)
        || !value.as_bytes()[2..4].iter().all(u8::is_ascii_digit)
    {
        return None;
    }
    let length = match &value[..2] {
        "DE" => 22,
        "AT" => 20,
        "CH" => 21,
        "GB" | "IE" => 22,
        "FR" | "IT" | "GR" => 27,
        "ES" => 24,
        "NL" => 18,
        "BE" => 16,
        "LU" => 20,
        "PL" => 28,
        "PT" => 25,
        "DK" | "FI" => 18,
        "NO" => 15,
        "SE" => 24,
        "CZ" | "SK" => 24,
        _ => return None,
    };
    let mut count = 0;
    for (i, c) in value.char_indices() {
        if c.is_ascii_alphanumeric() {
            count += 1;
            if count == length {
                return Some(&value[..i + c.len_utf8()]);
            }
        }
    }
    None
}

fn addresses(text: &str, page: usize, out: &mut Collector, occupied: &mut Vec<(usize, usize)>) {
    let p = patterns();
    let mut offset = 0;
    let lines: Vec<(usize, &str)> = text
        .split_inclusive('\n')
        .map(|line| {
            let result = (offset, line.trim_end_matches(['\n', '\r']));
            offset += line.len();
            result
        })
        .collect();
    for (index, &(offset, line)) in lines.iter().enumerate() {
        let Some(street) = p.street.find(line) else {
            continue;
        };
        let tail = line[street.end()..].trim().trim_start_matches(',').trim();
        let end = if p.city.is_match(tail) {
            offset + line.trim_end().len()
        } else if tail.is_empty() {
            let next = (index + 1..=(index + 2).min(lines.len().saturating_sub(1)))
                .find(|&i| !lines[i].1.trim().is_empty());
            let Some(i) = next.filter(|&i| p.city.is_match(lines[i].1.trim())) else {
                continue;
            };
            lines[i].0 + lines[i].1.trim_end().len()
        } else {
            continue;
        };
        let mut start = offset + street.start();
        // Include only immediately adjacent, plausible recipient/company lines.
        // Never synthesize names or reflow source text.
        if street.start() == line.len() - line.trim_start().len() && index > 0 {
            for i in (index.saturating_sub(2)..index).rev() {
                let recipient = lines[i].1.trim();
                if recipient.is_empty()
                    || recipient.len() > 100
                    || matches!(
                        recipient.to_lowercase().as_str(),
                        "rechnung"
                            | "invoice"
                            | "anschrift"
                            | "adresse"
                            | "absender"
                            | "empfänger"
                            | "lieferadresse"
                            | "rechnungsadresse"
                    )
                    || recipient.contains([':', '@', '/', '=', ';'])
                    || recipient.chars().any(|c| c.is_ascii_digit())
                    || !recipient.chars().next().is_some_and(char::is_uppercase)
                    || recipient.split_whitespace().count() > 7
                    || recipient.ends_with(['.', '!', '?'])
                {
                    break;
                }
                start = lines[i].0 + lines[i].1.len() - lines[i].1.trim_start().len();
            }
        }
        if !overlaps(occupied, start, end) {
            out.add("address", "Postal address", &text[start..end], page);
            occupied.push((start, end));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::OcrLine;

    fn page(number: usize, text: &str) -> OcrPage {
        OcrPage {
            number,
            lines: text
                .lines()
                .map(|text| OcrLine {
                    text: text.into(),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }
    }

    fn of_kind<'a>(values: &'a [DocumentValue], kind: &str) -> Vec<&'a str> {
        values
            .iter()
            .filter(|v| v.kind == kind)
            .map(|v| v.value.as_str())
            .collect()
    }

    #[test]
    fn email_and_url_punctuation_and_balanced_parentheses() {
        let values = extract(
            &[page(
                1,
                "Kontakt: anna.mueller+post@example.de,\n(https://example.de/info).\nwww.example.org/a_(b).",
            )],
            None,
        );
        assert_eq!(of_kind(&values, "email"), ["anna.mueller+post@example.de"]);
        assert_eq!(
            of_kind(&values, "url"),
            ["https://example.de/info", "www.example.org/a_(b)"]
        );
    }

    #[test]
    fn unicode_multiline_and_inline_addresses() {
        let values = extract(
            &[page(
                2,
                "Frau Müller\nÄußere Straße 12a\n80331 München\n\nAm Grünen Hügel 7, 10115 Berlin",
            )],
            None,
        );
        assert_eq!(
            of_kind(&values, "address"),
            [
                "Frau Müller\nÄußere Straße 12a\n80331 München",
                "Am Grünen Hügel 7, 10115 Berlin"
            ]
        );
        assert!(values.iter().all(|v| v.page == Some(2)));
    }

    #[test]
    fn contextual_codes_preserve_value_and_iban() {
        let values = extract(
            &[page(
                1,
                "Rechnungsnummer: RE-2026-001\nKundennummer: 0012345\nVertragsnummer: Mein Vertrag 42\nSteuernummer: 12/345/67890\nIBAN: DE89 3704 0044 0532 0130 00\nBIC: COBADEFFXXX\nPIN: 0012\nTAN: 987654\nCode: Willkommen zu Hause",
            )],
            None,
        );
        let codes = of_kind(&values, "code");
        for expected in [
            "RE-2026-001",
            "0012345",
            "Mein Vertrag 42",
            "12/345/67890",
            "DE89 3704 0044 0532 0130 00",
            "COBADEFFXXX",
            "0012",
            "987654",
            "Willkommen zu Hause",
        ] {
            assert!(codes.contains(&expected), "Missing {expected}: {codes:?}");
        }
        assert!(of_kind(&values, "phone").is_empty());
    }

    #[test]
    fn international_and_domestic_phones() {
        let values = extract(
            &[page(
                1,
                "Telefon: +49 (0)30 1234-5678\nPhone: +1 (202) 555-0123\nFax: 0044 20 7946 0958\nMobil: 0176 / 12345678",
            )],
            None,
        );
        assert_eq!(
            of_kind(&values, "phone"),
            [
                "+49 (0)30 1234-5678",
                "+1 (202) 555-0123",
                "0044 20 7946 0958",
                "0176 / 12345678"
            ]
        );
    }

    #[test]
    fn ordinary_numbers_dates_amounts_and_iban_are_not_phones() {
        let values = extract(
            &[page(
                1,
                "Am 01.12.2026 bezahlt.\n2026-12-01\nBetrag 01234.56 EUR\n012345678,90 EUR\n10000000 Menschen\nIBAN DE89 3704 0044 0532 0130 00\n12345 Berlin",
            )],
            None,
        );
        assert!(of_kind(&values, "phone").is_empty(), "{values:?}");
    }

    #[test]
    fn deduplicates_across_pages_retaining_first_page() {
        let values = extract(
            &[
                page(1, "a@example.de\nwww.example.de\nCode: AB-1234"),
                page(2, "a@example.de\nwww.example.de\nCode: AB-1234"),
            ],
            None,
        );
        assert_eq!(values.len(), 3);
        assert!(values.iter().all(|v| v.page == Some(1)));
    }

    #[test]
    fn metadata_must_be_grounded_and_old_original_is_ignored() {
        let mut current = page(1, "Reference text: Actual Reference\nnew@example.de");
        current.original_text = "old@example.de\nMissing-1234".into();
        let metadata = Metadata {
            reference: Some("Missing-1234".into()),
            ..Default::default()
        };
        let values = extract(&[current.clone()], Some(&metadata));
        assert!(
            !values
                .iter()
                .any(|v| v.value.contains("old@") || v.value == "Missing-1234")
        );
        let metadata = Metadata {
            reference: Some("Actual Reference".into()),
            ..Default::default()
        };
        assert!(
            extract(&[current], Some(&metadata))
                .iter()
                .any(|v| v.value == "Actual Reference")
        );
        let original_only = OcrPage {
            original_text: "old@example.de".into(),
            ..Default::default()
        };
        assert!(extract(&[original_only], None).is_empty());
    }

    #[test]
    fn empty_and_ordinary_text_have_no_values() {
        assert!(extract(&[], None).is_empty());
        assert!(
            extract(
                &[page(
                    1,
                    "Dies ist ein gewöhnlicher Brief.\nVielen Dank für Ihre Nachricht."
                )],
                None
            )
            .is_empty()
        );
    }

    #[test]
    fn generic_codes_and_unlabelled_iban() {
        let values = extract(
            &[page(
                1,
                "AB-1234 und XYZ9876 sowie abc1234\nDE89 3704 0044 0532 0130 00",
            )],
            None,
        );
        assert_eq!(
            of_kind(&values, "code"),
            [
                "DE89 3704 0044 0532 0130 00",
                "AB-1234",
                "XYZ9876",
                "abc1234"
            ]
        );
    }

    #[test]
    fn adjacent_context_fields_and_iban_trailing_prose() {
        let values = extract(
            &[page(
                1,
                "Rechnungsnummer: 123 Kundennummer: 456\nIBAN: DE89 3704 0044 0532 0130 00 bitte verwenden\nBIC: COBADEFFXXX Bank",
            )],
            None,
        );
        assert_eq!(
            of_kind(&values, "code"),
            ["123", "456", "DE89 3704 0044 0532 0130 00", "COBADEFFXXX"]
        );
    }

    #[test]
    fn output_is_bounded() {
        let text = (0..1100)
            .map(|i| format!("test{i}@example.de\n"))
            .collect::<String>();
        assert_eq!(extract(&[page(1, &text)], None).len(), MAX_VALUES);
    }
}

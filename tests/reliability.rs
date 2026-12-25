use scanpilot::{
    config::Config,
    model::{Document, Metadata},
    naming,
    store::Store,
};

#[test]
fn metadata_cannot_escape_inbox_via_filename() {
    let m = Metadata {
        description: r"..\..\Windows\System32\CON <script> Rechnung".into(),
        document_date: Some("2026-12-25".into()),
        alternative_descriptions: vec!["/tmp/evil.pdf".into(), "Überweisung 😀 12345".into()],
        ..Default::default()
    };
    let names = naming::generate(&m, "2026-12-25", &Default::default()).unwrap();
    assert_eq!(names.len(), 3);
    for name in names {
        assert!(!name.contains(['\\', '/', '<', '>']));
        assert!(name.starts_with("2026-12-25 "));
        assert!(name.encode_utf16().count() <= 79);
        assert!(!name.ends_with(".pdf.pdf"));
    }
}

#[test]
fn restart_preserves_stage_and_stable_identity() {
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("state.db");
    let mut doc = Document::new(&temp.path().join("scanner-1999-01-01.pdf"), "hash".into());
    doc.status = "retry_pending".into();
    doc.pages = vec![scanpilot::model::OcrPage {
        number: 1,
        original_text: "Synthetic only".into(),
        ..Default::default()
    }];
    doc.metadata = Some(Metadata {
        description: "Synthetic invoice".into(),
        ..Default::default()
    });
    Store::open(&db).unwrap().save(&doc).unwrap();
    let stored = Store::open(&db).unwrap().documents().unwrap().remove(0);
    assert_eq!(stored.id, doc.id);
    assert_eq!(stored.pages.len(), 1);
    assert_eq!(stored.status, "retry_pending");
    assert_eq!(stored.fallback_date, doc.fallback_date);
}

#[test]
fn config_rejects_unsafe_or_unsupported_options() {
    let mut c = Config::default();
    c.ollama.base_url = "file:///C:/Windows".into();
    assert!(c.validate().is_err());
    c = Config::default();
    c.naming.template = "{unknown}".into();
    assert!(c.validate().is_err());
    c = Config::default();
    c.archive.use_embeddings = true;
    assert!(
        c.validate().is_err(),
        "Embedding retrieval requires an explicitly selected embedding model"
    );
    c = Config::default();
    c.ocr.languages = vec!["deu;shutdown".into()];
    assert!(c.validate().is_err());
}

#[test]
fn nonexistent_date_uses_persisted_date_not_scanner_filename() {
    let m = Metadata {
        description: "Rechnung".into(),
        document_date: Some("2026-13-02".into()),
        ..Default::default()
    };
    assert_eq!(
        naming::generate(&m, "2026-12-25", &Default::default()).unwrap()[0],
        "2026-12-25 Rechnung.pdf"
    );
}

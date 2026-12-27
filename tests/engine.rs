use anyhow::{Result, bail};
use scanpilot::{
    config::Config,
    engine::{self, Command, EngineHandle, Event},
    filing,
    model::{Document, OcrLine, OcrPage},
    store::Store,
};
use std::{
    fs,
    path::PathBuf,
    time::{Duration, Instant},
};

fn synthetic_pdf() -> Vec<u8> {
    let mut bytes = b"%PDF-1.4\n".to_vec();
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] >>",
    ];
    let mut offsets = vec![];
    for (index, object) in objects.iter().enumerate() {
        offsets.push(bytes.len());
        bytes.extend_from_slice(format!("{} 0 obj\n{object}\nendobj\n", index + 1).as_bytes());
    }
    let xref = bytes.len();
    bytes.extend_from_slice(b"xref\n0 4\n0000000000 65535 f \n");
    for offset in offsets {
        bytes.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    bytes.extend_from_slice(
        format!("trailer\n<< /Size 4 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
    );
    bytes
}

fn snapshot(
    handle: &EngineHandle,
    predicate: impl Fn(&[Document]) -> bool,
) -> Result<Vec<Document>> {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let event = handle
            .receiver
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))?;
        match event {
            Event::Snapshot { documents, .. } if predicate(&documents) => return Ok(documents),
            Event::Error(error) => bail!("Worker error: {error}"),
            Event::Finished => bail!("Worker exited unexpectedly"),
            _ => {}
        }
    }
}

fn stop(handle: EngineHandle) -> Result<()> {
    handle.sender.send(Command::Exit)?;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if matches!(
            handle
                .receiver
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))?,
            Event::Finished
        ) {
            return Ok(());
        }
    }
}

fn fixture() -> Result<(tempfile::TempDir, PathBuf, Config)> {
    let temporary = tempfile::tempdir()?;
    let app = temporary.path().join("app");
    let inbox = temporary.path().join("inbox");
    let archive = temporary.path().join("archive");
    for path in [&app, &inbox, &archive] {
        fs::create_dir(path)?;
    }
    let mut config = Config::default();
    config.inbox.path = inbox;
    config.archive.roots = vec![archive];
    config.notifications.enabled = false;
    config.general.setup_complete = false;
    Ok((temporary, app, config))
}

#[test]
fn manual_copy_import_rename_undo_restart_without_ocr_runtime() -> Result<()> {
    let (temporary, app, config) = fixture()?;
    let external = temporary.path().join("External.PdF");
    fs::write(&external, synthetic_pdf())?;
    let original_hash = filing::hash_file(&external)?;
    let handle = engine::spawn(app.clone(), config.clone())?;
    handle.sender.send(Command::Import {
        paths: vec![external.clone()],
        copy: true,
    })?;
    let documents = snapshot(&handle, |documents| documents.len() == 1)?;
    let id = documents[0].id.clone();
    assert!(external.exists());
    assert_eq!(documents[0].current_hash, original_hash);
    assert_eq!(documents[0].status, "queued");
    let original_path = documents[0].path.clone();
    handle.sender.send(Command::Rename {
        id: id.clone(),
        name: "Überweisung.pdf".into(),
    })?;
    snapshot(&handle, |documents| {
        documents.len() == 1 && documents[0].path.ends_with("Überweisung.pdf")
    })?;
    let operation = scanpilot::store::Store::open(&app.join("state.db"))?
        .operations()?
        .into_iter()
        .find(|operation| operation.kind == "rename")
        .unwrap();
    handle.sender.send(Command::Undo(operation.id))?;
    snapshot(&handle, |documents| {
        documents.len() == 1 && documents[0].path == original_path
    })?;
    stop(handle)?;
    let handle = engine::spawn(app.clone(), config)?;
    let documents = snapshot(&handle, |documents| documents.len() == 1)?;
    assert_eq!(documents[0].id, id);
    assert!(
        documents[0].pages.is_empty(),
        "Setup-disabled manual commands must not invoke OCR"
    );
    assert_eq!(filing::hash_file(&external)?, original_hash);
    assert_eq!(
        filing::hash_file(std::path::Path::new(&documents[0].path))?,
        original_hash
    );
    stop(handle)?;
    Ok(())
}

#[test]
fn watcher_arrival_mocked_ollama_external_rename_and_restart_preserve_identity() -> Result<()> {
    use serde_json::json;
    use std::{
        io::{Read, Write},
        net::TcpListener,
    };

    let (_temporary, app, mut config) = fixture()?;
    let listener = TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    config.ollama.base_url = format!("http://{}", listener.local_addr()?);
    config.ollama.analysis_model = "mock-local".into();
    config.ollama.retries = 0;
    config.ollama.timeout_seconds = 3;
    config.ocr.llm_correction = false;
    config.general.setup_complete = true;
    config.inbox.settle_seconds = 1;
    config.advanced.reconcile_seconds = 3;
    let server = std::thread::spawn(move || -> Result<usize> {
        let deadline = Instant::now() + Duration::from_secs(15);
        for request_number in 0..3 {
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(error)
                        if error.kind() == std::io::ErrorKind::WouldBlock
                            && Instant::now() < deadline =>
                    {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(error) => return Err(error.into()),
                }
            };
            stream.set_nonblocking(false)?;
            stream.set_read_timeout(Some(Duration::from_secs(3)))?;
            let mut headers = Vec::new();
            while !headers.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                stream.read_exact(&mut byte)?;
                headers.push(byte[0]);
                if headers.len() > 64 * 1024 {
                    bail!("Oversized mock HTTP header");
                }
            }
            let headers = String::from_utf8(headers)?.to_lowercase();
            let length = headers
                .lines()
                .find_map(|line| line.strip_prefix("content-length:"))
                .unwrap_or("0")
                .trim()
                .parse::<usize>()?;
            let mut bytes = vec![0; length];
            stream.read_exact(&mut bytes)?;
            let request: serde_json::Value = serde_json::from_slice(&bytes)?;
            let input: serde_json::Value =
                serde_json::from_str(request["messages"][1]["content"].as_str().unwrap())?;
            let content = if request_number == 0 {
                assert!(
                    input["parts"].is_array(),
                    "First call must analyze cached synthetic OCR"
                );
                json!({
                    "document_date":"2026-12-25", "sender":null, "recipient":null,
                    "document_type":"Invoice", "subject":null, "reference":null,
                    "description":"Synthetic invoice", "alternative_descriptions":[],
                    "classification_terms":["Archive"], "summary":"Synthetic fixture"
                })
            } else if request_number == 1 {
                assert!(
                    input["excerpt"]
                        .as_str()
                        .unwrap()
                        .contains("Synthetic invoice")
                );
                json!({"summary":"Detailed synthetic fixture", "short_summary":"Synthetic fixture"})
            } else {
                let directory_id = input["candidates"][0]["id"].as_str().unwrap();
                json!({"destinations":[{"directory_id":directory_id,"reason":"Synthetic archive","new_components":[]}]})
            };
            let response =
                json!({"done":true,"message":{"content":content.to_string()}}).to_string();
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                response.len(),
                response
            )?;
        }
        Ok(3)
    });

    let handle = engine::spawn(app.clone(), config.clone())?;
    snapshot(&handle, |documents| documents.is_empty())?;
    let path = config.inbox.path.join("scanner.pdf");
    fs::write(&path, b"%PDF-1.4\nunfinished scanner write")?;
    handle.sender.send(Command::Refresh)?;
    snapshot(&handle, |documents| documents.is_empty())?;
    fs::write(&path, synthetic_pdf())?;
    // Inject persisted OCR to test the real watcher/network/restart pipeline
    // independently of optional native OCR runtimes.
    let mut document = Document::new(&path.canonicalize()?, filing::hash_file(&path)?);
    document.pages = vec![OcrPage {
        number: 1,
        width: 100.0,
        height: 100.0,
        original_text: String::new(),
        lines: vec![OcrLine {
            id: "p1-l1".into(),
            text: "Synthetic invoice".into(),
            bbox: [1.0, 1.0, 90.0, 10.0],
        }],
    }];
    Store::open(&app.join("state.db"))?.save(&document)?;
    let documents = snapshot(&handle, |documents| {
        documents.len() == 1
            && documents[0].status == "ready_to_file"
            && !documents[0].destinations.is_empty()
    })?;
    assert_eq!(documents[0].id, document.id);
    assert_eq!(
        documents[0].metadata.as_ref().unwrap().detailed_summary,
        "Detailed synthetic fixture",
        "Detailed summary must be generated and saved without a UI summary request"
    );
    assert!(!path.exists());
    assert_eq!(server.join().expect("Mock server panicked")?, 3);

    let external_name = config.inbox.path.join("External user rename.pdf");
    fs::rename(&documents[0].path, &external_name)?;
    let documents = snapshot(&handle, |documents| {
        documents.len() == 1
            && documents[0].status == "ready_to_file"
            && documents[0].path.ends_with("External user rename.pdf")
    })?;
    assert_eq!(documents[0].id, document.id);
    stop(handle)?;
    let handle = engine::spawn(app.clone(), config)?;
    let documents = snapshot(&handle, |documents| {
        documents.len() == 1 && documents[0].status == "ready_to_file"
    })?;
    assert_eq!(documents[0].id, document.id);
    assert_eq!(documents[0].pages.len(), 1);
    assert!(documents[0].metadata.is_some());
    assert_eq!(
        documents[0].metadata.as_ref().unwrap().detailed_summary,
        "Detailed synthetic fixture"
    );
    assert_eq!(
        Store::open(&app.join("state.db"))?
            .operations()?
            .iter()
            .filter(|operation| operation.kind == "rename")
            .count(),
        1
    );
    stop(handle)?;
    Ok(())
}

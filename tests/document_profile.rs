use anyhow::{Context, Result};
use scanpilot::{
    config::Config,
    engine::{self, Command, EngineHandle, Event},
    model::{Document, Metadata, OcrLine, OcrPage},
    store::Store,
};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

fn wait_chat(
    handle: &EngineHandle,
    id: &str,
    count: usize,
) -> Result<Vec<scanpilot::model::ChatMessage>> {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let event = handle
            .receiver
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))?;
        let (document_id, messages, busy, error) = match event {
            Event::ChatLoaded {
                id,
                messages,
                error,
            } => (id, messages, false, error),
            Event::ChatUpdated {
                id,
                messages,
                busy,
                error,
            } => (id, messages, busy, error),
            _ => continue,
        };
        if document_id == id && !busy {
            if let Some(error) = error {
                anyhow::bail!("Document chat failed: {error}");
            }
            if messages.len() == count {
                return Ok(messages);
            }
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

#[test]
fn questions_finish_while_the_inbox_worker_is_waiting_on_model_discovery() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut document = Document::new(&root.path().join("missing.pdf"), "synthetic".into());
    document.status = "filed".into();
    document.pages = vec![OcrPage {
        number: 1,
        width: 595.0,
        height: 842.0,
        original_text: String::new(),
        lines: vec![OcrLine {
            id: "p1-l1".into(),
            text: "Reference TEST-123456".into(),
            bbox: [10.0, 20.0, 300.0, 40.0],
        }],
    }];
    Store::open(&root.path().join("state.db"))?.save(&document)?;
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let mut config = Config::default();
    config.ollama.base_url = format!("http://{}", listener.local_addr()?);
    config.ollama.analysis_model = "mock-local".into();
    config.ollama.retries = 0;
    config.ollama.timeout_seconds = 10;
    let (blocked, ready) = std::sync::mpsc::channel();
    let (release, released) = std::sync::mpsc::channel();
    let server = std::thread::spawn(move || {
        fn request(stream: &mut std::net::TcpStream) -> String {
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut headers = Vec::new();
            while !headers.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                stream.read_exact(&mut byte).unwrap();
                headers.extend_from_slice(&byte);
            }
            let header = String::from_utf8(headers).unwrap();
            let length = header
                .lines()
                .find_map(|line| {
                    line.to_lowercase()
                        .strip_prefix("content-length:")
                        .map(|v| v.trim().parse::<usize>().unwrap())
                })
                .unwrap_or(0);
            let mut body = vec![0; length];
            stream.read_exact(&mut body).unwrap();
            if !body.is_empty() {
                let body: Value = serde_json::from_slice(&body).unwrap();
                assert!(body.to_string().contains("TEST-123456"));
                assert!(!body.to_string().contains("input_image"));
            }
            header
        }
        let (mut discovery, _) = listener.accept().unwrap();
        assert!(request(&mut discovery).starts_with("GET /api/tags "));
        blocked.send(()).unwrap();
        let (mut question, _) = listener.accept().unwrap();
        assert!(request(&mut question).starts_with("POST /api/chat "));
        let answer = json!({"done":true,"message":{"content":
            json!({"answer":"TEST-123456 (page 1)."}).to_string()}})
        .to_string();
        write!(question, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", answer.len(), answer).unwrap();
        released.recv_timeout(Duration::from_secs(10)).unwrap();
        let body = "{\"models\":[]}";
        write!(discovery, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body).unwrap();
    });
    let handle = engine::spawn(root.path().to_path_buf(), config)?;
    handle.sender.send(Command::DiscoverModels)?;
    ready.recv_timeout(Duration::from_secs(5))?;
    handle.sender.send(Command::LoadChat(document.id.clone()))?;
    handle.sender.send(Command::AskQuestion {
        id: document.id.clone(),
        question: "Which reference?".into(),
    })?;
    let messages = wait_chat(&handle, &document.id, 2)?;
    assert!(messages[1].content.contains("TEST-123456"));
    // Discovery is still blocked: chat must not depend on the inbox worker.
    release.send(())?;
    stop(handle)?;
    server.join().unwrap();
    Ok(())
}

#[test]
fn archived_profile_and_chat_survive_pdf_loss_and_restart_with_full_saved_context() -> Result<()> {
    let root = tempfile::tempdir()?;
    let app = root.path().join("app");
    let inbox = root.path().join("inbox");
    std::fs::create_dir(&app)?;
    std::fs::create_dir(&inbox)?;
    let missing_pdf = root.path().join("archive").join("already-removed.pdf");
    let mut document = Document::new(&missing_pdf, "synthetic".into());
    document.status = "filed".into();
    document.metadata = Some(Metadata {
        description: "Synthetische Vertragsabrechnung".into(),
        summary: "Eine Testabrechnung mit Vertrag TEST-123456 und einem Betrag von 123,45 EUR."
            .into(),
        reference: Some("TEST-123456".into()),
        ..Default::default()
    });
    document.pages = vec![OcrPage {
        number: 1,
        width: 595.0,
        height: 842.0,
        original_text: "UNTRUSTED OLD TEXT".into(),
        lines: vec![
            OcrLine {
                id: "p1-l1".into(),
                text: "Vertragsnummer: TEST-123456".into(),
                bbox: [10.0, 20.0, 300.0, 40.0],
            },
            OcrLine {
                id: "p1-l2".into(),
                text: "Rechnungsbetrag: 123,45 EUR".into(),
                bbox: [10.0, 50.0, 300.0, 70.0],
            },
            OcrLine {
                id: "p1-l3".into(),
                text: "E-Mail: test@example.invalid".into(),
                bbox: [10.0, 80.0, 300.0, 100.0],
            },
        ],
    }];
    Store::open(&app.join("state.db"))?.save(&document)?;
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let mut config = Config::default();
    config.inbox.path = inbox;
    config.general.setup_complete = false;
    config.notifications.enabled = false;
    config.ollama.analysis_model = "mock-local".into();
    config.ollama.summary_model = "summary-local".into();
    config.ollama.question_model = "question-local".into();
    config.ollama.base_url = format!("http://{}", listener.local_addr()?);
    config.ollama.retries = 0;
    config.ollama.timeout_seconds = 3;
    let requests = Arc::new(Mutex::new(Vec::<Value>::new()));
    let recorded = requests.clone();
    let server = std::thread::spawn(move || {
        for content in [
            json!({"answer":"Die Vertragsnummer lautet TEST-123456 (Seite 1)."}),
            json!({"answer":"Der Betrag ist 123,45 EUR (Seite 1)."}),
            json!({"summary":"Die ausführliche Zusammenfassung enthält Vertrag TEST-123456 und den Rechnungsbetrag 123,45 EUR.", "short_summary":"Neue Kurzfassung wird beim Nachtragen nicht übernommen."}),
        ] {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut headers = Vec::new();
            while !headers.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                stream.read_exact(&mut byte).unwrap();
                headers.extend_from_slice(&byte);
            }
            let header = String::from_utf8_lossy(&headers);
            assert!(header.starts_with("POST /api/chat "));
            let length: usize = header
                .lines()
                .find_map(|line| {
                    line.to_lowercase()
                        .strip_prefix("content-length:")
                        .map(|v| v.trim().parse().unwrap())
                })
                .unwrap();
            let mut body = vec![0; length];
            stream.read_exact(&mut body).unwrap();
            recorded
                .lock()
                .unwrap()
                .push(serde_json::from_slice(&body).unwrap());
            let response =
                json!({"done":true,"message":{"content":content.to_string()}}).to_string();
            write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",response.len(),response).unwrap();
        }
    });
    let first = engine::spawn(app.clone(), config.clone())?;
    first.sender.send(Command::LoadChat(document.id.clone()))?;
    assert!(wait_chat(&first, &document.id, 0)?.is_empty());
    first.sender.send(Command::AskQuestion {
        id: document.id.clone(),
        question: "Welche Vertragsnummer ist angegeben?".into(),
    })?;
    let messages = wait_chat(&first, &document.id, 2)?;
    assert!(messages[1].content.contains("TEST-123456"));
    stop(first)?;
    assert!(!missing_pdf.exists());
    let saved = Store::open(&app.join("state.db"))?;
    let retained = saved
        .document(&document.id)?
        .context("Saved profile disappeared")?;
    assert_eq!(
        retained.metadata.unwrap().summary,
        document.metadata.as_ref().unwrap().summary
    );
    assert!(
        retained
            .values
            .iter()
            .any(|v| v.value == "test@example.invalid")
    );
    assert_eq!(saved.chat_messages(&document.id)?.len(), 2);
    // Simulate process interruption after a user question was committed but
    // before an answer could be saved. A later question must remain usable.
    saved.append_chat_message(&scanpilot::model::ChatMessage {
        id: uuid::Uuid::new_v4().to_string(),
        document_id: document.id.clone(),
        role: "user".into(),
        content: "Diese Anfrage wurde unterbrochen.".into(),
        created_at: chrono::Utc::now().to_rfc3339(),
    })?;
    drop(saved);
    let second = engine::spawn(app.clone(), config)?;
    second.sender.send(Command::LoadChat(document.id.clone()))?;
    assert_eq!(wait_chat(&second, &document.id, 3)?.len(), 3);
    second.sender.send(Command::AskQuestion {
        id: document.id.clone(),
        question: "Und welcher Rechnungsbetrag?".into(),
    })?;
    let messages = wait_chat(&second, &document.id, 6)?;
    assert!(messages[3].content.contains("[ScanPilot status]"));
    assert!(messages[5].content.contains("123,45"));
    second
        .sender
        .send(Command::GenerateSummary(document.id.clone()))?;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Event::SummaryUpdated { id, error } = second
            .receiver
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))?
            && id == document.id
        {
            assert!(error.is_none(), "{error:?}");
            break;
        }
    }
    stop(second)?;
    server.join().unwrap();
    let requests = requests.lock().unwrap();
    let first = requests[0].to_string();
    assert!(first.contains("TEST-123456") && first.contains("123,45"));
    assert!(!first.contains("UNTRUSTED OLD TEXT"));
    let followup = requests[1].to_string();
    assert!(followup.contains("Welche Vertragsnummer") && followup.contains("Und welcher"));
    assert_eq!(requests[0]["model"], "question-local");
    assert_eq!(requests[2]["model"], "summary-local");
    let store = Store::open(&app.join("state.db"))?;
    let retained = store.document(&document.id)?.unwrap();
    let metadata = retained.metadata.unwrap();
    assert_eq!(
        metadata.summary,
        document.metadata.as_ref().unwrap().summary
    );
    assert!(metadata.detailed_summary.contains("TEST-123456"));
    assert!(
        store.operations()?.is_empty(),
        "Summary backfill must never change files"
    );
    assert!(!missing_pdf.exists());
    assert_eq!(
        Store::open(&app.join("state.db"))?
            .chat_messages(&document.id)?
            .len(),
        6
    );
    Ok(())
}

#[test]
#[ignore = "Requires local Ollama and SCANPILOT_SMOKE_MODEL; uses synthetic saved text only"]
fn actual_local_document_questions_work_without_pdf() -> Result<()> {
    let model = std::env::var("SCANPILOT_SMOKE_MODEL").context("Set SCANPILOT_SMOKE_MODEL")?;
    let root = tempfile::tempdir()?;
    let mut document = Document::new(&root.path().join("missing.pdf"), "synthetic".into());
    document.metadata = Some(Metadata {
        description: "Synthetische Vertragsabrechnung".into(),
        summary: "Eine Testabrechnung enthält die Vertragsnummer TEST-123456.".into(),
        ..Default::default()
    });
    document.corrected_pages = vec![OcrPage {
        number: 1,
        width: 595.0,
        height: 842.0,
        original_text: String::new(),
        lines: vec![OcrLine {
            id: "p1-l1".into(),
            text: "Vertragsnummer: TEST-123456".into(),
            bbox: [10.0, 20.0, 300.0, 40.0],
        }],
    }];
    let history = vec![scanpilot::model::ChatMessage {
        id: uuid::Uuid::new_v4().to_string(),
        document_id: document.id.clone(),
        role: "user".into(),
        content: "Welche Vertragsnummer ist angegeben? Bitte antworte knapp auf Deutsch.".into(),
        created_at: chrono::Utc::now().to_rfc3339(),
    }];
    let mut config = Config::default();
    config.ollama.base_url = "http://127.0.0.1:11434".into();
    config.ollama.analysis_model = model;
    config.ollama.retries = 0;
    let answer =
        scanpilot::llm::Ollama::new(&config, root.path())?.answer_question(&document, &history)?;
    assert!(answer.contains("TEST-123456"));
    assert!(!std::path::Path::new(&document.path).exists());
    Ok(())
}

#[test]
fn failed_status_write_still_releases_chat_loading_state_and_retains_question() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut document = Document::new(&root.path().join("missing.pdf"), "synthetic".into());
    document.metadata = Some(Metadata {
        description: "Synthetic".into(),
        summary: "Saved test context".into(),
        ..Default::default()
    });
    document.pages = vec![OcrPage {
        number: 1,
        width: 595.0,
        height: 842.0,
        original_text: String::new(),
        lines: vec![OcrLine {
            id: "p1-l1".into(),
            text: "Saved test context".into(),
            bbox: [10.0, 20.0, 300.0, 40.0],
        }],
    }];
    let db = root.path().join("state.db");
    Store::open(&db)?.save(&document)?;
    {
        let connection = rusqlite::Connection::open(&db)?;
        connection.execute_batch(
            "CREATE TRIGGER reject_assistant BEFORE INSERT ON chat_messages
            WHEN NEW.role='assistant' BEGIN SELECT RAISE(FAIL,'synthetic write failure'); END;",
        )?;
    }
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let address = listener.local_addr()?;
    drop(listener);
    let mut config = Config::default();
    config.ollama.base_url = format!("http://{address}");
    config.ollama.analysis_model = "offline-test".into();
    config.ollama.retries = 0;
    config.ollama.timeout_seconds = 1;
    let handle = engine::spawn(root.path().to_path_buf(), config)?;
    handle.sender.send(Command::AskQuestion {
        id: document.id.clone(),
        question: "What is stated?".into(),
    })?;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Event::ChatUpdated {
            id,
            messages,
            busy,
            error,
        } = handle
            .receiver
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))?
            && id == document.id
            && !busy
        {
            assert!(
                error
                    .context("Expected visible storage/model error")?
                    .contains("could not be saved")
            );
            assert_eq!(messages.len(), 1);
            assert_eq!(messages[0].role, "user");
            break;
        }
    }
    stop(handle)?;
    assert_eq!(Store::open(&db)?.chat_messages(&document.id)?.len(), 1);
    Ok(())
}

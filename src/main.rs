#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use anyhow::{Context, Result};
use scanpilot::{config::Config, engine, platform, ui};
use std::path::PathBuf;

fn main() {
    if let Err(error) = run() {
        let message = format!(
            "ScanPilot could not start:\n\n{error:#}\n\nConfiguration and documents have not been reset."
        );
        eprintln!("{message}");
        let headless = std::env::args().any(|arg| {
            matches!(
                arg.as_str(),
                "--test-pdf" | "--test-notification" | "--headless"
            )
        });
        if !headless {
            let _ = rfd::MessageDialog::new()
                .set_title("ScanPilot")
                .set_description(&message)
                .set_level(rfd::MessageLevel::Error)
                .show();
        }
        std::process::exit(1);
    }
}
fn run() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let app_dir = if let Some(i) = args.iter().position(|a| a == "--app-dir") {
        PathBuf::from(
            args.get(i + 1)
                .context("--app-dir needs an absolute directory")?,
        )
    } else {
        std::env::current_exe()?
            .parent()
            .context("Executable has no directory")?
            .to_owned()
    };
    std::fs::create_dir_all(&app_dir).context("Portable application directory is not writable")?;
    for subdir in ["logs", "work", "prompts"] {
        std::fs::create_dir_all(app_dir.join(subdir))?;
    }
    let mut config = Config::load(&app_dir)?;
    if args.iter().any(|a| a == "--minimized") {
        config.general.start_minimized = true;
    }
    let appender = tracing_appender::rolling::Builder::new()
        .rotation(tracing_appender::rolling::Rotation::DAILY)
        .filename_prefix("scanpilot")
        .filename_suffix("log")
        .max_log_files(config.advanced.log_retention_days.max(1))
        .build(app_dir.join("logs"))?;
    let (writer, _guard) = tracing_appender::non_blocking(appender);
    tracing_subscriber::fmt()
        .with_ansi(false)
        .with_env_filter(tracing_subscriber::EnvFilter::try_new(
            &config.advanced.log_level,
        )?)
        .with_writer(writer)
        .init();
    tracing::info!("ScanPilot {} starting", env!("CARGO_PKG_VERSION"));
    let result = run_session(args, app_dir, config);
    if let Err(error) = &result {
        tracing::error!("Application error: {error:#}");
    }
    result
}

fn run_session(args: Vec<String>, app_dir: PathBuf, config: Config) -> Result<()> {
    if args.iter().any(|a| a == "--test-notification") {
        platform::test_notification(&app_dir)?;
        std::fs::write(
            app_dir.join("notification-test.txt"),
            "PASS: native WinRT delivery and Notification Center history verified; test notification removed.\n",
        )?;
        return Ok(());
    }
    // CLI diagnostics are isolated from the watcher and never mutate a supplied PDF.
    if let Some(i) = args.iter().position(|a| a == "--test-pdf") {
        use scanpilot::{
            filing,
            llm::Ollama,
            pdf::{PdfBackend, PortablePdf},
        };
        let path = PathBuf::from(args.get(i + 1).context("--test-pdf requires a path")?);
        let before = filing::hash_file(&path)?;
        let mut document = scanpilot::model::Document::new(&path, before.clone());
        document.folder_profile_id = config
            .profiles()
            .first()
            .context("No folder profile")?
            .id
            .clone();
        let profile = config
            .document_profile(&document)
            .context("No matching folder profile")?;
        let config = config.document_config(&document);
        let pdf = PortablePdf::new(&app_dir);
        let pages = if profile.perform_ocr {
            pdf.ocr(&path, &config)?
        } else {
            pdf.extract_text(&path, &config)?
        };
        let llm = Ollama::selected(&config, &app_dir)?;
        let correction = scanpilot::correction::correct_document(
            &pages,
            &config,
            &pdf,
            &llm,
            &path,
            &app_dir,
            || {
                anyhow::ensure!(
                    filing::hash_file(&path)? == before,
                    "Source PDF changed during the test"
                );
                Ok(())
            },
        )?;
        let corrected = correction.pages;
        let mut metadata = scanpilot::llm::LlmBackend::analyze_profile(
            &llm,
            &corrected,
            &profile,
            &document.fallback_date,
        )?;
        if metadata.document_date.is_none() {
            metadata.document_date = scanpilot::naming::explicit_document_date(&corrected);
        }
        let mut names = scanpilot::naming::generate(
            &metadata,
            &chrono::Local::now().format("%Y-%m-%d").to_string(),
            &config.naming,
        )?;
        let directories = scanpilot::index::build(&config, &app_dir)?;
        let fixed = profile.target_mode == scanpilot::config::TargetMode::Fixed;
        let directories: Vec<_> = directories
            .into_iter()
            .filter(|directory| {
                !scanpilot::index::excluded(&config, &directory.path, Some(&app_dir))
            })
            .collect();
        let candidates = if fixed {
            vec![]
        } else if config.archive.use_embeddings
            && config.provider == scanpilot::config::LlmProvider::Local
        {
            scanpilot::embedding::retrieve(
                &config,
                &app_dir,
                &metadata,
                &directories,
                config.archive.candidate_limit,
            )?
        } else {
            scanpilot::index::retrieve(&directories, &metadata, config.archive.candidate_limit)
        };
        let destinations = if fixed {
            let destination = scanpilot::model::Destination {
                directory_id: String::new(),
                path: profile.fixed_target.to_string_lossy().into(),
                reason: format!("Fixed target: {}", profile.name),
                new_components: vec![],
            };
            scanpilot::index::preview_destination(&config, &destination)?;
            vec![destination]
        } else if candidates.is_empty() {
            vec![]
        } else {
            scanpilot::index::refine_destinations(
                &candidates,
                &metadata,
                scanpilot::llm::LlmBackend::rank_profile(
                    &llm,
                    &metadata,
                    &candidates,
                    &profile,
                    &corrected,
                )?,
            )
        };
        if !profile.persons.is_empty() {
            names = scanpilot::llm::LlmBackend::recipient_names(
                &llm,
                &corrected,
                &metadata,
                &profile,
                &destinations,
                &document.fallback_date,
            )?;
        }
        anyhow::ensure!(
            filing::hash_file(&path)? == before,
            "Test mode changed source bytes"
        );
        let values = scanpilot::values::extract(&corrected, Some(&metadata));
        let report = serde_json::json!({"pages":pages,"corrected_pages":corrected,
            "correction_state":correction.state,"correction_fallback_pages":correction.fallback_pages,
            "processing_warnings":correction.warnings,
            "metadata":metadata,"names":names,"destinations":destinations,"values":values,"input_unchanged":true});
        let output = app_dir.join("test-result.json");
        std::fs::write(&output, serde_json::to_string_pretty(&report)?)?;
        println!("Test passed: {}", output.display());
        return Ok(());
    }
    let Some(_instance) = platform::SingleInstance::acquire()? else {
        return Ok(());
    };
    let handle = engine::spawn(app_dir.clone(), config.clone())?;
    ui::run(app_dir, config, handle)
}

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use anyhow::{Context, Result};
use scanpilot::{config::Config, engine, platform, ui};
use std::path::PathBuf;

fn main() {
    if let Err(error) = run() {
        let message = format!("ScanPilot could not start:\n\n{error:#}\n\nConfiguration and documents have not been reset.");
        eprintln!("{message}");
        let _ = rfd::MessageDialog::new().set_title("ScanPilot")
            .set_description(&message).set_level(rfd::MessageLevel::Error).show();
        std::process::exit(1);
    }
}
fn run() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let app_dir = if let Some(i) = args.iter().position(|a| a == "--app-dir") {
        PathBuf::from(args.get(i+1).context("--app-dir needs an absolute directory")?)
    } else {
        std::env::current_exe()?.parent().context("Executable has no directory")?.to_owned()
    };
    std::fs::create_dir_all(&app_dir).context("Portable application directory is not writable")?;
    for subdir in ["logs", "work", "prompts"] {
        std::fs::create_dir_all(app_dir.join(subdir))?;
    }
    let config = Config::load(&app_dir)?;
    let appender = tracing_appender::rolling::Builder::new()
        .rotation(tracing_appender::rolling::Rotation::DAILY)
        .filename_prefix("scanpilot").filename_suffix("log")
        .max_log_files(config.advanced.log_retention_days.max(1)).build(app_dir.join("logs"))?;
    let (writer, _guard) = tracing_appender::non_blocking(appender);
    tracing_subscriber::fmt().with_ansi(false)
        .with_env_filter(tracing_subscriber::EnvFilter::try_new(&config.advanced.log_level)?)
        .with_writer(writer).init();
    tracing::info!("ScanPilot {} starting",env!("CARGO_PKG_VERSION"));
    // CLI diagnostics are isolated from the watcher and never mutate a supplied PDF.
    if let Some(i) = args.iter().position(|a| a == "--test-pdf") {
        use scanpilot::{filing, llm::Ollama, pdf::{PdfBackend,PortablePdf}};
        let path = PathBuf::from(args.get(i+1).context("--test-pdf requires a path")?);
        let before = filing::hash_file(&path)?;
        let pages = PortablePdf::new(&app_dir).ocr(&path,&config)?;
        let llm = Ollama::new(&config,&app_dir)?;
        let corrected = if config.ocr.llm_correction { llm.correct(&pages)? } else { pages.clone() };
        let metadata = llm.analyze(&corrected)?;
        let names = scanpilot::naming::generate(&metadata,&chrono::Local::now().format("%Y-%m-%d").to_string(),&config.naming)?;
        anyhow::ensure!(filing::hash_file(&path)? == before,"Test mode changed source bytes");
        let report = serde_json::json!({"pages":pages,"corrected_pages":corrected,"metadata":metadata,"names":names,"input_unchanged":true});
        let output = app_dir.join("test-result.json");
        std::fs::write(&output,serde_json::to_string_pretty(&report)?)?;
        println!("Test passed: {}",output.display());
        return Ok(());
    }
    let Some(_instance) = platform::SingleInstance::acquire()? else { return Ok(()); };
    let handle = engine::spawn(app_dir.clone(),config.clone())?;
    ui::run(app_dir,config,handle)
}

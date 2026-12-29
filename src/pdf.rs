//! Portable PDF adapter. No PATH lookup or system Python/Tesseract fallback.
use crate::{config::Config, model::OcrPage};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

pub trait PdfBackend: Send + Sync {
    fn ocr(&self, path: &Path, config: &Config) -> Result<Vec<OcrPage>>;
    fn extract_text(&self, _path: &Path, _config: &Config) -> Result<Vec<OcrPage>> {
        bail!("This PDF backend does not support digital text extraction")
    }
    /// Page numbers are one-based; zoom is relative to 72 DPI.
    fn preview(&self, path: &Path, page: usize, zoom: f32, output: &Path) -> Result<()>;
    fn rewrite(&self, path: &Path, pages: &[OcrPage], config: &Config) -> Result<()>;
}

pub struct PortablePdf {
    app_dir: PathBuf,
    cancelled: Arc<AtomicBool>,
}

struct Workspace(PathBuf);
impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

impl PortablePdf {
    pub fn new(app_dir: &Path) -> Self {
        Self {
            app_dir: app_dir.to_path_buf(),
            cancelled: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Share this handle with the scheduler to cancel an active worker.
    pub fn cancellation_handle(&self) -> Arc<AtomicBool> {
        self.cancelled.clone()
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    /// Reset only after the previous invocation has returned.
    pub fn reset_cancellation(&self) {
        self.cancelled.store(false, Ordering::Release);
    }

    fn runtime(&self) -> Result<(PathBuf, PathBuf, PathBuf)> {
        let python = std::env::var_os("SCANPILOT_PYTHON")
            .map(PathBuf::from)
            .unwrap_or_else(|| self.app_dir.join("resources/python/python.exe"));
        let tesseract = std::env::var_os("SCANPILOT_TESSERACT")
            .map(PathBuf::from)
            .unwrap_or_else(|| self.app_dir.join("resources/tesseract/tesseract.exe"));
        let worker = self.app_dir.join("resources/pdf_worker.py");
        ensure!(
            python.is_file(),
            "Portable Python is missing at {}. Install the ScanPilot runtime bundle, or set SCANPILOT_PYTHON for development.",
            python.display()
        );
        ensure!(
            worker.is_file(),
            "PDF worker is missing at {}. Restore resources/pdf_worker.py.",
            worker.display()
        );
        Ok((python, tesseract, worker))
    }

    fn invoke(&self, mut request: Value, timeout: u64) -> Result<Value> {
        ensure!(
            !self.cancelled.load(Ordering::Acquire),
            "PDF processing cancelled"
        );
        ensure!(
            timeout > 0 && timeout <= 86_400,
            "PDF process timeout must be 1..86400 seconds"
        );
        let (python, tesseract, worker) = self.runtime()?;
        if request["operation"] == "ocr" {
            ensure!(
                tesseract.is_file(),
                "Portable Tesseract is missing at {}. Install the ScanPilot OCR runtime bundle, or set SCANPILOT_TESSERACT for development.",
                tesseract.display()
            );
        }
        fs::create_dir_all(self.app_dir.join("temp"))
            .context("Create portable worker temp directory")?;
        let workspace = Workspace(
            self.app_dir
                .join("temp")
                .join(format!("pdf-{}", uuid::Uuid::new_v4())),
        );
        fs::create_dir(&workspace.0)?;
        request["tesseract"] = json!(tesseract);
        request["workspace"] = json!(workspace.0);
        request["timeout_seconds"] = json!(timeout);
        let request_path = workspace.0.join("request.json");
        let mut file = fs::File::create(&request_path)?;
        file.write_all(&serde_json::to_vec(&request)?)?;
        file.sync_all()?;
        drop(file);
        let mut command = Command::new(python);
        command
            .arg("-I")
            .arg(worker)
            .arg(&request_path)
            .current_dir(&self.app_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let mut child = command
            .spawn()
            .context("Start portable Python PDF worker")?;
        #[cfg(windows)]
        let job = match ProcessJob::attach(&child) {
            Ok(job) => job,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error);
            }
        };
        let overflow = Arc::new(AtomicBool::new(false));
        let stdout = bounded_reader(
            child.stdout.take().context("Missing worker stdout")?,
            64 * 1024 * 1024,
            overflow.clone(),
        );
        let stderr = bounded_reader(
            child.stderr.take().context("Missing worker stderr")?,
            64 * 1024,
            overflow.clone(),
        );
        let started = Instant::now();
        let output_path = request
            .get("output")
            .and_then(Value::as_str)
            .map(PathBuf::from);
        let output_limit = request["max_pdf_mb"]
            .as_u64()
            .unwrap_or(250)
            .saturating_mul(1024 * 1024)
            .saturating_add(32 * 1024 * 1024);
        let failure = loop {
            if self.cancelled.load(Ordering::Acquire) {
                break Some("PDF processing cancelled");
            }
            if overflow.load(Ordering::Acquire) {
                break Some("PDF worker exceeded output resource limits");
            }
            if output_path
                .as_ref()
                .and_then(|path| fs::metadata(path).ok())
                .is_some_and(|metadata| metadata.len() > output_limit)
            {
                break Some(
                    "Rewritten PDF exceeds the configured PDF size limit plus 32 MB font allowance; original retained",
                );
            }
            if started.elapsed() > Duration::from_secs(timeout) {
                break Some(
                    "PDF worker timed out; increase the configured timeout or process a smaller PDF",
                );
            }
            match child.try_wait() {
                Ok(Some(_)) => break None,
                Ok(None) => thread::sleep(Duration::from_millis(40)),
                Err(_) => break Some("Cannot inspect PDF worker process"),
            }
        };
        if failure.is_some() {
            // Kill the entire worker/Tesseract tree, not just the parent interpreter.
            #[cfg(windows)]
            {
                job.terminate();
            }
            let _ = child.kill();
        }
        let status = child.wait()?;
        let output = stdout
            .join()
            .map_err(|_| anyhow::anyhow!("PDF stdout reader failed"))??;
        let error = stderr
            .join()
            .map_err(|_| anyhow::anyhow!("PDF stderr reader failed"))??;
        if let Some(message) = failure {
            bail!("{message}");
        }
        ensure!(
            !overflow.load(Ordering::Acquire),
            "PDF worker exceeded output resource limits"
        );
        let value: Value = serde_json::from_slice(&output).with_context(|| {
            format!("PDF worker returned invalid output ({}). Verify bundled PyMuPDF is installed in portable Python. {}", status, String::from_utf8_lossy(&error))
        })?;
        if !status.success() || value["ok"] != true {
            bail!(
                "PDF worker: {}",
                value["error"].as_str().unwrap_or("unknown failure")
            );
        }
        Ok(value)
    }

    fn request(&self, operation: &str, path: &Path, config: &Config) -> Result<Value> {
        ensure!(
            path.extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("pdf")),
            "Only PDF files are supported"
        );
        let path = path
            .canonicalize()
            .context("PDF no longer exists or cannot be opened")?;
        ensure!(
            config.ocr.max_pdf_mb > 0 && config.ocr.max_pdf_mb <= 16_384,
            "PDF size limit must be 1..16384 MB"
        );
        ensure!(
            fs::metadata(&path)?.len() <= config.ocr.max_pdf_mb * 1024 * 1024,
            "PDF exceeds configured size limit"
        );
        ensure!(
            config.ocr.max_pages > 0 && config.ocr.max_pages <= 10_000,
            "PDF page limit must be 1..10000"
        );
        ensure!(
            (72..=600).contains(&config.ocr.dpi),
            "OCR DPI must be between 72 and 600"
        );
        Ok(json!({
            "operation": operation, "path": path,
            "dpi": config.ocr.dpi, "languages": config.ocr.languages,
            "max_pages": config.ocr.max_pages, "max_pdf_mb": config.ocr.max_pdf_mb,
        }))
    }
}

#[cfg(windows)]
struct ProcessJob(*mut std::ffi::c_void);

#[cfg(windows)]
mod windows_job {
    use std::ffi::c_void;
    #[repr(C)]
    #[derive(Default)]
    pub struct Basic {
        pub process_time: i64,
        pub job_time: i64,
        pub flags: u32,
        pub min_working_set: usize,
        pub max_working_set: usize,
        pub active_processes: u32,
        pub affinity: usize,
        pub priority: u32,
        pub scheduling: u32,
    }
    #[repr(C)]
    #[derive(Default)]
    pub struct Extended {
        pub basic: Basic,
        pub io: [u64; 6],
        pub process_memory: usize,
        pub job_memory: usize,
        pub peak_process_memory: usize,
        pub peak_job_memory: usize,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        pub fn CreateJobObjectW(attributes: *const c_void, name: *const u16) -> *mut c_void;
        pub fn SetInformationJobObject(
            job: *mut c_void,
            class: i32,
            info: *const c_void,
            length: u32,
        ) -> i32;
        pub fn AssignProcessToJobObject(job: *mut c_void, process: *mut c_void) -> i32;
        pub fn TerminateJobObject(job: *mut c_void, code: u32) -> i32;
        pub fn CloseHandle(handle: *mut c_void) -> i32;
    }
}

#[cfg(windows)]
impl ProcessJob {
    fn attach(child: &std::process::Child) -> Result<Self> {
        use std::os::windows::io::AsRawHandle;
        use windows_job::*;
        // The entire process tree has a 1 GiB memory cap and dies with this guard.
        let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        ensure!(
            !handle.is_null(),
            "Cannot create bounded PDF process job: {}",
            std::io::Error::last_os_error()
        );
        let job = Self(handle);
        let mut information = Extended::default();
        information.basic.flags = 0x2000 | 0x200 | 0x8; // KILL_ON_JOB_CLOSE | JOB_MEMORY | ACTIVE_PROCESS
        information.basic.active_processes = 4;
        information.job_memory = 1024 * 1024 * 1024;
        let configured = unsafe {
            SetInformationJobObject(
                handle,
                9,
                (&information as *const Extended).cast(),
                std::mem::size_of::<Extended>() as u32,
            )
        };
        ensure!(
            configured != 0,
            "Cannot bound PDF worker memory: {}",
            std::io::Error::last_os_error()
        );
        let assigned = unsafe { AssignProcessToJobObject(handle, child.as_raw_handle()) };
        ensure!(
            assigned != 0,
            "Cannot attach PDF worker to its resource-limited job: {}",
            std::io::Error::last_os_error()
        );
        Ok(job)
    }
    fn terminate(&self) {
        unsafe {
            windows_job::TerminateJobObject(self.0, 1);
        }
    }
}

#[cfg(windows)]
impl Drop for ProcessJob {
    fn drop(&mut self) {
        unsafe {
            windows_job::CloseHandle(self.0);
        }
    }
}

fn bounded_reader<R: Read + Send + 'static>(
    mut reader: R,
    limit: usize,
    overflow: Arc<AtomicBool>,
) -> thread::JoinHandle<std::io::Result<Vec<u8>>> {
    thread::spawn(move || {
        let mut data = Vec::new();
        let mut buffer = [0; 8192];
        loop {
            let count = reader.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            let available = limit.saturating_sub(data.len());
            data.extend_from_slice(&buffer[..count.min(available)]);
            if count > available {
                overflow.store(true, Ordering::Release);
            }
        }
        Ok(data)
    })
}

impl PdfBackend for PortablePdf {
    fn ocr(&self, path: &Path, config: &Config) -> Result<Vec<OcrPage>> {
        let request = self.request("ocr", path, config)?;
        let response = self.invoke(request, config.ocr.process_timeout_seconds)?;
        let pages: Vec<OcrPage> = serde_json::from_value(response["pages"].clone())
            .context("Invalid OCR page geometry")?;
        validate_pages(&pages)?;
        ensure!(
            pages.len() <= config.ocr.max_pages,
            "OCR worker exceeded page limit"
        );
        Ok(pages)
    }

    fn extract_text(&self, path: &Path, config: &Config) -> Result<Vec<OcrPage>> {
        let value = self.invoke(
            self.request("extract_text", path, config)?,
            config.ocr.process_timeout_seconds,
        )?;
        let pages: Vec<OcrPage> = serde_json::from_value(value["pages"].clone())?;
        validate_pages(&pages)?;
        ensure!(
            pages.len() <= config.ocr.max_pages,
            "PDF exceeded page limit"
        );
        ensure!(
            pages
                .iter()
                .any(|page| page.lines.iter().any(|line| !line.text.trim().is_empty())),
            "PDF contains no embedded text. Enable OCR in this folder profile for scanned PDFs."
        );
        Ok(pages)
    }

    fn preview(&self, path: &Path, page: usize, zoom: f32, output: &Path) -> Result<()> {
        ensure!(page > 0, "Preview page numbers start at 1");
        ensure!(
            zoom.is_finite() && (0.1..=6.0).contains(&zoom),
            "Preview zoom must be between 0.1 and 6"
        );
        // Preview uses conservative fixed limits because this interface has no Config.
        let config = Config::default();
        let mut request = self.request("preview", path, &config)?;
        request["page"] = json!(page);
        request["zoom"] = json!(zoom);
        let value = self.invoke(request, config.ocr.process_timeout_seconds)?;
        let bytes = value["png_hex"]
            .as_str()
            .context("Worker did not return a preview")?;
        ensure!(
            bytes.len() <= 64 * 1024 * 1024 && bytes.len() % 2 == 0,
            "Invalid or oversized preview PNG"
        );
        let png: Vec<u8> = bytes
            .as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| {
                let text = std::str::from_utf8(pair)?;
                Ok(u8::from_str_radix(text, 16)?)
            })
            .collect::<Result<_>>()?;
        ensure!(
            png.starts_with(b"\x89PNG\r\n\x1a\n"),
            "Worker did not return PNG data"
        );
        fs::write(output, png).context("Write preview PNG")?;
        Ok(())
    }

    fn rewrite(&self, path: &Path, pages: &[OcrPage], config: &Config) -> Result<()> {
        ensure!(
            config.ocr.replace_pdf_text_layer,
            "PDF text replacement is disabled in OCR settings"
        );
        validate_pages(pages)?;
        let mut request = self.request("rewrite", path, config)?;
        let source = path.canonicalize()?;
        // Deny concurrent writers throughout render/validation/commit on Windows.
        // Share-delete is needed by ReplaceFileW; identity is rechecked just before commit.
        let mut source_options = fs::OpenOptions::new();
        source_options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            source_options.share_mode(0x1 | 0x4); // FILE_SHARE_READ | FILE_SHARE_DELETE
        }
        let _source_guard = source_options.open(&source)
            .context("PDF is still being written or locked. Wait for the scanner to finish before rewriting.")?;
        let hash_before = hash_file(&source)?;
        let temp = source.with_file_name(format!(".scanpilot-{}.pdf", uuid::Uuid::new_v4()));
        request["pages"] = json!(pages);
        request["output"] = json!(temp);
        let result = (|| {
            self.invoke(request, config.ocr.process_timeout_seconds)?;
            ensure!(
                !self.cancelled.load(Ordering::Acquire),
                "PDF rewriting cancelled"
            );
            ensure!(
                hash_file(&source)? == hash_before,
                "Source PDF changed during rewrite; original retained. Retry after the scanner finishes writing."
            );
            fs::OpenOptions::new().write(true).open(&temp)?.sync_all()?;
            atomic_replace(&temp, &source)?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(temp);
        }
        result
    }
}

pub fn validate_pages(pages: &[OcrPage]) -> Result<()> {
    ensure!(!pages.is_empty(), "PDF has no pages");
    let mut ids = std::collections::HashSet::new();
    for (index, page) in pages.iter().enumerate() {
        ensure!(
            page.number == index + 1,
            "Missing, duplicate, or unordered OCR page"
        );
        ensure!(
            page.width.is_finite()
                && page.height.is_finite()
                && page.width > 0.0
                && page.height > 0.0,
            "Invalid page dimensions"
        );
        for line in &page.lines {
            ensure!(
                !line.id.is_empty() && ids.insert(line.id.as_str()),
                "Missing or duplicate OCR line ID"
            );
            let [x0, y0, x1, y1] = line.bbox;
            ensure!(
                line.bbox.iter().all(|v| v.is_finite())
                    && x0 >= 0.0
                    && y0 >= 0.0
                    && x1 >= x0
                    && y1 >= y0
                    && x1 <= page.width + 0.1
                    && y1 <= page.height + 0.1,
                "OCR line lies outside page bounds"
            );
        }
    }
    Ok(())
}

fn hash_file(path: &Path) -> Result<Vec<u8>> {
    let mut file = fs::File::open(path)?;
    let mut hash = Sha256::new();
    let mut bytes = [0; 65536];
    loop {
        let count = file.read(&mut bytes)?;
        if count == 0 {
            break;
        }
        hash.update(&bytes[..count]);
    }
    Ok(hash.finalize().to_vec())
}

#[cfg(windows)]
pub(crate) fn atomic_replace(source: &Path, destination: &Path) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn ReplaceFileW(
            replaced: *const u16,
            replacement: *const u16,
            backup: *const u16,
            flags: u32,
            exclude: *mut std::ffi::c_void,
            reserved: *mut std::ffi::c_void,
        ) -> i32;
    }
    let destination: Vec<u16> = destination
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect();
    let source: Vec<u16> = source.as_os_str().encode_wide().chain(Some(0)).collect();
    // ReplaceFileW leaves the original in place on failure and keeps its metadata.
    let result = unsafe {
        ReplaceFileW(
            destination.as_ptr(),
            source.as_ptr(),
            std::ptr::null(),
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    ensure!(
        result != 0,
        "Atomic PDF replacement failed; original retained: {}",
        std::io::Error::last_os_error()
    );
    Ok(())
}

#[cfg(not(windows))]
pub(crate) fn atomic_replace(source: &Path, destination: &Path) -> Result<()> {
    fs::rename(source, destination).context("Atomic PDF replacement failed; original retained")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::OcrLine;

    #[test]
    fn reject_invalid_geometry_and_duplicate_ids() {
        let mut pages = vec![OcrPage {
            number: 1,
            width: 100.0,
            height: 100.0,
            original_text: String::new(),
            lines: vec![OcrLine {
                id: "p1-l1".into(),
                text: "123".into(),
                bbox: [1.0, 1.0, 20.0, 20.0],
            }],
        }];
        assert!(validate_pages(&pages).is_ok());
        let duplicate = pages[0].lines[0].clone();
        pages[0].lines.push(duplicate);
        assert!(validate_pages(&pages).is_err());
        pages[0].lines.pop();
        pages[0].lines[0].bbox[2] = f32::NAN;
        assert!(validate_pages(&pages).is_err());
    }

    #[test]
    fn bounded_output_never_allocates_past_cap() {
        let overflow = Arc::new(AtomicBool::new(false));
        let data = bounded_reader(std::io::Cursor::new(vec![1; 100]), 5, overflow.clone())
            .join()
            .unwrap()
            .unwrap();
        assert_eq!(data.len(), 5);
        assert!(overflow.load(Ordering::Acquire));
    }

    #[test]
    fn missing_runtime_is_actionable() {
        let directory = tempfile::tempdir().unwrap();
        let backend = PortablePdf::new(directory.path());
        assert!(
            backend
                .runtime()
                .unwrap_err()
                .to_string()
                .contains("Portable Python")
        );
    }

    fn scan_fixture(backend: &PortablePdf, path: &Path) {
        let (python, _, _) = backend.runtime().unwrap();
        let script = r#"
import pymupdf, sys
visible = pymupdf.open()
page = visible.new_page(width=400, height=200)
page.insert_text((20, 60), "Invoice 789 EUR", fontsize=24)
image = page.get_pixmap(matrix=pymupdf.Matrix(2, 2)).tobytes("png")
scan = pymupdf.open()
page = scan.new_page(width=400, height=200)
page.insert_image(page.rect, stream=image)
page.insert_text((20, 60), "Wrong old OCR 123", fontsize=20, render_mode=3)
scan.set_toc([[1, "Invoice bookmark", 1]])
scan.save(sys.argv[1])
"#;
        assert!(
            Command::new(python)
                .args(["-I", "-c", script])
                .arg(path)
                .status()
                .unwrap()
                .success()
        );
    }

    #[test]
    #[ignore = "Requires the bundled portable Python/PyMuPDF runtime"]
    fn bundled_digital_text_extraction_is_readonly_and_preserves_numbers() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let backend = PortablePdf::new(root);
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("charging.pdf");
        let (python, _, _) = backend.runtime().unwrap();
        assert!(Command::new(python).args(["-I", "-c",
            "import pymupdf,sys; d=pymupdf.open(); p=d.new_page(); p.insert_text((30,50),'Charging operator: Example Energy'); p.insert_text((30,70),'Total 42.50 EUR - 0.49 EUR/kWh'); d.new_page(); d.save(sys.argv[1])"])
            .arg(&source).status().unwrap().success());
        let before = fs::read(&source).unwrap();
        let pages = backend.extract_text(&source, &Config::default()).unwrap();
        assert_eq!(pages.len(), 2);
        assert!(pages[1].lines.is_empty());
        assert!(
            pages[0]
                .lines
                .iter()
                .any(|line| line.text.contains("42.50 EUR - 0.49 EUR/kWh"))
        );
        assert_eq!(fs::read(&source).unwrap(), before);
    }

    #[test]
    #[ignore = "Requires the bundled portable Python/PyMuPDF runtime"]
    fn bundled_preview_and_authoritative_scan_rewrite() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let backend = PortablePdf::new(root);
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("scan.pdf");
        scan_fixture(&backend, &source);
        let preview = directory.path().join("preview.png");
        backend.preview(&source, 1, 1.0, &preview).unwrap();
        assert!(fs::read(&preview).unwrap().starts_with(b"\x89PNG"));
        let normal = image::image_dimensions(&preview).unwrap();
        backend.preview(&source, 1, 3.0, &preview).unwrap();
        let sharp = image::image_dimensions(&preview).unwrap();
        assert_eq!(sharp, (normal.0 * 3, normal.1 * 3));
        let mut config = Config::default();
        config.ocr.replace_pdf_text_layer = true;
        let pages = vec![OcrPage {
            number: 1,
            width: 400.0,
            height: 200.0,
            original_text: "Wrong old OCR 123".into(),
            lines: vec![OcrLine {
                id: "p1-l1".into(),
                text: "Invoice 789 EUR".into(),
                bbox: [20.0, 35.0, 250.0, 65.0],
            }],
        }];
        let store = crate::store::Store::open(&directory.path().join("state.db")).unwrap();
        let mut document =
            crate::model::Document::new(&source, crate::filing::hash_file(&source).unwrap());
        store.save(&document).unwrap();
        let original = fs::read(&source).unwrap();
        crate::backup::rewrite_document(&store, &mut document, |working| {
            backend.rewrite(working, &pages, &config)
        })
        .unwrap();
        let saved_original = directory
            .path()
            .join("backups")
            .join("objects")
            .join(format!("{}.pdf", document.original_hash));
        assert_eq!(fs::read(saved_original).unwrap(), original);
        assert_eq!(
            store.document(&document.id).unwrap().unwrap().current_hash,
            crate::filing::hash_file(&source).unwrap()
        );
        // A second pass also proves the newly written layer is invisible and removable.
        crate::backup::rewrite_document(&store, &mut document, |working| {
            backend.rewrite(working, &pages, &config)
        })
        .unwrap();
        crate::filing::recover(&store).unwrap();
    }

    #[test]
    #[ignore = "Requires the bundled portable Python/PyMuPDF and Tesseract runtimes"]
    fn bundled_ocr_is_fresh_not_old_layer() {
        let backend = PortablePdf::new(Path::new(env!("CARGO_MANIFEST_DIR")));
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("scan.pdf");
        scan_fixture(&backend, &source);
        let mut config = Config::default();
        config.ocr.languages = vec!["eng".into()];
        let pages = backend.ocr(&source, &config).unwrap();
        assert!(pages[0].original_text.contains("Wrong old OCR 123"));
        let text = pages[0]
            .lines
            .iter()
            .map(|line| line.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        assert!(text.contains("789"), "{text}");
        assert!(!text.contains("Wrong old OCR"), "{text}");
    }

    #[test]
    #[ignore = "Requires bundled OCR runtimes and local Ollama with SCANPILOT_SMOKE_MODEL"]
    fn bundled_ocr_to_actual_ollama_smoke() {
        let backend = PortablePdf::new(Path::new(env!("CARGO_MANIFEST_DIR")));
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("scan.pdf");
        scan_fixture(&backend, &source);
        let mut config = Config::default();
        config.ocr.languages = vec!["eng".into()];
        config.ollama.analysis_model = std::env::var("SCANPILOT_SMOKE_MODEL")
            .expect("Set SCANPILOT_SMOKE_MODEL to an installed local model tag");
        config.ollama.retries = 0;
        let pages = backend.ocr(&source, &config).unwrap();
        let client = crate::llm::Ollama::new(&config, directory.path()).unwrap();
        assert!(
            client
                .models()
                .unwrap()
                .contains(&config.ollama.analysis_model)
        );
        let corrected = client.correct(&pages).unwrap();
        assert_eq!(corrected[0].lines.len(), pages[0].lines.len());
        let metadata = client.analyze(&corrected).unwrap();
        assert!(!metadata.description.trim().is_empty());
        let directories = vec![
            crate::index::Directory {
                id: "invoices".into(),
                path: PathBuf::from(r"C:\SyntheticArchive\Invoices"),
            },
            crate::index::Directory {
                id: "insurance".into(),
                path: PathBuf::from(r"C:\SyntheticArchive\Insurance"),
            },
        ];
        let destinations = client.rank(&metadata, &directories).unwrap();
        assert!(destinations.iter().all(|destination| {
            directories
                .iter()
                .any(|directory| directory.id == destination.directory_id)
        }));
        assert!(source.is_file()); // Test mode never renames, moves, rewrites, or creates archive folders.
    }
}

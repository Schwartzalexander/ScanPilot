use crate::{
    index::canonical_directory,
    model::{Document, Operation},
    store::Store,
};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

pub fn hash_file(path: &Path) -> Result<String> {
    let mut file = File::open(path).with_context(|| format!("Read {}", path.display()))?;
    hash_reader(&mut file)
}

fn hash_reader(file: &mut File) -> Result<String> {
    let mut digest = Sha256::new();
    let mut buffer = [0; 128 * 1024];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        digest.update(&buffer[..count]);
    }
    Ok(format!("{:x}", digest.finalize()))
}

/// A bounded structural admission check; rendering/OCR performs full parser validation.
pub fn validate_pdf(path: &Path) -> Result<()> {
    ensure!(
        path.extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("pdf")),
        "Only PDF files are accepted"
    );
    ensure!(
        !crate::index::is_reparse(path),
        "PDF links/reparse points are not accepted"
    );
    let mut file = File::open(path)?;
    let length = file.metadata()?.len();
    ensure!(length >= 20, "Incomplete PDF");
    let mut header = [0; 8];
    file.read_exact(&mut header)?;
    ensure!(
        &header[..5] == b"%PDF-"
            && header[5].is_ascii_digit()
            && header[6] == b'.'
            && header[7].is_ascii_digit(),
        "Invalid PDF header"
    );
    let tail_length = length.min(65536);
    file.seek(SeekFrom::End(-(tail_length as i64)))?;
    let mut tail = Vec::with_capacity(tail_length as usize);
    file.read_to_end(&mut tail)?;
    let tail = String::from_utf8_lossy(&tail);
    let eof = tail.rfind("%%EOF").context("PDF has no end marker")?;
    ensure!(
        tail[eof + 5..].trim().is_empty(),
        "PDF contains trailing unfinished data"
    );
    let xref = tail[..eof]
        .rfind("startxref")
        .context("PDF has no cross-reference pointer")?;
    let offset: u64 = tail[xref + 9..eof]
        .trim()
        .parse()
        .context("Invalid PDF cross-reference pointer")?;
    ensure!(
        offset > 0 && offset < length,
        "PDF cross-reference is outside the file"
    );
    file.seek(SeekFrom::Start(offset))?;
    let mut marker = [0; 4];
    file.read_exact(&mut marker)?;
    ensure!(
        &marker == b"xref" || marker[0].is_ascii_digit(),
        "Invalid PDF cross-reference"
    );
    Ok(())
}

fn temporary(operation: &Operation) -> Result<PathBuf> {
    let destination = Path::new(&operation.destination);
    let parent = destination
        .parent()
        .context("Destination requires a parent")?;
    ensure!(
        uuid::Uuid::parse_str(&operation.id).is_ok(),
        "Invalid journal operation ID"
    );
    Ok(parent.join(format!(".scanpilot-{}.tmp", operation.id)))
}

fn destination_free(path: &Path) -> Result<()> {
    ensure!(
        fs::symlink_metadata(path).is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound),
        "Destination already exists or is inaccessible"
    );
    let name = path
        .file_name()
        .context("Destination requires a filename")?
        .to_string_lossy()
        .to_lowercase();
    for entry in fs::read_dir(path.parent().context("Destination requires a parent")?)? {
        ensure!(
            entry?.file_name().to_string_lossy().to_lowercase() != name,
            "Case-insensitive destination collision"
        );
    }
    Ok(())
}

fn stage(store: &Store, operation: &mut Operation, status: &str) -> Result<()> {
    operation.status = status.into();
    store.save_operation(operation)
}

pub fn move_document(
    store: &Store,
    doc: &mut Document,
    destination: &Path,
    kind: &str,
) -> Result<()> {
    transfer_document(store, doc, destination, kind)
}

/// Explicit copy import uses the same durable, verified no-clobber transaction
/// but intentionally retains the user-selected external source.
pub fn copy_document(store: &Store, doc: &mut Document, destination: &Path) -> Result<()> {
    transfer_document(store, doc, destination, "copy_import")
}

fn transfer_document(
    store: &Store,
    doc: &mut Document,
    destination: &Path,
    kind: &str,
) -> Result<()> {
    canonical_directory(
        Path::new(&doc.path)
            .parent()
            .context("Source requires a parent")?,
    )?;
    let source = fs::canonicalize(&doc.path)?;
    ensure!(
        !crate::index::is_reparse(Path::new(&doc.path)),
        "Source is a reparse point"
    );
    let parent = canonical_directory(
        destination
            .parent()
            .context("Destination requires a parent")?,
    )?;
    let destination = parent.join(
        destination
            .file_name()
            .context("Destination requires a filename")?,
    );
    ensure!(
        hash_file(&source)? == doc.current_hash,
        "Source changed since analysis"
    );
    if source == destination {
        return Ok(());
    }
    crate::backup::ensure_snapshot(store, doc)?;
    destination_free(&destination)?;
    let mut operation = Operation {
        id: uuid::Uuid::new_v4().to_string(),
        document_id: doc.id.clone(),
        kind: kind.into(),
        source: source.to_string_lossy().into(),
        destination: destination.to_string_lossy().into(),
        hash: doc.current_hash.clone(),
        status: "prepared".into(),
        timestamp: chrono::Utc::now().to_rfc3339(),
    };
    store.save_operation(&operation)?;
    let result = (|| -> Result<()> {
        let temporary = temporary(&operation)?;
        {
            let mut input = File::open(&source)?;
            let mut output = OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&temporary)?;
            std::io::copy(&mut input, &mut output)?;
            output.flush()?;
            output.sync_all()?;
        }
        ensure!(
            hash_file(&temporary)? == operation.hash && hash_file(&source)? == operation.hash,
            "Copy verification failed; source retained"
        );
        stage(store, &mut operation, "copied")?;
        destination_free(&destination)?;
        finalize_no_clobber(&temporary, &destination)
            .context("Atomic no-clobber finalization failed; source retained")?;
        stage(store, &mut operation, "finalized")?;
        finish(store, &mut operation, doc)?;
        Ok(())
    })();
    if result.is_err() {
        // Resolve an interrupted attempt immediately, not only after restarting.
        // Recovery never overwrites an existing destination.
        for warning in recover_document(store, &doc.id)? {
            tracing::warn!("Transfer recovery: {warning}");
        }
        if let Some(saved) = store.document(&doc.id)? {
            *doc = saved;
        }
        if store
            .operations()?
            .iter()
            .any(|op| op.id == operation.id && op.status == "completed")
        {
            return Ok(());
        }
    }
    result
}

#[cfg(windows)]
pub(crate) fn finalize_no_clobber(temporary: &Path, destination: &Path) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileExW(source: *const u16, destination: *const u16, flags: u32) -> i32;
    }
    let source: Vec<_> = temporary.as_os_str().encode_wide().chain(Some(0)).collect();
    let target: Vec<_> = destination
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect();
    // WRITE_THROUGH, deliberately without REPLACE_EXISTING. Same-volume rename
    // consumes the staging name and leaves no hardlink alias behind.
    if unsafe { MoveFileExW(source.as_ptr(), target.as_ptr(), 8) } == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}

#[cfg(not(windows))]
pub(crate) fn finalize_no_clobber(temporary: &Path, destination: &Path) -> Result<()> {
    fs::hard_link(temporary, destination)?;
    fs::remove_file(temporary)?;
    Ok(())
}

fn finish(store: &Store, operation: &mut Operation, doc: &mut Document) -> Result<()> {
    let source = Path::new(&operation.source);
    let destination = Path::new(&operation.destination);
    canonical_directory(source.parent().context("Source requires a parent")?)?;
    canonical_directory(
        destination
            .parent()
            .context("Destination requires a parent")?,
    )?;
    ensure!(
        !crate::index::is_reparse(destination),
        "Finalized destination was replaced by a link"
    );
    ensure!(
        hash_file(destination)? == operation.hash,
        "Finalized destination changed; source retained"
    );
    if source.exists() && operation.kind != "copy_import" {
        ensure!(
            !crate::index::is_reparse(source) && hash_file(source)? == operation.hash,
            "Source changed; manual recovery required"
        );
        remove_verified_source(source, destination, &operation.hash)
            .context("Destination verified but source removal failed; retry recovery")?;
    }
    doc.path = operation.destination.clone();
    doc.status = match operation.kind.as_str() {
        "move" => "filed",
        "import" | "copy_import" => "queued",
        _ => "ready_to_file",
    }
    .into();
    doc.error = None;
    doc.modified_at = chrono::Utc::now().timestamp();
    operation.status = "completed".into();
    store.commit_file_operation(doc, operation)?;
    if let Err(error) = clean_temporary(operation) {
        // A cleanup problem must not turn a successfully committed move into a
        // failed/pending document. The next startup can retry verified cleanup.
        tracing::warn!("Completed transfer staging cleanup: {error:#}");
    }
    Ok(())
}

#[cfg(windows)]
fn remove_verified_source(source: &Path, destination: &Path, hash: &str) -> Result<()> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    // Deny concurrent writes, replacement and deletion during the final identity
    // check. Delete through the checked handle, never by a newly resolved path.
    let mut target = OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(destination)?;
    let mut original = OpenOptions::new()
        .access_mode(0x8000_0000 | 0x0001_0000)
        .share_mode(1)
        .custom_flags(0x0020_0000)
        .open(source)?;
    ensure!(
        hash_reader(&mut target)? == hash && hash_reader(&mut original)? == hash,
        "File identity changed before source removal"
    );
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetFileInformationByHandle(
            handle: *mut std::ffi::c_void,
            class: i32,
            information: *const std::ffi::c_void,
            size: u32,
        ) -> i32;
    }
    let delete_file: u8 = 1;
    // FILE_DISPOSITION_INFO is a single BOOLEAN; class 4 marks this exact
    // opened file for deletion when its handle closes.
    let success = unsafe {
        SetFileInformationByHandle(
            original.as_raw_handle(),
            4,
            (&delete_file as *const u8).cast(),
            1,
        )
    };
    if success == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    drop(original);
    Ok(())
}

#[cfg(not(windows))]
fn remove_verified_source(source: &Path, destination: &Path, hash: &str) -> Result<()> {
    ensure!(
        hash_file(source)? == hash && hash_file(destination)? == hash,
        "File changed before source removal"
    );
    fs::remove_file(source)?;
    Ok(())
}

fn clean_temporary(operation: &Operation) -> Result<()> {
    let path = temporary(operation)?;
    if path.exists() {
        canonical_directory(path.parent().context("Temporary file requires a parent")?)?;
        ensure!(
            !crate::index::is_reparse(&path) && hash_file(&path)? == operation.hash,
            "Temporary file changed; retained for review"
        );
        fs::remove_file(path)?;
    }
    Ok(())
}

/// Finalize verified writes, or cancel an interrupted transfer when its intact
/// original is still present. Existing destination files are never overwritten.
pub fn recover(store: &Store) -> Result<()> {
    let warnings = recover_with_warnings(store)?;
    ensure!(warnings.is_empty(), "{}", warnings.join("\n"));
    Ok(())
}

pub fn recover_with_warnings(store: &Store) -> Result<Vec<String>> {
    recover_operations(store, store.operations()?)
}

/// Explicit per-document retry must not recover or clean up other documents.
pub fn recover_document(store: &Store, document_id: &str) -> Result<Vec<String>> {
    let operations = store.operations()?.into_iter().filter(|operation| {
        operation.document_id == document_id
            && !["completed", "undone", "aborted"].contains(&operation.status.as_str())
    });
    recover_operations(store, operations)
}

fn recover_operations(
    store: &Store,
    operations: impl IntoIterator<Item = Operation>,
) -> Result<Vec<String>> {
    let mut warnings = Vec::new();
    for mut operation in operations {
        if operation.kind == "mkdir" {
            continue;
        }
        if operation.kind == "rewrite"
            && ["completed", "undone", "aborted"].contains(&operation.status.as_str())
        {
            continue;
        }
        if operation.status == "completed" {
            if let Err(error) = clean_temporary(&operation) {
                warnings.push(error.to_string());
            }
            continue;
        }
        if operation.status == "undone" || operation.status == "aborted" {
            continue;
        }
        let result = (|| -> Result<()> {
            if operation.kind == "rewrite" {
                crate::backup::recover_rewrite(store, &mut operation)?;
            } else if operation.status == "finalized" {
                let mut document = store
                    .documents()?
                    .into_iter()
                    .find(|doc| doc.id == operation.document_id)
                    .context("Journal document is missing")?;
                if let Err(error) = finish(store, &mut operation, &mut document)
                    && !cancel_to_intact_source(store, &mut operation)?
                {
                    return Err(error);
                }
            } else if Path::new(&operation.destination).exists() {
                ensure!(
                    cancel_to_intact_source(store, &mut operation)?,
                    "Ambiguous interrupted operation {}; source retained for manual review",
                    operation.id
                );
            } else {
                ensure!(
                    hash_file(Path::new(&operation.source))? == operation.hash,
                    "Interrupted source changed"
                );
                ensure!(
                    cancel_to_intact_source(store, &mut operation)?,
                    "Interrupted source is unavailable"
                );
            }
            Ok(())
        })();
        if let Err(error) = result {
            warnings.push(error.to_string());
        }
    }
    Ok(warnings)
}

fn cancel_to_intact_source(store: &Store, operation: &mut Operation) -> Result<bool> {
    let source = Path::new(&operation.source);
    if crate::index::is_reparse(source)
        || !hash_file(source).is_ok_and(|hash| hash == operation.hash)
    {
        return Ok(false);
    }
    canonical_directory(source.parent().context("Source requires a parent")?)?;
    let Some(mut doc) = store.document(&operation.document_id)? else {
        return Ok(false);
    };
    if doc.current_hash != operation.hash
        || ![operation.source.as_str(), operation.destination.as_str()].contains(&doc.path.as_str())
    {
        return Ok(false);
    }
    let warning = "An interrupted transfer was cancelled automatically. The unchanged original was retained; any existing destination file was left untouched.";
    doc.path = operation.source.clone();
    doc.status = if doc.metadata.is_some() && !doc.names.is_empty() {
        "ready_to_file"
    } else {
        "queued"
    }
    .into();
    doc.error = None;
    doc.attempts = 0;
    doc.retry_after = 0;
    if !doc.processing_warnings.iter().any(|text| text == warning) {
        doc.processing_warnings.push(warning.into());
    }
    operation.status = "aborted".into();
    store.commit_file_operation(&doc, operation)?;
    if let Err(error) = crate::backup::ensure_snapshot(store, &doc) {
        tracing::warn!(
            "Intact original retained; backup will be retried before modification: {error:#}"
        );
    }
    if let Err(error) = clean_temporary(operation) {
        tracing::warn!("Cancelled transfer staging retained: {error:#}");
    }
    Ok(true)
}
pub fn undo(store: &Store, operation_id: &str) -> Result<()> {
    let mut operation = store
        .operations()?
        .into_iter()
        .find(|operation| operation.id == operation_id)
        .context("Unknown operation")?;
    if operation.kind == "mkdir" {
        ensure!(
            operation.status == "completed",
            "Directory creation cannot be undone again"
        );
        let directory = canonical_directory(Path::new(&operation.destination))?;
        // remove_dir is deliberately non-recursive and atomically refuses a
        // nonempty directory. Only an explicit history Undo invokes this branch.
        fs::remove_dir(&directory).context("Only an empty app-created directory can be removed")?;
        return stage(store, &mut operation, "undone");
    }
    undo_to(store, operation_id, Path::new(&operation.source))
}

/// Explicit user-selected recovery paths still require an existing safe parent
/// and valid PDF filename, and are finalized without overwriting anything.
pub fn undo_to(store: &Store, operation_id: &str, recovery: &Path) -> Result<()> {
    let name = recovery
        .file_name()
        .context("Recovery path requires a filename")?
        .to_str()
        .context("Recovery filename is not valid Unicode")?;
    let validated = crate::naming::validate_manual(name, 255)?;
    ensure!(
        name.eq_ignore_ascii_case(&validated),
        "Recovery path must have a PDF extension"
    );
    let stem = name.split('.').next().unwrap_or_default().to_uppercase();
    ensure!(
        !matches!(stem.as_str(), "CONIN$" | "CONOUT$"),
        "Reserved recovery filename"
    );
    canonical_directory(
        recovery
            .parent()
            .context("Recovery path requires an existing parent directory")?,
    )?;
    let mut operation = store
        .operations()?
        .into_iter()
        .find(|operation| operation.id == operation_id)
        .context("Unknown operation")?;
    ensure!(
        operation.status == "completed"
            && !["undo", "copy_import", "mkdir"].contains(&operation.kind.as_str()),
        "Operation cannot be undone"
    );
    let mut document = store
        .documents()?
        .into_iter()
        .find(|doc| doc.id == operation.document_id)
        .context("Document is missing")?;
    ensure!(
        document.path == operation.destination && document.current_hash == operation.hash,
        "Document changed since this operation"
    );
    ensure!(
        !recovery
            .canonicalize()
            .is_ok_and(|target| Path::new(&document.path)
                .canonicalize()
                .is_ok_and(|current| current == target)),
        "Recovery path must differ from the current document path"
    );
    move_document(store, &mut document, recovery, "undo")?;
    stage(store, &mut operation, "undone")
}

/// Explicit opt-in local hash scan; never used by directory classification.
/// A file budget bounds each invocation and incomplete coverage is persisted.
pub fn scan_hashes(store: &Store, roots: &[PathBuf], max_files: usize) -> Result<usize> {
    let mut total = 0;
    for root in roots {
        let root = canonical_directory(root)?;
        store.set_hash_scan_coverage(&root, false, 0)?;
        let mut scanned = 0;
        let mut complete = true;
        for entry in walkdir::WalkDir::new(&root)
            .follow_links(false)
            .into_iter()
            .filter_entry(|entry| !crate::index::is_reparse(entry.path()))
        {
            let entry = match entry {
                Ok(entry) => entry,
                Err(_) => {
                    complete = false;
                    continue;
                }
            };
            if !entry.file_type().is_file()
                || !entry
                    .path()
                    .extension()
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("pdf"))
            {
                continue;
            }
            if total >= max_files {
                complete = false;
                break;
            }
            match hash_file(entry.path()) {
                Ok(hash) => {
                    store.index_hash(entry.path(), &hash)?;
                    scanned += 1;
                    total += 1;
                }
                Err(_) => complete = false,
            }
        }
        store.set_hash_scan_coverage(&root, complete, scanned)?;
    }
    Ok(total)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Result<(tempfile::TempDir, Store, Document)> {
        let directory = tempfile::tempdir()?;
        let source = directory.path().join("source.pdf");
        fs::write(&source, b"%PDF-1.7\nxref\nstartxref\n9\n%%EOF\n")?;
        let store = Store::open(&directory.path().join("state.db"))?;
        let document = Document::new(&source, hash_file(&source)?);
        store.save(&document)?;
        Ok((directory, store, document))
    }

    #[test]
    fn move_undo_restart_and_no_clobber() -> Result<()> {
        let (directory, store, mut document) = fixture()?;
        validate_pdf(Path::new(&document.path))?;
        let destination = directory.path().join("Ärzte.pdf");
        move_document(&store, &mut document, &destination, "move")?;
        assert!(!directory.path().join("source.pdf").exists());
        let operation = store.operations()?.remove(0);
        drop(store);
        let store = Store::open(&directory.path().join("state.db"))?;
        recover(&store)?;
        fs::write(directory.path().join("source.pdf"), b"unrelated")?;
        assert!(undo(&store, &operation.id).is_err());
        assert_eq!(fs::read(directory.path().join("source.pdf"))?, b"unrelated");
        fs::remove_file(directory.path().join("source.pdf"))?;
        undo(&store, &operation.id)?;
        assert!(directory.path().join("source.pdf").exists());
        assert!(!destination.exists());
        Ok(())
    }

    #[test]
    fn collision_and_external_changes_leave_source() -> Result<()> {
        let (directory, store, mut document) = fixture()?;
        fs::write(directory.path().join("TAKEN.PDF"), b"existing")?;
        assert!(
            move_document(
                &store,
                &mut document,
                &directory.path().join("taken.pdf"),
                "rename"
            )
            .is_err()
        );
        fs::write(&document.path, b"changed")?;
        assert!(
            move_document(
                &store,
                &mut document,
                &directory.path().join("new.pdf"),
                "move"
            )
            .is_err()
        );
        assert!(Path::new(&document.path).exists());
        assert!(store.operations()?.is_empty());
        Ok(())
    }

    #[test]
    fn completed_move_leaves_only_editable_deletable_destination() -> Result<()> {
        let (directory, store, mut document) = fixture()?;
        let archive = directory.path().join("archive");
        fs::create_dir(&archive)?;
        let destination = archive.join("filed.pdf");
        move_document(&store, &mut document, &destination, "move")?;
        assert_eq!(fs::read_dir(&archive)?.count(), 1);
        assert!(!Path::new(&store.operations()?[0].source).exists());
        fs::write(&destination, b"edited outside ScanPilot")?;
        fs::remove_file(&destination)?;
        assert_eq!(fs::read_dir(&archive)?.count(), 0);
        assert!(store.document(&document.id)?.is_some());
        Ok(())
    }

    #[test]
    fn recover_finalized_and_ambiguous_journals() -> Result<()> {
        for finalized in [false, true] {
            let (directory, store, document) = fixture()?;
            let destination = directory.path().join("target.pdf");
            let operation = Operation {
                id: uuid::Uuid::new_v4().to_string(),
                document_id: document.id.clone(),
                kind: "move".into(),
                source: document.path.clone(),
                destination: destination.to_string_lossy().into(),
                hash: document.current_hash.clone(),
                status: if finalized { "finalized" } else { "copied" }.into(),
                timestamp: chrono::Utc::now().to_rfc3339(),
            };
            fs::copy(&document.path, temporary(&operation)?)?;
            fs::hard_link(temporary(&operation)?, &destination)?;
            store.save_operation(&operation)?;
            recover(&store)?;
            assert_eq!(Path::new(&document.path).exists(), !finalized);
            assert_eq!(
                store.documents()?[0].path,
                if finalized {
                    operation.destination
                } else {
                    operation.source
                }
            );
            assert_eq!(
                store.operations()?[0].status,
                if finalized { "completed" } else { "aborted" }
            );
            assert!(!temporary(&store.operations()?[0])?.exists());
        }
        Ok(())
    }

    #[test]
    fn changed_destination_cancels_stuck_move_without_touching_either_pdf() -> Result<()> {
        let (directory, store, mut doc) = fixture()?;
        doc.status = "failed".into();
        doc.error = Some("Finalized destination changed; source retained".into());
        doc.metadata = Some(crate::model::Metadata::default());
        doc.names = vec!["source.pdf".into()];
        store.save(&doc)?;
        let destination = directory.path().join("already-edited.pdf");
        fs::write(
            &destination,
            b"A different destination edited outside ScanPilot",
        )?;
        let operation = Operation {
            id: uuid::Uuid::new_v4().to_string(),
            document_id: doc.id.clone(),
            kind: "move".into(),
            source: doc.path.clone(),
            destination: destination.to_string_lossy().into(),
            hash: doc.current_hash.clone(),
            status: "finalized".into(),
            timestamp: "fixture".into(),
        };
        store.save_operation(&operation)?;
        recover(&store)?;
        let restored = store.document(&doc.id)?.unwrap();
        assert_eq!(restored.path, doc.path);
        assert_eq!(restored.status, "ready_to_file");
        assert!(restored.error.is_none());
        assert!(!restored.processing_warnings.is_empty());
        assert_eq!(hash_file(Path::new(&doc.path))?, doc.current_hash);
        assert_eq!(
            fs::read(&destination)?,
            b"A different destination edited outside ScanPilot"
        );
        assert_eq!(store.operations()?[0].status, "aborted");
        recover(&store)?; // Idempotent across restarts.
        let mut restored = store.document(&doc.id)?.unwrap();
        move_document(
            &store,
            &mut restored,
            &directory.path().join("free-name.pdf"),
            "move",
        )?;
        assert_eq!(restored.status, "filed");
        assert_eq!(
            fs::read(&destination)?,
            b"A different destination edited outside ScanPilot"
        );
        Ok(())
    }

    #[test]
    fn recovery_never_discards_unverified_external_changes() -> Result<()> {
        let (directory, store, doc) = fixture()?;
        let destination = directory.path().join("target.pdf");
        fs::write(&destination, b"External destination")?;
        fs::write(&doc.path, b"External source")?;
        store.save_operation(&Operation {
            id: uuid::Uuid::new_v4().to_string(),
            document_id: doc.id.clone(),
            kind: "move".into(),
            source: doc.path.clone(),
            destination: destination.to_string_lossy().into(),
            hash: doc.current_hash.clone(),
            status: "finalized".into(),
            timestamp: "fixture".into(),
        })?;
        assert!(recover(&store).is_err());
        assert_eq!(fs::read(&doc.path)?, b"External source");
        assert_eq!(fs::read(&destination)?, b"External destination");
        Ok(())
    }

    #[test]
    fn hash_scan_reports_incomplete_coverage() -> Result<()> {
        let (directory, store, _) = fixture()?;
        fs::write(directory.path().join("second.PDF"), b"another")?;
        assert_eq!(scan_hashes(&store, &[directory.path().into()], 1)?, 1);
        assert!(!store.hash_scan_coverage()?[0].1);
        assert_eq!(scan_hashes(&store, &[directory.path().into()], 10)?, 2);
        assert!(store.hash_scan_coverage()?[0].1);
        Ok(())
    }

    #[test]
    fn incomplete_pdf_is_rejected() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("bad.pdf");
        fs::write(&path, b"%PDF-1.7\nnot a real PDF")?;
        assert!(validate_pdf(&path).is_err());
        Ok(())
    }

    #[test]
    fn undo_can_use_explicit_alternate_path_without_overwrite() -> Result<()> {
        let (directory, store, mut document) = fixture()?;
        let destination = directory.path().join("filed.pdf");
        move_document(&store, &mut document, &destination, "move")?;
        let operation = store.operations()?.remove(0);
        fs::write(directory.path().join("source.pdf"), b"unrelated")?;
        assert!(undo(&store, &operation.id).is_err());
        assert!(undo_to(&store, &operation.id, &directory.path().join("bad.txt")).is_err());
        assert!(
            undo_to(
                &store,
                &operation.id,
                &directory.path().join("missing/recovered.pdf")
            )
            .is_err()
        );
        let recovery = directory.path().join("Recovered Überweisung.pdf");
        undo_to(&store, &operation.id, &recovery)?;
        assert!(recovery.is_file());
        assert!(!destination.exists());
        assert_eq!(fs::read(directory.path().join("source.pdf"))?, b"unrelated");
        assert_eq!(
            store.documents()?[0].path,
            recovery.canonicalize()?.to_string_lossy()
        );
        assert_eq!(store.operations()?[0].status, "undone");
        Ok(())
    }
}

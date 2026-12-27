//! Durable, verified PDF snapshots and crash-recoverable text-layer replacement.
//! OCR/correction work on copies; user files are changed only at a checked commit.
use crate::{
    filing, index,
    model::{Document, Operation},
    store::Store,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Serialize, Deserialize)]
struct RewriteIntent {
    version: u32,
    document: Document,
    after_hash: String,
}

#[derive(Serialize, Deserialize)]
struct StagingOwnership {
    source: String,
    after_hash: String,
}

const WORKSPACE_MARKER: &str = ".scanpilot-workspace";
const WORKSPACE_OWNER: &str = "ScanPilot disposable PDF working copy v1";

fn valid_hash(hash: &str) -> bool {
    hash.len() == 64 && hash.bytes().all(|c| c.is_ascii_hexdigit())
}

fn directory(store: &Store, name: &str) -> Result<PathBuf> {
    let root = store.directory().join("backups");
    fs::create_dir_all(&root)?;
    index::canonical_directory(&root)?;
    let path = root.join(name);
    fs::create_dir_all(&path)?;
    index::canonical_directory(&path)
}

fn object_path(store: &Store, hash: &str) -> Result<PathBuf> {
    ensure!(valid_hash(hash), "Invalid PDF snapshot hash");
    Ok(directory(store, "objects")?.join(format!("{hash}.pdf")))
}

fn write_new_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let temporary = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
    let mut created = false;
    let result = (|| {
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temporary)?;
        created = true;
        file.write_all(&serde_json::to_vec_pretty(value)?)?;
        file.sync_all()?;
        drop(file);
        filing::finalize_no_clobber(&temporary, path)
    })();
    if result.is_err() && created {
        let _ = fs::remove_file(temporary);
    }
    result
}

fn copy_verified(source: &Path, destination: &Path, hash: &str) -> Result<()> {
    copy_verified_with(source, destination, hash, || Ok(()))
}

fn copy_verified_with(
    source: &Path,
    destination: &Path,
    hash: &str,
    created: impl FnOnce() -> Result<()>,
) -> Result<()> {
    ensure!(
        !index::is_reparse(source),
        "Snapshot source is a link or inaccessible"
    );
    let mut input = File::open(source)?;
    let mut output = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(destination)?;
    let result = (|| {
        created()?;
        std::io::copy(&mut input, &mut output)?;
        output.flush()?;
        output.sync_all()?;
        drop(output);
        drop(input);
        ensure!(
            filing::hash_file(destination)? == hash && filing::hash_file(source)? == hash,
            "PDF changed while creating its snapshot; original retained"
        );
        Ok(())
    })();
    if result.is_err() {
        // create_new succeeded above, so only this invocation's partial copy is removed.
        let _ = fs::remove_file(destination);
    }
    result
}

fn save_object(store: &Store, source: &Path, hash: &str) -> Result<PathBuf> {
    let target = object_path(store, hash)?;
    if target.exists() {
        ensure!(
            !index::is_reparse(&target) && filing::hash_file(&target)? == hash,
            "Saved PDF snapshot is damaged; original has not been changed"
        );
        return Ok(target);
    }
    let temporary = target.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
    let mut created = false;
    let result = (|| {
        copy_verified(source, &temporary, hash)?;
        created = true;
        filing::finalize_no_clobber(&temporary, &target)?;
        Ok(target)
    })();
    if result.is_err() && created {
        let _ = fs::remove_file(temporary);
    }
    result
}

/// Keep an independent byte-for-byte original, not a hardlink. Snapshots are
/// content-addressed and shared between identical PDFs; no handles stay open.
pub fn ensure_snapshot(store: &Store, document: &Document) -> Result<PathBuf> {
    let source = Path::new(&document.path);
    ensure!(
        filing::hash_file(source)? == document.current_hash,
        "Source changed before backup; original has not been changed"
    );
    let object = save_object(store, source, &document.current_hash)
        .context("Could not save an original PDF backup; original has not been changed")?;
    let key = format!("{:x}", Sha256::digest(document.id.as_bytes()));
    let checkpoint =
        directory(store, "checkpoints")?.join(format!("{key}-{}.json", document.current_hash));
    if !checkpoint.exists() {
        write_new_json(&checkpoint, document)?;
    }
    Ok(object)
}

struct Workspace(PathBuf);
impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Working copies are disposable, but the object store/checkpoints never are.
/// Run only on startup, after journal recovery and before starting PDF jobs.
pub fn clean_workspaces(store: &Store) -> Result<()> {
    for entry in fs::read_dir(directory(store, "work")?)? {
        let entry = entry?;
        let marker = entry.path().join(WORKSPACE_MARKER);
        if uuid::Uuid::parse_str(&entry.file_name().to_string_lossy()).is_ok()
            && entry.file_type()?.is_dir()
            && !index::is_reparse(&entry.path())
            && !index::is_reparse(&marker)
            && fs::read_to_string(marker).is_ok_and(|text| text == WORKSPACE_OWNER)
        {
            fs::remove_dir_all(entry.path())?;
        }
    }
    Ok(())
}

fn retain_interrupted_staging(store: &Store, operation: &Operation) -> Result<()> {
    let staging = Path::new(&operation.source)
        .with_file_name(format!(".scanpilot-rewrite-{}.tmp", operation.id));
    if !staging.exists() {
        return Ok(());
    }
    let owner = directory(store, "staging")?.join(format!("{}.json", operation.id));
    if !owner.exists() {
        // A preexisting name that create_new refused does not belong to us.
        return Ok(());
    }
    ensure!(
        !index::is_reparse(&owner),
        "Unsafe staging ownership record"
    );
    let ownership: StagingOwnership = serde_json::from_slice(&fs::read(owner)?)?;
    ensure!(
        ownership.source == operation.source && ownership.after_hash == operation.hash,
        "Staging ownership does not match the rewrite"
    );
    ensure!(
        !index::is_reparse(&staging),
        "Interrupted staging path is a link"
    );
    index::canonical_directory(staging.parent().context("Staging file has no parent")?)?;
    let hash = filing::hash_file(&staging)?;
    let retained = directory(store, "interrupted")?.join(format!("{}-{hash}.tmp", operation.id));
    if !retained.exists() {
        copy_verified(&staging, &retained, &hash)?;
    }
    ensure!(
        !index::is_reparse(&retained)
            && filing::hash_file(&retained)? == hash
            && filing::hash_file(&staging)? == hash,
        "Interrupted staging changed; retained in place"
    );
    fs::remove_file(staging)?;
    Ok(())
}

fn intent_path(store: &Store, id: &str) -> Result<PathBuf> {
    ensure!(uuid::Uuid::parse_str(id).is_ok(), "Invalid PDF rewrite ID");
    Ok(directory(store, "rewrites")?.join(format!("{id}.json")))
}

fn replace_verified(
    store: &Store,
    source: &Path,
    before: &str,
    after: &str,
    id: &str,
) -> Result<()> {
    index::canonical_directory(source.parent().context("PDF has no parent")?)?;
    ensure!(
        !index::is_reparse(source),
        "Original PDF was replaced by a link"
    );
    let sibling = source.with_file_name(format!(".scanpilot-rewrite-{id}.tmp"));
    let mut created = false;
    let result = (|| {
        copy_verified_with(&object_path(store, after)?, &sibling, after, || {
            write_new_json(
                &directory(store, "staging")?.join(format!("{id}.json")),
                &StagingOwnership {
                    source: source.to_string_lossy().into(),
                    after_hash: after.into(),
                },
            )
        })?;
        created = true;
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.share_mode(0x1 | 0x4); // Read/delete sharing; no concurrent writers.
        }
        let _guard = options
            .open(source)
            .context("PDF is currently being edited; original retained")?;
        ensure!(
            filing::hash_file(source)? == before,
            "Original PDF changed while OCR was running; external changes were retained"
        );
        crate::pdf::atomic_replace(&sibling, source)?;
        ensure!(
            filing::hash_file(source)? == after,
            "PDF commit could not be verified; backups retained"
        );
        Ok(())
    })();
    // This UUID staging path is application-owned, never a document path.
    if created {
        let _ = fs::remove_file(sibling);
    }
    result
}

/// Run a backend against an isolated copy. Even a backend that writes partial
/// output and then fails cannot damage the user's PDF.
pub fn rewrite_document(
    store: &Store,
    document: &mut Document,
    rewrite: impl FnOnce(&Path) -> Result<()>,
) -> Result<()> {
    let before = document.clone();
    let original = ensure_snapshot(store, &before)?;
    let id = uuid::Uuid::new_v4().to_string();
    let work_path = directory(store, "work")?.join(&id);
    fs::create_dir(&work_path)?;
    let workspace = Workspace(work_path);
    let mut marker = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(workspace.0.join(WORKSPACE_MARKER))?;
    marker.write_all(WORKSPACE_OWNER.as_bytes())?;
    marker.sync_all()?;
    drop(marker);
    let staged = workspace.0.join("document.pdf");
    copy_verified(&original, &staged, &before.current_hash)?;
    rewrite(&staged)
        .context("PDF text replacement failed on the working copy; original retained")?;
    filing::validate_pdf(&staged).context("Invalid rewritten PDF; original retained")?;
    let after_hash = filing::hash_file(&staged)?;
    if after_hash == before.current_hash {
        return Ok(());
    }
    save_object(store, &staged, &after_hash)?;
    write_new_json(
        &intent_path(store, &id)?,
        &RewriteIntent {
            version: 1,
            document: before.clone(),
            after_hash: after_hash.clone(),
        },
    )?;
    let mut operation = Operation {
        id: id.clone(),
        document_id: document.id.clone(),
        kind: "rewrite".into(),
        source: before.path.clone(),
        destination: before.path.clone(),
        hash: after_hash.clone(),
        status: "prepared".into(),
        timestamp: chrono::Utc::now().to_rfc3339(),
    };
    store.save_operation(&operation)?;
    if let Err(error) = replace_verified(
        store,
        Path::new(&before.path),
        &before.current_hash,
        &after_hash,
        &id,
    ) {
        recover_rewrite(store, &mut operation)?;
        *document = store
            .document(&document.id)?
            .context("Saved document is missing")?;
        return Err(error);
    }
    document.current_hash = after_hash;
    operation.status = "completed".into();
    if let Err(error) = store.commit_file_operation(document, &operation) {
        // A transient SQLite failure after replacement must be resolved before
        // naming/moving this PDF. Both byte versions are already durably saved.
        if recover_rewrite(store, &mut operation).is_ok() {
            *document = store
                .document(&document.id)?
                .context("Saved document is missing")?;
        } else {
            return Err(error)
                .context("PDF and original backup are safe; saving the rewrite state failed");
        }
    }
    Ok(())
}

/// Complete a committed replacement after a crash, or cancel it without
/// overwriting/deleting externally changed or missing PDFs.
pub(crate) fn recover_rewrite(store: &Store, operation: &mut Operation) -> Result<()> {
    let manifest = intent_path(store, &operation.id)?;
    ensure!(
        !index::is_reparse(&manifest),
        "PDF rewrite intent is missing or unsafe"
    );
    let intent: RewriteIntent = serde_json::from_slice(&fs::read(manifest)?)?;
    ensure!(
        intent.version == 1
            && intent.document.id == operation.document_id
            && intent.document.path == operation.source
            && operation.source == operation.destination
            && intent.after_hash == operation.hash,
        "PDF rewrite intent does not match the journal"
    );
    let original = object_path(store, &intent.document.current_hash)?;
    ensure!(
        !index::is_reparse(&original)
            && filing::hash_file(&original)? == intent.document.current_hash,
        "Original PDF backup cannot be verified"
    );
    let mut document = store
        .document(&operation.document_id)?
        .context("Saved document is missing")?;
    ensure!(
        document.path == operation.source,
        "Document was moved after the interrupted rewrite"
    );
    let current_hash = match fs::symlink_metadata(&operation.source) {
        Ok(_) => {
            ensure!(
                !index::is_reparse(Path::new(&operation.source)),
                "PDF is now a link; original backup retained"
            );
            Some(filing::hash_file(Path::new(&operation.source))?)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    if current_hash.as_deref() == Some(&intent.after_hash) {
        let output = object_path(store, &intent.after_hash)?;
        ensure!(
            !index::is_reparse(&output) && filing::hash_file(&output)? == intent.after_hash,
            "Rewritten PDF backup cannot be verified"
        );
        document.current_hash = intent.after_hash;
        document.error = None;
        operation.status = "completed".into();
    } else {
        operation.status = "aborted".into();
        match current_hash {
            Some(hash) if hash == intent.document.current_hash => {
                document = intent.document;
                document.text_layer_rewrite_skipped = true;
                let warning = "PDF text replacement was rolled back automatically. The original PDF and its backup are intact.";
                if !document
                    .processing_warnings
                    .iter()
                    .any(|text| text == warning)
                {
                    document.processing_warnings.push(warning.into());
                }
            }
            Some(hash) => {
                let old = document;
                document = Document::new(Path::new(&old.path), hash);
                document.id = old.id;
                document.original_name = old.original_name;
                document.original_hash = old.original_hash;
                document.fallback_date = old.fallback_date;
                document.created_at = old.created_at.or(document.created_at);
                document.processing_warnings.push(
                    "The PDF changed outside ScanPilot. Those changes were kept; an original backup remains available.".into());
            }
            None => {
                document.status = "missing".into();
                document.processing_warnings.push(
                    "The PDF was moved or deleted outside ScanPilot. It was not recreated; an original backup remains available.".into());
            }
        }
        document.error = None;
    }
    if document.status != "missing" {
        document.status = if document.metadata.is_some() && !document.names.is_empty() {
            "ready_to_file"
        } else {
            "queued"
        }
        .into();
    }
    document.attempts = 0;
    document.retry_after = 0;
    store.commit_file_operation(&document, operation)?;
    if let Err(error) = retain_interrupted_staging(store, operation) {
        tracing::warn!("Interrupted PDF staging retained: {error:#}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pdf(marker: &str) -> Vec<u8> {
        format!("%PDF-1.7\nxref\n%{marker}\nstartxref\n9\n%%EOF\n").into_bytes()
    }

    fn fixture() -> Result<(tempfile::TempDir, Store, Document)> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("original.pdf");
        fs::write(&path, pdf("original"))?;
        let store = Store::open(&directory.path().join("state.db"))?;
        let mut document = Document::new(&path, filing::hash_file(&path)?);
        document.metadata = Some(crate::model::Metadata {
            summary: "Saved context".into(),
            ..Default::default()
        });
        document.names = vec!["original.pdf".into()];
        store.save(&document)?;
        Ok((directory, store, document))
    }

    fn prepare_intent(store: &Store, document: &Document) -> Result<Operation> {
        ensure_snapshot(store, document)?;
        let work = directory(store, "work")?.join("synthetic-output.pdf");
        fs::write(&work, pdf("rewritten"))?;
        let hash = filing::hash_file(&work)?;
        save_object(store, &work, &hash)?;
        let id = uuid::Uuid::new_v4().to_string();
        write_new_json(
            &intent_path(store, &id)?,
            &RewriteIntent {
                version: 1,
                document: document.clone(),
                after_hash: hash.clone(),
            },
        )?;
        let operation = Operation {
            id,
            document_id: document.id.clone(),
            kind: "rewrite".into(),
            source: document.path.clone(),
            destination: document.path.clone(),
            hash,
            status: "prepared".into(),
            timestamp: "fixture".into(),
        };
        store.save_operation(&operation)?;
        Ok(operation)
    }

    #[test]
    fn snapshots_are_independent_deduplicated_and_never_silently_overwritten() -> Result<()> {
        let (_directory, store, document) = fixture()?;
        let original = ensure_snapshot(&store, &document)?;
        assert_eq!(ensure_snapshot(&store, &document)?, original);
        assert_eq!(fs::read_dir(directory(&store, "objects")?)?.count(), 1);
        fs::write(&document.path, pdf("user edit"))?;
        assert_eq!(
            fs::read(&original)?,
            pdf("original"),
            "A snapshot must not be a hardlink"
        );
        assert!(ensure_snapshot(&store, &document).is_err());
        fs::write(&document.path, pdf("original"))?;
        fs::write(&original, b"damaged backup")?;
        assert!(ensure_snapshot(&store, &document).is_err());
        assert_eq!(fs::read(&document.path)?, pdf("original"));
        assert_eq!(fs::read(&original)?, b"damaged backup");
        Ok(())
    }

    #[test]
    fn a_backend_that_partially_writes_then_fails_cannot_damage_the_original() -> Result<()> {
        let (_directory, store, mut document) = fixture()?;
        let original_path = PathBuf::from(&document.path);
        let result = rewrite_document(&store, &mut document, |working| {
            assert_ne!(working, original_path);
            fs::write(working, b"broken partial PDF")?;
            anyhow::bail!("Injected backend crash")
        });
        assert!(result.is_err());
        assert_eq!(fs::read(&original_path)?, pdf("original"));
        assert_eq!(
            fs::read(object_path(&store, &document.original_hash)?)?,
            pdf("original")
        );
        assert!(store.operations()?.is_empty());
        assert_eq!(fs::read_dir(directory(&store, "work")?)?.count(), 0);
        fs::write(&original_path, pdf("still editable"))?;
        fs::remove_file(original_path)?; // No surviving backup/PDF handle locks it.
        Ok(())
    }

    #[test]
    fn validated_rewrite_retains_original_and_commits_hash_with_journal() -> Result<()> {
        let (_directory, store, mut document) = fixture()?;
        rewrite_document(&store, &mut document, |working| {
            fs::write(working, pdf("rewritten"))?;
            Ok(())
        })?;
        assert_eq!(fs::read(&document.path)?, pdf("rewritten"));
        assert_ne!(document.original_hash, document.current_hash);
        assert_eq!(
            fs::read(object_path(&store, &document.original_hash)?)?,
            pdf("original")
        );
        assert_eq!(
            store.document(&document.id)?.unwrap().current_hash,
            document.current_hash
        );
        assert_eq!(store.operations()?[0].status, "completed");
        filing::recover(&store)?;
        assert_eq!(fs::read(&document.path)?, pdf("rewritten"));
        Ok(())
    }

    #[test]
    fn crash_recovery_handles_before_commit_after_commit_external_edit_and_deletion() -> Result<()>
    {
        for state in ["before", "after", "external", "missing"] {
            let (_directory, store, document) = fixture()?;
            let operation = prepare_intent(&store, &document)?;
            match state {
                "after" => fs::write(&document.path, pdf("rewritten"))?,
                "external" => fs::write(&document.path, pdf("user edit"))?,
                "missing" => fs::remove_file(&document.path)?,
                _ => {}
            }
            filing::recover(&store)?;
            let restored = store.document(&document.id)?.unwrap();
            let status = &store.operations()?[0].status;
            match state {
                "after" => {
                    assert_eq!(status, "completed");
                    assert_eq!(restored.current_hash, operation.hash);
                    assert_eq!(fs::read(&document.path)?, pdf("rewritten"));
                }
                "before" => {
                    assert_eq!(status, "aborted");
                    assert!(restored.text_layer_rewrite_skipped);
                    assert_eq!(fs::read(&document.path)?, pdf("original"));
                }
                "external" => {
                    assert_eq!(status, "aborted");
                    assert_eq!(restored.status, "queued");
                    assert!(restored.metadata.is_none());
                    assert_eq!(fs::read(&document.path)?, pdf("user edit"));
                    assert_eq!(
                        restored.current_hash,
                        filing::hash_file(Path::new(&document.path))?
                    );
                }
                _ => {
                    assert_eq!(status, "aborted");
                    assert_eq!(restored.status, "missing");
                    assert!(
                        !Path::new(&document.path).exists(),
                        "Do not resurrect user-deleted PDFs"
                    );
                }
            }
            assert_eq!(
                fs::read(object_path(&store, &document.original_hash)?)?,
                pdf("original")
            );
            filing::recover(&store)?; // Idempotent.
        }
        Ok(())
    }

    #[test]
    fn concurrent_external_changes_are_not_overwritten_by_a_finished_rewrite() -> Result<()> {
        let (_directory, store, mut document) = fixture()?;
        let live = document.path.clone();
        assert!(
            rewrite_document(&store, &mut document, |working| {
                fs::write(working, pdf("rewritten"))?;
                fs::write(&live, pdf("user edit"))?;
                Ok(())
            })
            .is_err()
        );
        assert_eq!(fs::read(&live)?, pdf("user edit"));
        assert_eq!(store.operations()?[0].status, "aborted");
        assert_eq!(document.current_hash, filing::hash_file(Path::new(&live))?);
        assert_eq!(
            fs::read(object_path(&store, &document.original_hash)?)?,
            pdf("original")
        );
        Ok(())
    }

    #[test]
    fn a_preexisting_staging_name_is_never_overwritten_or_deleted() -> Result<()> {
        let (_directory, store, document) = fixture()?;
        let mut operation = prepare_intent(&store, &document)?;
        let sibling = Path::new(&document.path)
            .with_file_name(format!(".scanpilot-rewrite-{}.tmp", operation.id));
        fs::write(&sibling, b"preexisting content")?;
        assert!(
            replace_verified(
                &store,
                Path::new(&document.path),
                &document.current_hash,
                &operation.hash,
                &operation.id
            )
            .is_err()
        );
        assert_eq!(fs::read(&sibling)?, b"preexisting content");
        assert_eq!(fs::read(&document.path)?, pdf("original"));
        recover_rewrite(&store, &mut operation)?;
        assert_eq!(
            fs::read(&sibling)?,
            b"preexisting content",
            "Recovery must not claim an unowned staging name"
        );
        Ok(())
    }

    #[test]
    fn crash_between_pdf_replacement_and_sqlite_commit_is_recovered() -> Result<()> {
        let (directory, store, mut document) = fixture()?;
        let database = rusqlite::Connection::open(directory.path().join("state.db"))?;
        database.execute_batch(
            "CREATE TRIGGER reject_rewrite_commit BEFORE UPDATE ON operations
             BEGIN SELECT RAISE(FAIL,'Injected commit failure'); END;",
        )?;
        assert!(
            rewrite_document(&store, &mut document, |working| {
                fs::write(working, pdf("rewritten"))?;
                Ok(())
            })
            .is_err()
        );
        assert_eq!(fs::read(&document.path)?, pdf("rewritten"));
        assert_eq!(store.operations()?[0].status, "prepared");
        assert_ne!(
            store.document(&document.id)?.unwrap().current_hash,
            document.current_hash
        );
        database.execute_batch("DROP TRIGGER reject_rewrite_commit")?;
        filing::recover(&store)?;
        assert_eq!(store.operations()?[0].status, "completed");
        assert_eq!(
            store.document(&document.id)?.unwrap().current_hash,
            document.current_hash
        );
        assert_eq!(
            fs::read(object_path(&store, &document.original_hash)?)?,
            pdf("original")
        );
        Ok(())
    }

    #[test]
    fn restart_cleans_owned_workspaces_and_retains_partial_staging_outside_the_inbox() -> Result<()>
    {
        let (_directory, store, document) = fixture()?;
        let operation = prepare_intent(&store, &document)?;
        let abandoned = directory(&store, "work")?.join(uuid::Uuid::new_v4().to_string());
        fs::create_dir(&abandoned)?;
        fs::write(abandoned.join(WORKSPACE_MARKER), WORKSPACE_OWNER)?;
        fs::write(abandoned.join("document.pdf"), b"unfinished working copy")?;
        let unrelated = directory(&store, "work")?.join("not-an-app-workspace");
        fs::create_dir(&unrelated)?;
        fs::write(unrelated.join("keep.txt"), b"keep")?;
        let unowned_uuid = directory(&store, "work")?.join(uuid::Uuid::new_v4().to_string());
        fs::create_dir(&unowned_uuid)?;
        fs::write(unowned_uuid.join("keep.txt"), b"keep this too")?;
        let sibling = Path::new(&document.path)
            .with_file_name(format!(".scanpilot-rewrite-{}.tmp", operation.id));
        fs::write(&sibling, b"partial replacement")?;
        write_new_json(
            &directory(&store, "staging")?.join(format!("{}.json", operation.id)),
            &StagingOwnership {
                source: operation.source.clone(),
                after_hash: operation.hash.clone(),
            },
        )?;
        filing::recover(&store)?;
        clean_workspaces(&store)?;
        assert!(!abandoned.exists());
        assert!(unrelated.join("keep.txt").exists());
        assert!(unowned_uuid.join("keep.txt").exists());
        assert!(!sibling.exists());
        let retained: Vec<_> =
            fs::read_dir(directory(&store, "interrupted")?)?.collect::<std::io::Result<_>>()?;
        assert_eq!(retained.len(), 1);
        assert_eq!(fs::read(retained[0].path())?, b"partial replacement");
        assert_eq!(fs::read(&document.path)?, pdf("original"));
        assert_eq!(
            fs::read(object_path(&store, &document.original_hash)?)?,
            pdf("original")
        );
        Ok(())
    }

    #[test]
    #[ignore = "Requires SCANPILOT_CLOUD_TEST_DIR pointing to an existing local/cloud-synced test parent"]
    fn backup_and_rewrite_on_actual_cloud_storage() -> Result<()> {
        let parent =
            std::env::var_os("SCANPILOT_CLOUD_TEST_DIR").context("Set SCANPILOT_CLOUD_TEST_DIR")?;
        let isolated = tempfile::Builder::new()
            .prefix("scanpilot-backup-smoke-")
            .tempdir_in(parent)?;
        let source = isolated.path().join("synthetic.pdf");
        fs::write(&source, pdf("original"))?;
        let store = Store::open(&isolated.path().join("state.db"))?;
        let mut document = Document::new(&source, filing::hash_file(&source)?);
        store.save(&document)?;
        rewrite_document(&store, &mut document, |working| {
            fs::write(working, pdf("rewritten"))?;
            Ok(())
        })?;
        assert_eq!(fs::read(&source)?, pdf("rewritten"));
        assert_eq!(
            fs::read(object_path(&store, &document.original_hash)?)?,
            pdf("original")
        );
        filing::recover(&store)?;
        fs::remove_file(source)?; // No surviving document locks on the real target volume.
        drop(store);
        isolated.close()?;
        Ok(())
    }
}

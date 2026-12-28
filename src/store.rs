use crate::model::{ChatMessage, Document, Operation};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use std::{path::Path, sync::Mutex};

/// One serialized SQLite connection; all durable filesystem intents live here.
pub struct Store {
    connection: Mutex<Connection>,
    directory: std::path::PathBuf,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        let mut connection = Connection::open(path).context("Open application database")?;
        connection.busy_timeout(std::time::Duration::from_secs(10))?;
        connection.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA synchronous=FULL;
             PRAGMA foreign_keys=ON;
             CREATE TABLE IF NOT EXISTS schema_version(version INTEGER NOT NULL);
             INSERT INTO schema_version SELECT 1 WHERE NOT EXISTS(SELECT 1 FROM schema_version);
             CREATE TABLE IF NOT EXISTS documents(id TEXT PRIMARY KEY, body TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS operations(id TEXT PRIMARY KEY, body TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS file_hashes(path TEXT PRIMARY KEY, hash TEXT NOT NULL);
             CREATE INDEX IF NOT EXISTS file_hashes_hash ON file_hashes(hash);
             CREATE TABLE IF NOT EXISTS hash_scan(
                 root TEXT PRIMARY KEY, complete INTEGER NOT NULL, scanned INTEGER NOT NULL);",
        )?;
        let version: i64 =
            connection.query_row("SELECT version FROM schema_version", [], |row| row.get(0))?;
        if !(1..=2).contains(&version) {
            bail!("Unsupported database schema {version}");
        }
        if version == 1 {
            let migration = connection.transaction()?;
            migration.execute_batch(
                "CREATE TABLE IF NOT EXISTS chat_messages(
                    sequence INTEGER PRIMARY KEY AUTOINCREMENT,
                    id TEXT NOT NULL UNIQUE,
                    document_id TEXT NOT NULL REFERENCES documents(id),
                    role TEXT NOT NULL CHECK(role IN ('user','assistant')),
                    content TEXT NOT NULL,
                    created_at TEXT NOT NULL);
                 CREATE INDEX IF NOT EXISTS chat_messages_document
                    ON chat_messages(document_id,sequence);
                 UPDATE schema_version SET version=2;
                 PRAGMA user_version=2;",
            )?;
            migration.commit()?;
        }
        Ok(Self {
            connection: Mutex::new(connection),
            directory: std::fs::canonicalize(
                path.parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .unwrap_or(Path::new(".")),
            )?,
        })
    }

    pub fn directory(&self) -> &Path {
        &self.directory
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, Connection>> {
        self.connection
            .lock()
            .map_err(|_| anyhow::anyhow!("Database lock poisoned"))
    }

    pub fn documents(&self) -> Result<Vec<Document>> {
        self.list("SELECT body FROM documents ORDER BY id")
    }

    pub fn document(&self, id: &str) -> Result<Option<Document>> {
        let body: Option<String> = self
            .lock()?
            .query_row("SELECT body FROM documents WHERE id=?1", [id], |row| {
                row.get(0)
            })
            .optional()?;
        body.map(|body| serde_json::from_str(&body).context("Read saved document profile"))
            .transpose()
    }

    pub fn chat_messages(&self, document_id: &str) -> Result<Vec<ChatMessage>> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT id,document_id,role,content,created_at FROM chat_messages
             WHERE document_id=?1 ORDER BY sequence",
        )?;
        let messages = statement.query_map([document_id], |row| {
            Ok(ChatMessage {
                id: row.get(0)?,
                document_id: row.get(1)?,
                role: row.get(2)?,
                content: row.get(3)?,
                created_at: row.get(4)?,
            })
        })?;
        Ok(messages.collect::<rusqlite::Result<_>>()?)
    }

    pub fn append_chat_message(&self, message: &ChatMessage) -> Result<()> {
        ensure!(
            matches!(message.role.as_str(), "user" | "assistant"),
            "Invalid document chat role"
        );
        ensure!(
            !message.content.trim().is_empty() && message.content.chars().count() <= 65536,
            "Document chat message is empty or exceeds 65536 characters"
        );
        ensure!(
            uuid::Uuid::parse_str(&message.id).is_ok(),
            "Invalid document chat message ID"
        );
        self.lock()?.execute(
            "INSERT INTO chat_messages(id,document_id,role,content,created_at) VALUES(?1,?2,?3,?4,?5)",
            params![message.id,message.document_id,message.role,message.content,message.created_at],
        )?;
        Ok(())
    }

    pub fn operations(&self) -> Result<Vec<Operation>> {
        self.list("SELECT body FROM operations ORDER BY rowid")
    }

    fn list<T: serde::de::DeserializeOwned>(&self, sql: &str) -> Result<Vec<T>> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(sql)?;
        let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
        rows.map(|row| Ok(serde_json::from_str(&row?)?)).collect()
    }

    pub fn save(&self, document: &Document) -> Result<()> {
        let mut connection = self.lock()?;
        let transaction = connection.transaction()?;
        transaction.execute(
            "INSERT INTO documents(id,body) VALUES(?1,?2)
             ON CONFLICT(id) DO UPDATE SET body=excluded.body",
            params![document.id, serde_json::to_string(document)?],
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// Merge OCR only, without overwriting concurrent filing/analysis or restoring
    /// a profile that was removed while OCR was running.
    pub fn save_question_ocr(
        &self,
        source: &Document,
        pages: Vec<crate::model::OcrPage>,
    ) -> Result<Document> {
        let mut connection = self.lock()?;
        let transaction =
            connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let body: String = transaction
            .query_row(
                "SELECT body FROM documents WHERE id=?1",
                [&source.id],
                |row| row.get(0),
            )
            .context("Document was removed during OCR")?;
        let mut current: Document = serde_json::from_str(&body)?;
        ensure!(
            current.current_hash == source.current_hash && current.path == source.path,
            "Document changed during OCR; ask again using its current location"
        );
        if !current.has_ocr_text() {
            current.pages = pages;
            transaction.execute(
                "UPDATE documents SET body=?2 WHERE id=?1",
                params![current.id, serde_json::to_string(&current)?],
            )?;
        }
        transaction.commit()?;
        Ok(current)
    }

    pub fn save_operation(&self, operation: &Operation) -> Result<()> {
        self.lock()?.execute(
            "INSERT INTO operations(id,body) VALUES(?1,?2)
             ON CONFLICT(id) DO UPDATE SET body=excluded.body",
            params![operation.id, serde_json::to_string(operation)?],
        )?;
        Ok(())
    }

    /// Commit the profile, journal outcome and hash index together. A crash must
    /// never leave a new profile coupled to a still-pending transfer.
    pub fn commit_file_operation(&self, document: &Document, operation: &Operation) -> Result<()> {
        ensure!(
            matches!(operation.status.as_str(), "completed" | "aborted"),
            "Operation must be terminal"
        );
        let mut connection = self.lock()?;
        let transaction = connection.transaction()?;
        transaction.execute(
            "INSERT INTO documents(id,body) VALUES(?1,?2)
             ON CONFLICT(id) DO UPDATE SET body=excluded.body",
            params![document.id, serde_json::to_string(document)?],
        )?;
        transaction.execute(
            "INSERT INTO operations(id,body) VALUES(?1,?2)
             ON CONFLICT(id) DO UPDATE SET body=excluded.body",
            params![operation.id, serde_json::to_string(operation)?],
        )?;
        if operation.status == "completed" && operation.kind != "copy_import" {
            transaction.execute("DELETE FROM file_hashes WHERE path=?1", [&operation.source])?;
        }
        if matches!(document.status.as_str(), "missing" | "deleted") {
            transaction.execute("DELETE FROM file_hashes WHERE path=?1", [&document.path])?;
        } else {
            transaction.execute(
                "INSERT INTO file_hashes(path,hash) VALUES(?1,?2)
                 ON CONFLICT(path) DO UPDATE SET hash=excluded.hash",
                params![document.path, document.current_hash],
            )?;
        }
        transaction.commit()?;
        Ok(())
    }

    /// Forget one retained profile and its conversations/completed journal entries.
    /// This transaction never opens, changes or deletes the associated PDF.
    pub fn forget_document(&self, id: &str) -> Result<()> {
        let mut connection = self.lock()?;
        let transaction = connection.transaction()?;
        let operations: Vec<Operation> = {
            let mut statement = transaction.prepare("SELECT body FROM operations")?;
            let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
            rows.map(|row| Ok(serde_json::from_str(&row?)?))
                .collect::<Result<_>>()?
        };
        for operation in operations.iter().filter(|op| op.document_id == id) {
            ensure!(
                ["completed", "undone", "aborted"].contains(&operation.status.as_str()),
                "An interrupted filesystem operation must be recovered before forgetting this profile"
            );
            transaction.execute("DELETE FROM operations WHERE id=?1", [&operation.id])?;
        }
        transaction.execute("DELETE FROM chat_messages WHERE document_id=?1", [id])?;
        ensure!(
            transaction.execute("DELETE FROM documents WHERE id=?1", [id])? == 1,
            "Saved document profile no longer exists"
        );
        transaction.commit()?;
        Ok(())
    }

    pub fn index_hash(&self, path: &Path, hash: &str) -> Result<()> {
        self.lock()?.execute(
            "INSERT INTO file_hashes(path,hash) VALUES(?1,?2)
             ON CONFLICT(path) DO UPDATE SET hash=excluded.hash",
            params![path.to_string_lossy(), hash],
        )?;
        Ok(())
    }

    pub fn remove_hash(&self, path: &Path) -> Result<()> {
        self.lock()?.execute(
            "DELETE FROM file_hashes WHERE path=?1",
            [path.to_string_lossy()],
        )?;
        Ok(())
    }

    pub fn hash_matches(&self, hash: &str, exclude_id: &str) -> Result<Vec<String>> {
        let documents = self.documents()?;
        let excluded = documents
            .iter()
            .find(|doc| doc.id == exclude_id)
            .map(|doc| &doc.path);
        let mut matches: Vec<String> = documents
            .iter()
            .filter(|doc| {
                doc.id != exclude_id && (doc.current_hash == hash || doc.original_hash == hash)
            })
            .map(|doc| doc.path.clone())
            .collect();
        let connection = self.lock()?;
        let mut statement = connection.prepare("SELECT path FROM file_hashes WHERE hash=?1")?;
        for path in statement.query_map([hash], |row| row.get::<_, String>(0))? {
            let path = path?;
            if excluded != Some(&path) {
                matches.push(path);
            }
        }
        matches.sort();
        matches.dedup();
        Ok(matches)
    }

    pub fn set_hash_scan_coverage(
        &self,
        root: &Path,
        complete: bool,
        scanned: usize,
    ) -> Result<()> {
        self.lock()?.execute(
            "INSERT INTO hash_scan(root,complete,scanned) VALUES(?1,?2,?3)
             ON CONFLICT(root) DO UPDATE SET complete=excluded.complete,scanned=excluded.scanned",
            params![root.to_string_lossy(), complete, scanned as i64],
        )?;
        Ok(())
    }

    pub fn hash_scan_coverage(&self) -> Result<Vec<(String, bool, usize)>> {
        let connection = self.lock()?;
        let mut statement =
            connection.prepare("SELECT root,complete,scanned FROM hash_scan ORDER BY root")?;
        let rows = statement.query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get::<_, i64>(2)? as usize))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_journal_commit_cannot_partially_update_a_document() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(&dir.path().join("state.db"))?;
        let mut doc = Document::new(&dir.path().join("source.pdf"), "fixture".into());
        store.save(&doc)?;
        store.index_hash(Path::new(&doc.path), &doc.current_hash)?;
        let original = doc.path.clone();
        let mut op = Operation {
            id: uuid::Uuid::new_v4().to_string(),
            document_id: doc.id.clone(),
            kind: "move".into(),
            source: original.clone(),
            destination: dir.path().join("target.pdf").to_string_lossy().into(),
            hash: doc.current_hash.clone(),
            status: "finalized".into(),
            timestamp: "fixture".into(),
        };
        store.save_operation(&op)?;
        store.lock()?.execute_batch(
            "CREATE TRIGGER reject_journal_update BEFORE UPDATE ON operations
             BEGIN SELECT RAISE(FAIL,'Injected commit failure'); END;",
        )?;
        doc.path = op.destination.clone();
        op.status = "completed".into();
        assert!(store.commit_file_operation(&doc, &op).is_err());
        assert_eq!(store.document(&doc.id)?.unwrap().path, original);
        assert_eq!(store.operations()?[0].status, "finalized");
        Ok(())
    }

    #[test]
    fn forgetting_history_removes_only_its_profile_chat_and_completed_operations() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("archive.pdf");
        std::fs::write(&source, b"PDF must remain unchanged")?;
        let database = dir.path().join("state.db");
        let store = Store::open(&database)?;
        let doc = Document::new(&source, "fixture".into());
        let other = Document::new(&dir.path().join("other.pdf"), "other".into());
        store.save(&doc)?;
        store.save(&other)?;
        store.append_chat_message(&ChatMessage {
            id: uuid::Uuid::new_v4().to_string(),
            document_id: doc.id.clone(),
            role: "user".into(),
            content: "Synthetic question".into(),
            created_at: "2026-12-27".into(),
        })?;
        store.save_operation(&Operation {
            id: uuid::Uuid::new_v4().to_string(),
            document_id: doc.id.clone(),
            kind: "move".into(),
            source: "old.pdf".into(),
            destination: doc.path.clone(),
            hash: "fixture".into(),
            status: "completed".into(),
            timestamp: "2026-12-27".into(),
        })?;
        store.forget_document(&doc.id)?;
        drop(store);
        let store = Store::open(&database)?;
        assert!(store.document(&doc.id)?.is_none());
        assert!(store.chat_messages(&doc.id)?.is_empty());
        assert!(store.operations()?.is_empty());
        assert!(store.document(&other.id)?.is_some());
        assert_eq!(std::fs::read(&source)?, b"PDF must remain unchanged");
        Ok(())
    }

    #[test]
    fn forgetting_an_unresolved_journal_rolls_back_every_removal() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(&dir.path().join("state.db"))?;
        let doc = Document::new(&dir.path().join("missing.pdf"), "fixture".into());
        store.save(&doc)?;
        for status in ["completed", "finalized"] {
            store.save_operation(&Operation {
                id: uuid::Uuid::new_v4().to_string(),
                document_id: doc.id.clone(),
                kind: "move".into(),
                source: "old.pdf".into(),
                destination: doc.path.clone(),
                hash: "fixture".into(),
                status: status.into(),
                timestamp: "2026-12-27".into(),
            })?;
        }
        assert!(store.forget_document(&doc.id).is_err());
        assert!(store.document(&doc.id)?.is_some());
        assert_eq!(store.operations()?.len(), 2);
        Ok(())
    }

    #[test]
    fn persistence_duplicates_and_scan_coverage() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("state.db");
        let document = Document::new(Path::new("one.pdf"), "abc".into());
        {
            let store = Store::open(&path)?;
            store.save(&document)?;
            store.index_hash(Path::new("archive/two.pdf"), "abc")?;
            store.set_hash_scan_coverage(Path::new("archive"), false, 1)?;
        }
        let store = Store::open(&path)?;
        assert_eq!(store.documents()?[0].id, document.id);
        assert_eq!(
            store.hash_matches("abc", &document.id)?,
            vec!["archive/two.pdf"]
        );
        assert!(!store.hash_scan_coverage()?[0].1);
        store.set_hash_scan_coverage(Path::new("archive"), true, 2)?;
        assert_eq!(store.hash_scan_coverage()?[0], ("archive".into(), true, 2));
        Ok(())
    }

    #[test]
    fn legacy_profile_migrates_without_losing_documents_and_chat_survives_missing_pdf() -> Result<()>
    {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("state.db");
        let doc = Document::new(
            &directory.path().join("already-missing.pdf"),
            "synthetic".into(),
        );
        let mut legacy = serde_json::to_value(&doc)?;
        legacy.as_object_mut().unwrap().remove("values");
        legacy.as_object_mut().unwrap().remove("values_version");
        {
            let connection = Connection::open(&path)?;
            connection.execute_batch(
                "CREATE TABLE schema_version(version INTEGER NOT NULL);
                INSERT INTO schema_version VALUES(1);
                CREATE TABLE documents(id TEXT PRIMARY KEY,body TEXT NOT NULL);",
            )?;
            connection.execute(
                "INSERT INTO documents VALUES(?1,?2)",
                params![doc.id, legacy.to_string()],
            )?;
        }
        let store = Store::open(&path)?;
        assert_eq!(store.document(&doc.id)?.unwrap().values_version, 0);
        assert!(!Path::new(&doc.path).exists());
        let message = ChatMessage {
            id: uuid::Uuid::new_v4().to_string(),
            document_id: doc.id.clone(),
            role: "user".into(),
            content: "Welche Vertragsnummer ist angegeben?".into(),
            created_at: chrono::Utc::now().to_rfc3339(),
        };
        store.append_chat_message(&message)?;
        drop(store);
        let store = Store::open(&path)?;
        assert_eq!(store.chat_messages(&doc.id)?[0].content, message.content);
        assert_eq!(store.documents()?.len(), 1);
        let version: i64 =
            store
                .lock()?
                .query_row("SELECT version FROM schema_version", [], |row| row.get(0))?;
        assert_eq!(version, 2);
        Ok(())
    }

    #[test]
    fn chat_is_document_scoped_and_rejects_unknown_documents_and_roles() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(&dir.path().join("state.db"))?;
        let first = Document::new(Path::new("one.pdf"), "one".into());
        let second = Document::new(Path::new("two.pdf"), "two".into());
        store.save(&first)?;
        store.save(&second)?;
        let mut message = ChatMessage {
            id: uuid::Uuid::new_v4().to_string(),
            document_id: first.id.clone(),
            role: "assistant".into(),
            content: "Saved answer".into(),
            created_at: chrono::Utc::now().to_rfc3339(),
        };
        store.append_chat_message(&message)?;
        assert!(store.chat_messages(&second.id)?.is_empty());
        message.id = uuid::Uuid::new_v4().to_string();
        message.document_id = "unknown".into();
        assert!(store.append_chat_message(&message).is_err());
        message.document_id = first.id.clone();
        message.role = "system".into();
        assert!(store.append_chat_message(&message).is_err());
        Ok(())
    }
}

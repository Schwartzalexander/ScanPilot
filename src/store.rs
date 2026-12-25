use crate::model::{Document, Operation};
use anyhow::{Context, Result, bail};
use rusqlite::{Connection, params};
use std::{path::Path, sync::Mutex};

/// One serialized SQLite connection; all durable filesystem intents live here.
pub struct Store {
    connection: Mutex<Connection>,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        let connection = Connection::open(path).context("Open application database")?;
        connection.busy_timeout(std::time::Duration::from_secs(10))?;
        connection.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA synchronous=FULL;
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
        if version != 1 {
            bail!("Unsupported database schema {version}");
        }
        Ok(Self {
            connection: Mutex::new(connection),
        })
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, Connection>> {
        self.connection
            .lock()
            .map_err(|_| anyhow::anyhow!("Database lock poisoned"))
    }

    pub fn documents(&self) -> Result<Vec<Document>> {
        self.list("SELECT body FROM documents ORDER BY id")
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

    pub fn save_operation(&self, operation: &Operation) -> Result<()> {
        self.lock()?.execute(
            "INSERT INTO operations(id,body) VALUES(?1,?2)
             ON CONFLICT(id) DO UPDATE SET body=excluded.body",
            params![operation.id, serde_json::to_string(operation)?],
        )?;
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
}

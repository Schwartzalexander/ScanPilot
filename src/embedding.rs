//! Optional local directory-path embeddings. Never opens archived PDFs or enumerates filenames.
use crate::{config::Config, index::Directory, llm::Ollama, model::Metadata};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};
use std::{collections::HashSet, path::Path, time::Duration};

const MAX_DIRECTORIES: usize = 50_000;
const MAX_DIMENSIONS: usize = 8192;
const BATCH_SIZE: usize = 32;

pub fn retrieve(
    config: &Config,
    app_dir: &Path,
    metadata: &Metadata,
    dirs: &[Directory],
    limit: usize,
) -> Result<Vec<Directory>> {
    ensure!(
        limit > 0 && limit <= 256,
        "Embedding candidate limit must be 1..256"
    );
    ensure!(
        dirs.len() <= MAX_DIRECTORIES,
        "Directory index exceeds 50000 paths; narrow archive roots or disable embeddings"
    );
    ensure!(
        dirs.iter()
            .map(|directory| directory.path.as_os_str().len())
            .sum::<usize>()
            <= 32 * 1024 * 1024,
        "Directory paths exceed the 32 MiB embedding index limit; narrow archive roots"
    );
    ensure!(
        !config.ollama.embedding_model.trim().is_empty(),
        "Select an installed Ollama embedding model before enabling embedding retrieval"
    );
    if dirs.is_empty() {
        return Ok(Vec::new());
    }
    let client = Ollama::new(config, app_dir)?;
    let query = serde_json::to_string(metadata)?;
    ensure!(
        query.len() <= 16384,
        "Metadata exceeds the embedding query limit"
    );
    let query_vectors = client.embed(&[query])?;
    let query = query_vectors
        .first()
        .context("Embedding server returned no query vector")?;
    ensure!(
        query.len() <= MAX_DIMENSIONS,
        "Embedding model exceeds 8192 dimensions; select a smaller embedding model"
    );
    let mut connection = Connection::open(app_dir.join("embeddings.db"))
        .context("Open directory-path embedding cache")?;
    initialize_cache(&mut connection)?;
    let keys = dirs
        .iter()
        .map(|directory| cache_key(config, directory))
        .collect::<Vec<_>>();
    // Keep only this exact live index/model/endpoint. Renamed/deleted paths and stale model
    // entries are evicted rather than reused or accumulating indefinitely.
    prune_cache(&mut connection, &keys)?;
    let mut vectors = vec![None; dirs.len()];
    let mut missing = Vec::new();
    let mut ids = HashSet::new();
    for (index, directory) in dirs.iter().enumerate() {
        ensure!(
            ids.insert(&directory.id),
            "Directory index contains duplicate IDs"
        );
        let cached: Option<Vec<u8>> = connection
            .query_row(
                "SELECT vector FROM path_embeddings WHERE cache_key=?1",
                [&keys[index]],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(vector) = cached.and_then(|bytes| decode(&bytes, query.len()).ok()) {
            vectors[index] = Some(vector);
        } else {
            missing.push(index);
        }
    }
    for batch in missing.chunks(BATCH_SIZE) {
        let paths = batch
            .iter()
            .map(|index| dirs[*index].path.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        let embedded = client.embed(&paths)?;
        ensure!(
            embedded.len() == batch.len(),
            "Embedding response lost directory paths"
        );
        let transaction = connection.transaction()?;
        for (&index, vector) in batch.iter().zip(embedded) {
            ensure!(
                vector.len() == query.len(),
                "Embedding model returned inconsistent query/path dimensions; invalidate the model or use a compatible embedding model"
            );
            let bytes = encode(&vector)?;
            transaction.execute(
                "INSERT INTO path_embeddings(cache_key,vector) VALUES(?1,?2)
                 ON CONFLICT(cache_key) DO UPDATE SET vector=excluded.vector",
                params![keys[index], bytes],
            ).context("Embedding cache exceeded its 128 MiB limit or cannot be written; narrow archive roots or disable embeddings")?;
            vectors[index] = Some(vector);
        }
        transaction.commit()?;
    }
    let mut scores = vectors
        .iter()
        .enumerate()
        .map(|(index, vector)| {
            let vector = vector
                .as_ref()
                .context("Missing directory-path embedding")?;
            Ok((index, cosine(query, vector)?))
        })
        .collect::<Result<Vec<_>>>()?;
    scores.sort_by(|(left_index, left), (right_index, right)| {
        right
            .total_cmp(left)
            .then_with(|| dirs[*left_index].path.cmp(&dirs[*right_index].path))
    });
    // Scores are retrieval hints only, never fake confidence percentages.
    Ok(scores
        .into_iter()
        .take(limit)
        .map(|(index, _)| dirs[index].clone())
        .collect())
}

fn cache_key(config: &Config, directory: &Directory) -> String {
    let mut hash = Sha256::new();
    let path = directory.path.to_string_lossy();
    for value in [
        "scanpilot-path-embedding-v1",
        config.ollama.base_url.trim_end_matches('/'),
        &config.ollama.embedding_model,
        &directory.id,
        path.as_ref(),
    ] {
        hash.update((value.len() as u64).to_le_bytes());
        hash.update(value.as_bytes());
    }
    format!("{:x}", hash.finalize())
}

fn initialize_cache(connection: &mut Connection) -> Result<()> {
    connection.busy_timeout(Duration::from_secs(5))?;
    connection.execute_batch(
        "PRAGMA page_size=4096;
         PRAGMA max_page_count=32768;
         PRAGMA journal_mode=DELETE;
         PRAGMA secure_delete=ON;
         CREATE TABLE IF NOT EXISTS path_embeddings(
            cache_key TEXT PRIMARY KEY NOT NULL,
            vector BLOB NOT NULL
         );",
    )?;
    let version: u32 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    ensure!(
        version <= 1,
        "Embedding cache was created by a newer ScanPilot version"
    );
    connection.pragma_update(None, "user_version", 1)?;
    Ok(())
}

fn prune_cache(connection: &mut Connection, keys: &[String]) -> Result<()> {
    let transaction = connection.transaction()?;
    transaction.execute_batch(
        "CREATE TEMP TABLE live_embedding_keys(cache_key TEXT PRIMARY KEY NOT NULL);",
    )?;
    {
        let mut insert = transaction
            .prepare("INSERT OR IGNORE INTO live_embedding_keys(cache_key) VALUES(?1)")?;
        for key in keys {
            insert.execute([key])?;
        }
    }
    transaction.execute_batch(
        "DELETE FROM path_embeddings WHERE cache_key NOT IN (SELECT cache_key FROM live_embedding_keys);
         DROP TABLE live_embedding_keys;",
    )?;
    transaction.commit()?;
    Ok(())
}

fn encode(vector: &[f32]) -> Result<Vec<u8>> {
    ensure!(
        !vector.is_empty()
            && vector.len() <= MAX_DIMENSIONS
            && vector.iter().all(|value| value.is_finite()),
        "Invalid embedding vector"
    );
    Ok(vector
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect())
}

fn decode(bytes: &[u8], dimensions: usize) -> Result<Vec<f32>> {
    ensure!(
        dimensions > 0 && dimensions <= MAX_DIMENSIONS && bytes.len() == dimensions * 4,
        "Invalid cached embedding dimensions"
    );
    let vector = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|value| f32::from_le_bytes([value[0], value[1], value[2], value[3]]))
        .collect::<Vec<_>>();
    ensure!(
        vector.iter().all(|value| value.is_finite())
            && vector.iter().any(|value| value.abs() > f32::EPSILON),
        "Invalid cached embedding values"
    );
    Ok(vector)
}

fn cosine(left: &[f32], right: &[f32]) -> Result<f64> {
    ensure!(
        !left.is_empty() && left.len() == right.len(),
        "Incompatible embedding dimensions"
    );
    let mut dot = 0.0_f64;
    let mut left_length = 0.0_f64;
    let mut right_length = 0.0_f64;
    for (&left, &right) in left.iter().zip(right) {
        ensure!(
            left.is_finite() && right.is_finite(),
            "Nonfinite embedding value"
        );
        let (left, right) = (left as f64, right as f64);
        dot += left * right;
        left_length += left * left;
        right_length += right * right;
    }
    ensure!(
        left_length > 0.0 && right_length > 0.0,
        "Empty/zero embedding vector"
    );
    Ok((dot / (left_length.sqrt() * right_length.sqrt())).clamp(-1.0, 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cosine_and_binary_cache_validation() {
        assert_eq!(cosine(&[1.0, 0.0], &[1.0, 0.0]).unwrap(), 1.0);
        assert_eq!(cosine(&[1.0, 0.0], &[0.0, 1.0]).unwrap(), 0.0);
        assert!(cosine(&[0.0], &[1.0]).is_err());
        let values = [0.1, 0.2, 0.3];
        assert_eq!(decode(&encode(&values).unwrap(), 3).unwrap(), values);
        assert!(decode(&[0, 0, 0], 1).is_err());
        assert!(encode(&[f32::NAN]).is_err());
    }

    #[test]
    fn cache_invalidation_keys_model_server_and_path() {
        let mut config = Config::default();
        let mut directory = Directory {
            id: "id".into(),
            path: r"C:\Archive\Insurance".into(),
        };
        let first = cache_key(&config, &directory);
        config.ollama.embedding_model = "different-model".into();
        let second = cache_key(&config, &directory);
        assert_ne!(first, second);
        config.ollama.base_url = "http://192.168.1.1:11434".into();
        let third = cache_key(&config, &directory);
        assert_ne!(second, third);
        directory.path = r"C:\Archive\Vehicles".into();
        assert_ne!(third, cache_key(&config, &directory));
    }

    #[test]
    fn cache_prunes_stale_index_entries_and_bounds_disk() {
        let mut connection = Connection::open_in_memory().unwrap();
        initialize_cache(&mut connection).unwrap();
        for key in ["live", "renamed", "deleted", "old-model"] {
            connection
                .execute(
                    "INSERT INTO path_embeddings VALUES(?1,?2)",
                    params![key, encode(&[1.0]).unwrap()],
                )
                .unwrap();
        }
        prune_cache(&mut connection, &["live".into()]).unwrap();
        let keys = connection
            .prepare("SELECT cache_key FROM path_embeddings")
            .unwrap()
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .collect::<std::result::Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(keys, vec!["live"]);
        let pages: u32 = connection
            .pragma_query_value(None, "max_page_count", |row| row.get(0))
            .unwrap();
        assert_eq!(pages, 32768);
    }

    #[test]
    fn retrieval_embeds_paths_only_and_reuses_and_invalidates_cache() {
        use std::{
            io::{Read, Write},
            net::TcpListener,
            sync::{Arc, Mutex},
            thread,
            time::Instant,
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::<serde_json::Value>::new()));
        let received = requests.clone();
        let server = thread::spawn(move || {
            for vectors in [
                vec![vec![1.0, 0.0]],
                vec![vec![1.0, 0.0], vec![0.0, 1.0]],
                vec![vec![1.0, 0.0]],
                vec![vec![1.0, 0.0]],
                vec![vec![0.0, 1.0]],
            ] {
                let start = Instant::now();
                let (mut stream, _) = loop {
                    match listener.accept() {
                        Ok(stream) => break stream,
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            assert!(
                                start.elapsed() < Duration::from_secs(10),
                                "Expected embedding HTTP request"
                            );
                            thread::sleep(Duration::from_millis(10));
                        }
                        Err(error) => panic!("{error}"),
                    }
                };
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut header = Vec::new();
                while !header.ends_with(b"\r\n\r\n") {
                    let mut byte = [0];
                    stream.read_exact(&mut byte).unwrap();
                    header.extend_from_slice(&byte);
                }
                let header = String::from_utf8_lossy(&header).to_lowercase();
                assert!(header.starts_with("post /api/embed "));
                let length = header
                    .lines()
                    .find_map(|line| {
                        line.strip_prefix("content-length:")
                            .map(|value| value.trim().parse::<usize>().unwrap())
                    })
                    .unwrap();
                let mut body = vec![0; length];
                stream.read_exact(&mut body).unwrap();
                received
                    .lock()
                    .unwrap()
                    .push(serde_json::from_slice(&body).unwrap());
                let response =
                    serde_json::json!({"model":"embedding-test","embeddings":vectors}).to_string();
                write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", response.len(), response).unwrap();
            }
        });
        let root = tempfile::tempdir().unwrap();
        let mut config = Config::default();
        config.ollama.base_url = url;
        config.ollama.embedding_model = "embedding-test".into();
        config.ollama.retries = 0;
        let metadata = Metadata {
            description: "Synthetic invoice".into(),
            ..Default::default()
        };
        let mut dirs = vec![
            Directory {
                id: "insurance".into(),
                path: r"C:\SyntheticArchive\Insurance".into(),
            },
            Directory {
                id: "vehicles".into(),
                path: r"C:\SyntheticArchive\Vehicles".into(),
            },
        ];
        assert_eq!(
            retrieve(&config, root.path(), &metadata, &dirs, 1).unwrap()[0].id,
            "insurance"
        );
        assert_eq!(
            retrieve(&config, root.path(), &metadata, &dirs, 1).unwrap()[0].id,
            "insurance"
        );
        dirs[1].path = r"C:\SyntheticArchive\Cars".into();
        retrieve(&config, root.path(), &metadata, &dirs, 1).unwrap();
        server.join().unwrap();
        let requests = requests.lock().unwrap();
        assert_eq!(requests.len(), 5);
        assert_eq!(
            requests[1]["input"],
            serde_json::json!([
                r"C:\SyntheticArchive\Insurance",
                r"C:\SyntheticArchive\Vehicles"
            ])
        );
        assert_eq!(
            requests[4]["input"],
            serde_json::json!([r"C:\SyntheticArchive\Cars"])
        );
        assert!(requests.iter().all(|request| request["truncate"] == false));
        let connection = Connection::open(root.path().join("embeddings.db")).unwrap();
        let count: i64 = connection
            .query_row("SELECT COUNT(*) FROM path_embeddings", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 2);
    }
}

//! Sparse file storage.

use crate::crypto::{
    CHACHA20_TAG_LEN, CHUNK_LEN, ENCRYPTED_CHUNK_LEN,
    nonce_from_counter,
};
use anyhow::{Context, Result, bail};
use blake3::Hash;
use chacha20poly1305::{ChaCha20Poly1305, aead::Aead};
use futures::future::BoxFuture;
use rusqlite::{Connection, OptionalExtension, params};
use std::{
    collections::HashMap,
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    fs::{File, OpenOptions},
    io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt},
    sync::Mutex as TokioMutex,
};
use uuid::Uuid;

pub type ChunkFetcher = Arc<
    dyn Fn(u64, u64) -> BoxFuture<'static, Result<Vec<u8>>>
        + Send
        + Sync,
>;

#[derive(Clone)]
pub struct SparseFileStorage {
    inner: Arc<InnerStorage>,
}

struct InnerStorage {
    root: PathBuf,
    database: Mutex<Connection>,
    gates: Mutex<HashMap<Hash, Arc<TokioMutex<()>>>>,
    pins: Mutex<HashMap<Hash, usize>>,
    max_bytes: u64,
}

struct SparseFile {
    controller: SparseFileStorage,
    hash: Hash,
    size: u64,
}

struct TempPath(PathBuf);

impl Drop for TempPath {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

impl SparseFileStorage {
    pub fn new(
        root: impl Into<PathBuf>,
        max_bytes: u64,
    ) -> Result<Self> {
        let root = root.into();
        let objects = root.join("objects");
        let _ = std::fs::create_dir_all(&objects);

        let connection = Connection::open(root.join("objects.db"))?;
        connection.busy_timeout(Duration::from_secs(5))?;
        connection.execute_batch(
            "
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;
            PRAGMA foreign_keys = ON;

            CREATE TABLE IF NOT EXISTS files (
                hash            BLOB            PRIMARY KEY CHECK (length(hash) = 32),
                size            INTEGER         NOT NULL CHECK (size >= 0),
                last_used       INTEGER         NOT NULL,
                verified        INTEGER         NOT NULL DEFAULT 0 CHECK (verified IN (0, 1))
            );

            CREATE TABLE IF NOT EXISTS chunks (
                file_hash       BLOB            NOT NULL REFERENCES files(hash) ON DELETE CASCADE,
                chunk_index     INTEGER         NOT NULL CHECK (chunk_index >= 0),
                length          INTEGER         NOT NULL CHECK (length > 0),
                last_used       INTEGER         NOT NULL,
                PRIMARY KEY (file_hash, chunk_index)
            );
            ",
        )?;

        let controller = Self {
            inner: Arc::new(InnerStorage {
                root,
                database: Mutex::new(connection),
                gates: Mutex::new(HashMap::new()),
                pins: Mutex::new(HashMap::new()),
                max_bytes,
            }),
        };
        controller.recover()?;
        Ok(controller)
    }

    pub async fn open(
        &self,
        hash: Hash,
        size: u64,
    ) -> Result<SparseFile> {
        i64::try_from(size).context("File too large.")?;

        let gate = self.gate(hash);
        let _guard = gate.lock().await;

        let path = self.path(hash);
        let recorded_size = self.file_size(hash)?;
        let valid = recorded_size == Some(size)
            && valid_file_size(&path, size).await;

        if !valid {
            self.remove_cache_entry(hash).await?;

            let file = OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(&path)
                .await?;
            file.set_len(size).await?;
            file.sync_all().await?;

            self.database().execute(
                "
                INSERT INTO files (hash, size, last_used, verified)
                VALUES (?1, ?2, ?3, 0)
                ",
                params![
                    hash.as_bytes().as_slice(),
                    size as i64,
                    now()
                ],
            )?;
        } else {
            self.touch_file(hash)?;
        }

        self.pin(hash);

        Ok(SparseFile {
            controller: self.clone(),
            hash,
            size,
        })
    }

    /// Import file into the storage.
    pub async fn import(
        &self,
        source: impl AsRef<Path>,
    ) -> Result<Hash> {
        let temporary = TempPath(
            self.objects_dir()
                .join(format!(".import-{}", Uuid::new_v4())),
        );

        let mut input = File::open(source).await?;
        let mut output = File::create(&temporary.0).await?;
        let mut hasher = blake3::Hasher::new();
        let mut size = 0u64;
        let mut buffer = vec![0u8; CHUNK_LEN as usize];

        loop {
            let read = input.read(&mut buffer).await?;
            if read == 0 {
                break;
            }

            hasher.update(&buffer[..read]);
            output.write_all(&buffer[..read]).await?;
            size = size
                .checked_add(read as u64)
                .context("File size overflow")?;
        }

        output.sync_all().await?;
        drop(output);

        i64::try_from(size).context("File is too large")?;
        let hash = hasher.finalize();
        let gate = self.gate(hash);
        let _guard = gate.lock().await;
        let path = self.path(hash);

        if self.file_size(hash)? == Some(size)
            && self.is_verified(hash)?
            && valid_file_size(&path, size).await
        {
            return Ok(hash);
        }

        self.remove_cache_entry(hash).await?;
        tokio::fs::rename(&temporary.0, &path).await?;

        let mut database = self.database();
        let transaction = database.transaction()?;
        transaction.execute(
            "
            INSERT INTO files
                (hash, size, last_used, verified)
            VALUES (?1, ?2, ?3, 1)
            ",
            params![hash.as_bytes().as_slice(), size as i64, now()],
        )?;

        let count = chunk_count(size);
        for index in 0..count {
            transaction.execute(
                "
                INSERT INTO chunks
                    (file_hash, chunk_index, length, last_used)
                VALUES (?1, ?2, ?3, ?4)
                ",
                params![
                    hash.as_bytes().as_slice(),
                    index as i64,
                    chunk_length(size, index) as i64,
                    now()
                ],
            )?;
        }
        transaction.commit()?;

        Ok(hash)
    }

    fn recover(&self) -> Result<()> {
        for (hash, size) in self.file_sizes()? {
            let path = self.path(hash);
            let valid = std::fs::metadata(&path)
                .map(|metadata| {
                    metadata.is_file() && metadata.len() == size
                })
                .unwrap_or(false);

            if !valid {
                remove_file_sync(&path)?;
                self.database().execute(
                    "DELETE FROM files WHERE hash = ?1",
                    [hash.as_bytes().as_slice()],
                )?;
            }
        }

        for entry in std::fs::read_dir(self.objects_dir())? {
            let entry = entry?;
            if entry
                .file_name()
                .to_string_lossy()
                .starts_with(".import-")
            {
                remove_file_sync(&entry.path())?;
            }
        }

        Ok(())
    }

    fn path(&self, hash: Hash) -> PathBuf {
        self.objects_dir().join(hash.to_string())
    }

    fn objects_dir(&self) -> PathBuf {
        self.inner.root.join("objects")
    }

    fn database(&self) -> MutexGuard<'_, Connection> {
        self.inner
            .database
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    fn gate(&self, hash: Hash) -> Arc<TokioMutex<()>> {
        self.inner
            .gates
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .entry(hash)
            .or_insert_with(|| Arc::new(TokioMutex::new(())))
            .clone()
    }

    fn pin(&self, hash: Hash) {
        let mut pins = self
            .inner
            .pins
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        *pins.entry(hash).or_insert(0) += 1;
    }

    fn unpin(&self, hash: Hash) {
        let mut pins = self
            .inner
            .pins
            .lock()
            .unwrap_or_else(|error| error.into_inner());

        if let Some(count) = pins.get_mut(&hash) {
            *count -= 1;
            if *count == 0 {
                pins.remove(&hash);
            }
        }
    }

    fn is_pinned(&self, hash: Hash) -> bool {
        self.inner
            .pins
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .contains_key(&hash)
    }

    fn file_size(&self, hash: Hash) -> Result<Option<u64>> {
        let size = self
            .database()
            .query_row(
                "SELECT size FROM files WHERE hash = ?1",
                [hash.as_bytes().as_slice()],
                |row| row.get::<_, i64>(0),
            )
            .optional()?;
        Ok(size.map(|size| size as u64))
    }

    fn file_sizes(&self) -> Result<Vec<(Hash, u64)>> {
        let database = self.database();
        let mut statement =
            database.prepare("SELECT hash, size FROM files")?;

        let rows = statement
            .query_map([], |row| {
                Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, i64>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        rows.into_iter()
            .map(|(hash, size)| Ok((decode_hash(hash)?, size as u64)))
            .collect()
    }

    fn has_chunk(&self, hash: Hash, index: u64) -> Result<bool> {
        let found = self
            .database()
            .query_row(
                "
                SELECT 1 FROM chunks
                WHERE file_hash = ?1 AND chunk_index = ?2
                ",
                params![hash.as_bytes().as_slice(), index as i64],
                |row| row.get::<_, i64>(0),
            )
            .optional()?;
        Ok(found.is_some())
    }

    fn is_verified(&self, hash: Hash) -> Result<bool> {
        let verified = self
            .database()
            .query_row(
                "SELECT verified FROM files WHERE hash = ?1",
                [hash.as_bytes().as_slice()],
                |row| row.get::<_, i64>(0),
            )
            .optional()?;
        Ok(verified == Some(1))
    }

    fn touch_file(&self, hash: Hash) -> Result<()> {
        self.database().execute(
            "UPDATE files SET last_used = ?2 WHERE hash = ?1",
            params![hash.as_bytes().as_slice(), now()],
        )?;
        Ok(())
    }

    fn touch_chunks(
        &self,
        hash: Hash,
        first: u64,
        end: u64,
    ) -> Result<()> {
        let mut database = self.database();
        let transaction = database.transaction()?;

        for index in first..end {
            transaction.execute(
                "
                UPDATE chunks SET last_used = ?3
                WHERE file_hash = ?1 AND chunk_index = ?2
                ",
                params![
                    hash.as_bytes().as_slice(),
                    index as i64,
                    now()
                ],
            )?;
        }

        transaction.execute(
            "UPDATE files SET last_used = ?2 WHERE hash = ?1",
            params![hash.as_bytes().as_slice(), now()],
        )?;
        transaction.commit()?;
        Ok(())
    }

    fn cached_bytes_for(&self, hash: Hash) -> Result<u64> {
        let bytes: Option<i64> = self.database().query_row(
            "SELECT SUM(length) FROM chunks WHERE file_hash = ?1",
            [hash.as_bytes().as_slice()],
            |row| row.get(0),
        )?;
        Ok(bytes.unwrap_or(0) as u64)
    }

    fn lru_candidates(&self) -> Result<Vec<Hash>> {
        let database = self.database();
        let mut statement = database.prepare(
            "SELECT hash FROM files ORDER BY last_used ASC",
        )?;

        let rows = statement
            .query_map([], |row| row.get::<_, Vec<u8>>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        rows.into_iter().map(decode_hash).collect()
    }

    async fn remove_cache_entry(&self, hash: Hash) -> Result<()> {
        remove_file(&self.path(hash)).await?;
        self.database().execute(
            "DELETE FROM files WHERE hash = ?1",
            [hash.as_bytes().as_slice()],
        )?;
        Ok(())
    }

    pub fn cached_bytes(&self) -> Result<u64> {
        let bytes: Option<i64> = self.database().query_row(
            "SELECT SUM(length) FROM chunks",
            [],
            |row| row.get(0),
        )?;
        Ok(bytes.unwrap_or(0) as u64)
    }

    pub async fn evict(&self) -> Result<u64> {
        self.evict_to(self.inner.max_bytes).await
    }

    pub async fn evict_to(&self, limit: u64) -> Result<u64> {
        let mut total = self.cached_bytes()?;
        let initial = total;

        if total <= limit {
            return Ok(0);
        }

        for hash in self.lru_candidates()? {
            if total <= limit {
                break;
            }
            if self.is_pinned(hash) {
                continue;
            }

            let gate = self.gate(hash);
            let _guard = gate.lock().await;

            if self.is_pinned(hash) {
                continue;
            }

            let bytes = self.cached_bytes_for(hash)?;
            if bytes == 0 {
                continue;
            }

            self.remove_cache_entry(hash).await?;
            total = total.saturating_sub(bytes);
        }

        Ok(initial.saturating_sub(total))
    }
}

impl SparseFile {
    pub fn hash(&self) -> Hash {
        self.hash
    }

    pub fn size(&self) -> u64 {
        self.size
    }

    pub async fn read_at(
        &self,
        offset: u64,
        output: &mut [u8],
        cipher: &ChaCha20Poly1305,
        fetch: &ChunkFetcher,
    ) -> Result<usize> {
        if output.is_empty() || offset >= self.size {
            return Ok(0);
        }

        let wanted = output.len().min((self.size - offset) as usize);
        let first = offset / CHUNK_LEN;
        let last = (offset + wanted as u64 - 1) / CHUNK_LEN;

        self.ensure_chunks(first, last + 1, cipher, fetch).await?;

        let mut file =
            File::open(self.controller.path(self.hash)).await?;
        file.seek(std::io::SeekFrom::Start(offset)).await?;
        file.read_exact(&mut output[..wanted]).await?;

        self.controller.touch_chunks(self.hash, first, last + 1)?;

        Ok(wanted)
    }

    pub async fn materialize(
        &self,
        cipher: &ChaCha20Poly1305,
        fetch: &ChunkFetcher,
    ) -> Result<PathBuf> {
        self.ensure_chunks(0, chunk_count(self.size), cipher, fetch)
            .await?;
        self.verify().await?;

        Ok(self.controller.path(self.hash))
    }

    async fn ensure_chunks(
        &self,
        first: u64,
        end: u64,
        cipher: &ChaCha20Poly1305,
        fetch: &ChunkFetcher,
    ) -> Result<()> {
        let gate = self.controller.gate(self.hash);
        let _guard = gate.lock().await;

        for index in first..end {
            if self.controller.has_chunk(self.hash, index)? {
                continue;
            }

            let plain_length = chunk_length(self.size, index);
            let encrypted_offset = index * ENCRYPTED_CHUNK_LEN as u64;
            let encrypted_length =
                plain_length + CHACHA20_TAG_LEN as u64;

            let encrypted =
                fetch(encrypted_offset, encrypted_length).await?;

            if encrypted.len() as u64 != encrypted_length {
                bail!(
                    "Chunk {index}: expected {encrypted_length} encrypted bytes, got {}",
                    encrypted.len()
                );
            }

            let plain = cipher
                .decrypt(
                    &nonce_from_counter(index),
                    encrypted.as_slice(),
                )
                .map_err(|_| {
                    anyhow::anyhow!("Failed to decrypt chunk {index}")
                })?;

            if plain.len() as u64 != plain_length {
                bail!(
                    "Chunk {index}: expected {plain_length} plaintext bytes, got {}",
                    plain.len()
                );
            }

            let path = self.controller.path(self.hash);
            let mut file =
                OpenOptions::new().write(true).open(path).await?;
            file.seek(std::io::SeekFrom::Start(index * CHUNK_LEN))
                .await?;
            file.write_all(&plain).await?;
            file.sync_data().await?;

            let mut database = self.controller.database();
            let transaction = database.transaction()?;
            transaction.execute(
                "
                INSERT OR REPLACE INTO chunks
                    (file_hash, chunk_index, length, last_used)
                VALUES (?1, ?2, ?3, ?4)
                ",
                params![
                    self.hash.as_bytes().as_slice(),
                    index as i64,
                    plain_length as i64,
                    now()
                ],
            )?;
            transaction.execute(
                "
                UPDATE files SET last_used = ?2
                WHERE hash = ?1
                ",
                params![self.hash.as_bytes().as_slice(), now()],
            )?;
            transaction.commit()?;
        }

        Ok(())
    }

    async fn verify(&self) -> Result<()> {
        if self.controller.is_verified(self.hash)? {
            return Ok(());
        }

        let gate = self.controller.gate(self.hash);
        let _guard = gate.lock().await;

        if self.controller.is_verified(self.hash)? {
            return Ok(());
        }

        let mut file =
            File::open(self.controller.path(self.hash)).await?;
        let mut hasher = blake3::Hasher::new();
        let mut buffer = vec![0u8; CHUNK_LEN as usize];

        loop {
            let read = file.read(&mut buffer).await?;
            if read == 0 {
                break;
            }
            hasher.update(&buffer[..read]);
        }

        let actual = hasher.finalize();
        if actual != self.hash {
            self.controller.remove_cache_entry(self.hash).await?;
            bail!(
                "Content hash mismatch: expected {}, got {actual}",
                self.hash
            );
        }

        self.controller.database().execute(
            "
            UPDATE files
            SET verified = 1, last_used = ?2
            WHERE hash = ?1
            ",
            params![self.hash.as_bytes().as_slice(), now()],
        )?;

        Ok(())
    }
}

impl Drop for SparseFile {
    fn drop(&mut self) {
        self.controller.unpin(self.hash);
    }
}

fn chunk_count(size: u64) -> u64 {
    size.div_ceil(CHUNK_LEN)
}

fn chunk_length(size: u64, index: u64) -> u64 {
    let offset = index * CHUNK_LEN;
    (size - offset).min(CHUNK_LEN)
}

fn decode_hash(bytes: Vec<u8>) -> Result<Hash> {
    let bytes: [u8; 32] = bytes
        .try_into()
        .map_err(|_| anyhow::anyhow!("Invalid cached hash"))?;
    Ok(Hash::from_bytes(bytes))
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

async fn valid_file_size(path: &Path, size: u64) -> bool {
    tokio::fs::metadata(path)
        .await
        .map(|metadata| metadata.is_file() && metadata.len() == size)
        .unwrap_or(false)
}

async fn remove_file(path: &Path) -> Result<()> {
    match tokio::fs::remove_file(path).await {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn remove_file_sync(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn eviction_skips_pinned_files() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let storage = SparseFileStorage::new(directory.path(), 0)?;
        let source = directory.path().join("source");

        tokio::fs::write(&source, b"first").await?;
        let first = storage.import(&source).await?;
        tokio::fs::write(&source, b"second").await?;
        let second = storage.import(&source).await?;

        storage.database().execute(
            "UPDATE files SET last_used = ?2 WHERE hash = ?1",
            params![first.as_bytes().as_slice(), 1],
        )?;
        storage.database().execute(
            "UPDATE files SET last_used = ?2 WHERE hash = ?1",
            params![second.as_bytes().as_slice(), 2],
        )?;

        let open_file = storage.open(second, 6).await?;
        assert_eq!(storage.cached_bytes()?, 11);
        assert_eq!(storage.evict().await?, 5);
        assert!(!storage.path(first).exists());
        assert!(storage.path(second).exists());
        assert_eq!(storage.cached_bytes()?, 6);

        drop(open_file);
        assert_eq!(storage.evict_to(0).await?, 6);
        assert!(!storage.path(second).exists());
        assert_eq!(storage.cached_bytes()?, 0);

        Ok(())
    }
}

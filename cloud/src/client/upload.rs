use crate::{
    api::uploads::{
        CompleteUploadKind, CompleteUploadRequest,
        CompletedUploadResponse, PresignPartRequest,
        StartUploadRequest, UploadAs, UploadInfo, part_size,
    },
    client::{
        CloudClient,
        NameConflictBehaviour::{NewVersion, Rename},
    },
    crypto::{
        CHUNK_LEN, Key, PlainKey, encrypted_length,
        nonce_from_counter,
    },
    database::DbPath,
    filename::{FileName, PlainText},
    filesnapshot::FileSnapshot,
};
use anyhow::{Context, bail};
use blake3::Hash;
use bytes::Bytes;
use chacha20poly1305::{ChaCha20Poly1305, aead::Aead};
use http::{StatusCode, header::CONTENT_LENGTH};
use reqwest::Body;
use std::{
    fs::Metadata,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, UNIX_EPOCH},
};
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tracing::{debug, error, info};
use uuid::Uuid;

pub const TRANSFER_WORKERS: usize = 5;

#[derive(Debug, Clone)]
pub(crate) struct Transfer {
    pub id: Uuid,
    pub filename: FileName<PlainText>,
    pub key: Key<PlainKey>,
    pub parent_id: Uuid,
    pub node_id: Option<Uuid>,
    pub version_id: Option<Uuid>,
    pub upload_id: Option<String>,
    pub path: DbPath,
    pub size: i64,
    pub part_size: i64,
    pub mtime: i64,
    pub as_new_version: bool,
}

impl Transfer {
    pub fn upload_kind(&self) -> UploadKind {
        let len = self.size as u64;
        if len.div_ceil(part_size(len)).max(1) == 1 {
            UploadKind::SinglePart
        } else {
            UploadKind::Multipart
        }
    }
}

impl Transfer {
    pub fn total_parts(&self) -> u32 {
        ((self.size + self.part_size - 1) / self.part_size) as u32
    }

    pub fn part_spec(&self, nth: u32) -> PartSpec {
        let offset = (nth as i64 - 1) * self.part_size;
        PartSpec {
            nth,
            offset: offset as u64,
        }
    }
}

#[derive(Debug)]
pub enum UploadKind {
    Multipart,
    SinglePart,
}

#[derive(Debug)]
pub struct PartSpec {
    pub nth: u32,
    pub offset: u64,
}

#[derive(Debug)]
pub struct DonePart {
    pub nth: u32,
    pub etag: String,
}

#[derive(Debug, thiserror::Error)]
pub enum UploadError {
    #[error("Internal Nectan failure.")]
    NectanError,
    #[error("Network failed.")]
    NetworkError,
    // Unrecoverable errors.
    #[error("Network failed.")]
    InsufficientStorage,
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("Not enough storage.")]
    StorageError,
    #[error("File changed during uploading.")]
    FileChanged,
}

impl CloudClient {
    /// Shedule file upload.
    pub async fn shedule_upload(
        &self,
        parent_id: Uuid,
        path: impl AsRef<Path>,
    ) -> anyhow::Result<()> {
        let mut filename = FileName::<PlainText>::from_path(&path)?;

        let node_id = self
            .ensure_unique_name(parent_id, &mut filename)
            .await
            .context("Failed to ensure unique name.")?;

        self.database
            .new_transfer(
                filename,
                parent_id,
                path.as_ref().to_path_buf(),
                node_id,
            )
            .await?;
        self.upload_notify.notify_waiters();
        info!("Sheduled upload.");
        Ok(())
    }

    pub async fn run_upload_worker(self: Arc<Self>) {
        loop {
            // Wait for work nudge signal.
            self.upload_notify.notified().await;

            // Get unfinished tranfser.
            if let Some(transfer) =
                self.database.get_unfinished().await
            {
                let client = self.clone();
                tokio::spawn(async move {
                    // Todoo  this shit has to have normal errors
                    let result = client.upload(transfer).await;
                });
            }
        }
    }
    async fn start_upload(
        &self,
        transfer: &mut Transfer,
    ) -> Result<UploadInfo, UploadError> {
        let mb = transfer.size as f32 / (1000.0 * 1000.0);
        debug!(
            "Starting uploading {} [{} MB]",
            transfer.filename, mb
        );

        // Multipart uploads may be already initialized.
        if let Some(node_id) = transfer.node_id
            && let Some(upload_id) = transfer.upload_id.clone()
            && let Some(version_id) = transfer.version_id
        {
            debug!("Tranfser is already initialized.");
            return Ok(UploadInfo::Multipart {
                version_id,
                node_id,
                upload_id,
            });
        }

        // Single part uploads don't survive crash anyways so they require restarting upload.
        let r = StartUploadRequest {
            content_length: transfer.size as u64,
            parent_id: transfer.parent_id,
            node_id: transfer.node_id,
        };

        let s = |s: Option<StatusCode>| match s {
            Some(StatusCode::INSUFFICIENT_STORAGE) => {
                error!("Upload failed. Insufficient storage.");
                UploadError::InsufficientStorage
            }
            other => {
                error!("Upload failed. {other:#?}.");
                UploadError::NetworkError
            }
        };

        let r = self
            .post_with_status::<_, UploadInfo, _>(
                "nodes/upload",
                &r,
                s,
            )
            .await?;

        let upload_id = match &r {
            UploadInfo::SinglePart { .. } => None,
            UploadInfo::Multipart { upload_id, .. } => {
                Some(upload_id.clone())
            }
        };

        debug!("Upload info {r:#?}.");

        self.database
            .set_upload_destination(
                transfer.id,
                r.node_id(),
                r.version_id(),
                upload_id.clone(),
            )
            .await
            .map_err(|e| {
                error!("Failed to persist upload destination: {e}");
                UploadError::NectanError
            })?;

        transfer.node_id = Some(r.node_id());
        transfer.version_id = Some(r.version_id());
        transfer.upload_id = upload_id;

        info!("Upload destination updated.");

        Ok(r)
    }

    /// Version id must be known before uploading.
    async fn upload(
        self: Arc<Self>,
        mut transfer: Transfer,
    ) -> anyhow::Result<()> {
        let _permit = self.upload_sem.acquire().await.unwrap();

        let info = self.start_upload(&mut transfer).await?;

        let node_id = info.node_id();
        let version_id = info.version_id();
        let node_key = &transfer.key;

        let completed = match info {
            UploadInfo::SinglePart {
                url,
                node_id,
                version_id,
            } => {
                let file =
                    tokio::fs::File::open(&transfer.path).await?;
                let snapshot = FileSnapshot::take(&file).await?;

                let version_cipher = self.get_version_cipher(
                    &node_key, node_id, version_id,
                );

                let stream = encrypted_stream(
                    file,
                    snapshot.size(),
                    version_cipher,
                    self.on_progress(),
                    0,
                );

                let enc_len = encrypted_length(snapshot.size());
                let r = self
                    .client
                    .put(url)
                    .header(CONTENT_LENGTH, enc_len)
                    .body(Body::wrap_stream(stream))
                    .send()
                    .await?
                    .error_for_status()?;

                snapshot.ensure_unchanged(&transfer.path).await?;
                info!("Upload response {r:#?}");

                CompleteUploadKind::SinglePart
            }
            UploadInfo::Multipart {
                upload_id,
                node_id,
                version_id,
            } => {
                let transfer = Arc::new(transfer.clone());

                while let Some(spec) =
                    self.database.next_missing_part(&transfer).await?
                {
                    info!("Uploading part. [{spec:?}]");
                    let _permit = self
                        .upload_sem
                        .clone()
                        .acquire_owned()
                        .await
                        .unwrap();

                    let s = self.clone();
                    let transfer = transfer.clone();

                    // tokio::spawn(async move {
                    if let Err(e) =
                        s.as_ref().upload_part(transfer, spec).await
                    {
                        error!("Failed to upload part. {e:#?}.");
                        bail!("Failed ")
                        // math on error and decide what to do..
                    }
                    // });
                }

                let etags = self
                    .database
                    .etags(&transfer)
                    .await?
                    .try_into()
                    .unwrap();

                CompleteUploadKind::Multipart {
                    upload_id: upload_id.into(),
                    etags,
                }
            }
        };

        let upload_as = if transfer.as_new_version {
            UploadAs::NewVersion
        } else {
            let parent_key = self.get_key(transfer.parent_id).await?;
            let parent_cipher = parent_key.cipher();
            let sealed_key = node_key.seal(node_id, &parent_cipher);
            let sealed_name =
                transfer.filename.seal(node_id, &node_key.cipher());
            let name_hash_key = blake3::derive_key(
                "name-hash",
                parent_key.as_bytes(),
            );
            let name_hash_key =
                Key::<PlainKey>::from_bytes(&name_hash_key).unwrap();
            let name_hash =
                transfer.filename.hash(name_hash_key.as_bytes());

            UploadAs::NewNode {
                parent_id: transfer.parent_id,
                name_hash,
                sealed_key,
                sealed_name,
            }
        };

        let r: CompletedUploadResponse = self
            .post(
                "nodes/upload/complete",
                &CompleteUploadRequest {
                    version_id,
                    node_id,
                    upload_as,
                    kind: completed,
                },
            )
            .await?;

        info!("Uploading complete.");

        Ok(())
    }

    async fn upload_part(
        &self,
        transfer: Arc<Transfer>,
        part_spec: PartSpec,
    ) -> anyhow::Result<()> {
        let r = PresignPartRequest {
            node: transfer
                .node_id
                .context("Upload node ID must be set.")?,
            upload_id: transfer
                .upload_id
                .clone()
                .context("Multipart upload ID must be set.")?,
            version_id: transfer
                .version_id
                .context("Upload version ID must be set.")?,
            part_number: part_spec.nth,
        };
        let upload_url = self
            .presign_part(r)
            .await
            .context("Failed to presign part.")?;
        debug!("Part upload url {upload_url}");

        let mut file = tokio::fs::OpenOptions::new()
            .write(false)
            .read(true)
            .create(false)
            .open(&transfer.path)
            .await?;

        let meta = file.metadata().await?;
        let snapshot = FileSnapshot::new(&meta)?;

        let offset = part_spec.offset;
        file.seek(std::io::SeekFrom::Start(offset)).await?;

        let part_len =
            (transfer.part_size as u64).min(snapshot.size() - offset);
        let encrypted_part_len = encrypted_length(part_len);

        let node_key = &transfer.key;
        let version_cipher = self.get_version_cipher(
            node_key,
            transfer.node_id.unwrap(),
            transfer.version_id.unwrap(),
        );

        let stream = encrypted_stream(
            file,
            part_len,
            version_cipher,
            self.on_progress(),
            offset / CHUNK_LEN,
        );

        let r = self
            .client
            .put(upload_url)
            .timeout(Duration::from_hours(8))
            .header(CONTENT_LENGTH, encrypted_part_len)
            .body(Body::wrap_stream(stream))
            .send()
            .await?
            .error_for_status()?;

        snapshot.ensure_unchanged(&transfer.path).await?;

        let etag = r
            .headers()
            .get(reqwest::header::ETAG)
            .context("Missing etag.")?
            .to_str()
            .unwrap()
            .to_owned();

        self.database
            .ack_part(transfer.id, part_spec.nth, etag)
            .await?;
        info!("Acked part.");

        Ok(())
    }

    pub fn on_progress(&self) -> Arc<dyn Fn(u64, u64) + Send + Sync> {
        Arc::new(|sent, remaining| {
            let mib = 1024.0 * 1024.0;
            println!(
                "Sent {:.2}. Remaining {:.2}",
                sent as f32 / mib,
                remaining as f32 / mib
            );
        })
    }

    /// Returns upload url.
    async fn presign_part(
        &self,
        r: PresignPartRequest,
    ) -> anyhow::Result<String> {
        self.post("nodes/multipart/part", &r).await
    }

    async fn ensure_unique_name(
        &self,
        parent_id: Uuid,
        filename: &mut FileName<PlainText>,
    ) -> anyhow::Result<Option<Uuid>> {
        let parent_key = self.get_key(parent_id).await?;
        let name_hash_key =
            blake3::derive_key("name-hash", parent_key.as_bytes());
        let name_hash_key =
            Key::<PlainKey>::from_bytes(&name_hash_key).unwrap();
        let name_hash = filename.hash(name_hash_key.as_bytes());

        let node_id = if let Some(node) = self
            .database
            .check_if_taken(parent_id, name_hash)
            .await
            .context("Failed to ensure name uniquness.")?
        {
            match self.config().name_conflict_behaviour {
                NewVersion => {
                    // File will be uploaded as a new version of already existing node.
                    debug!(
                        "{filename} will be uploaded as new version."
                    );
                    Some(node.id)
                }
                Rename => {
                    // File will be renamed to <filename> (x).<ext>
                    let unique_name = filename
                        .unique(&name_hash_key, |h| async move {
                            let is_unique = self
                                .database
                                .check_if_taken(parent_id, h)
                                .await?
                                .is_some();
                            Ok::<_, anyhow::Error>(is_unique)
                        })
                        .await?;
                    debug!("{filename} renamed to {unique_name}.");
                    *filename = unique_name;
                    None
                }
            }
        } else {
            // Name is not colliding with anything.
            // So there is no new version.
            debug!("{filename} will be uploaded as new node.");
            None
        };
        Ok(node_id)
    }
}

fn encrypted_stream<R>(
    file: R,
    size: u64,
    cipher: ChaCha20Poly1305,
    on_progress: Arc<dyn Fn(u64, u64) + Send + Sync>,
    counter: u64,
) -> impl futures::Stream<Item = std::io::Result<bytes::Bytes>>
+ Send
+ 'static
where
    R: tokio::io::AsyncRead + Unpin + Send + 'static,
{
    futures::stream::try_unfold(
        (file, size, counter, 0u64),
        move |(mut reader, remaining, counter, mut sent)| {
            let on_progress = on_progress.clone();
            let cipher = cipher.clone();

            async move {
                if remaining == 0 {
                    return Ok::<_, std::io::Error>(None);
                }

                let n = remaining.min(CHUNK_LEN as u64);
                let mut buf = vec![0u8; n as usize];
                reader.read_exact(&mut buf).await?;

                let ct = cipher
                    .encrypt(
                        &nonce_from_counter(counter),
                        buf.as_slice(),
                    )
                    .unwrap();

                sent += ct.len() as u64;
                on_progress(sent, remaining);

                let left = remaining - n;

                Ok(Some((
                    Bytes::from(ct),
                    (reader, left, counter + 1, sent),
                )))
            }
        },
    )
}

async fn safe_file_hash(
    path: impl Into<PathBuf>,
) -> std::io::Result<Hash> {
    let path = path.into();
    tokio::task::spawn_blocking(move || {
        let hasher = loop {
            let file = std::fs::File::open(&path)?;

            let meta = file.metadata()?;
            let mtime = meta.mtime();
            let size = meta.len();

            let mut hasher = blake3::Hasher::new();
            hasher.update_reader(&file)?;

            let meta2 = file.metadata()?;
            let mtime2 = meta2.mtime();
            let size2 = meta2.len();

            if mtime2 == mtime && size2 == size {
                break hasher;
            } else {
                error!("File changed during hashing. Trying again.");
            }
        };
        Ok::<blake3::Hash, std::io::Error>(hasher.finalize())
    })
    .await
    .unwrap()
}

pub fn unique_path(dir: &Path, name: impl AsRef<Path>) -> PathBuf {
    let name = name.as_ref();
    let candidate = dir.join(name);
    if !candidate.exists() {
        return candidate;
    }
    let p = Path::new(name);
    let stem = p
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("file");
    let ext = p.extension().and_then(|e| e.to_str());
    let mut n: usize = 1;
    loop {
        let file_name = match ext {
            Some(ext) if !ext.is_empty() => {
                format!("{stem} ({n}).{ext}")
            }
            _ => format!("{stem} ({n})"),
        };
        let candidate = dir.join(file_name);
        if !candidate.exists() {
            return candidate;
        }
        n += 1;
    }
}

/// TODO
pub fn temp_path() -> PathBuf {
    PathBuf::from("/home/karol/Documents/Nectan/storage")
        .join(Uuid::new_v4().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::TryStreamExt;

    #[tokio::test]
    async fn encrypted_stream_test() {
        let plain = vec![0x5a; (CHUNK_LEN * 3 + 123) as usize];
        let offset = CHUNK_LEN;
        let part_len = CHUNK_LEN + 123;
        let mut reader = std::io::Cursor::new(plain.clone());
        reader.set_position(offset);

        let cipher = Key::<PlainKey>::generate().cipher();
        let stream = encrypted_stream(
            reader,
            part_len,
            cipher.clone(),
            Arc::new(|_, _| {}),
            offset / CHUNK_LEN,
        );
        let chunks =
            stream.try_collect::<Vec<Bytes>>().await.unwrap();

        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0].len() as u64, CHUNK_LEN + 16);
        assert_eq!(chunks[1].len(), 123 + 16);
        assert_eq!(
            chunks
                .iter()
                .map(|chunk| chunk.len() as u64)
                .sum::<u64>(),
            encrypted_length(part_len)
        );

        let first = cipher
            .decrypt(&nonce_from_counter(1), chunks[0].as_ref())
            .unwrap();
        let second = cipher
            .decrypt(&nonce_from_counter(2), chunks[1].as_ref())
            .unwrap();
        assert_eq!(
            first.as_slice(),
            &plain[offset as usize..(offset + CHUNK_LEN) as usize]
        );
        assert_eq!(
            second.as_slice(),
            &plain[(offset + CHUNK_LEN) as usize
                ..(offset + part_len) as usize]
        );
    }
}

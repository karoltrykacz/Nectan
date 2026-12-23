use crate::{
    api::{
        Node, NodeType,
        uploads::{
            CompleteUploadKind, CompleteUploadRequest,
            DownloadRequest, DownloadResponse, PresignPartRequest,
            StartUploadRequest, StartUploadResponse, UploadAs,
            part_size,
        },
        versions::NodeVersion,
    },
    client::{
        CloudClient,
        NameConflictBehaviour::{NewVersion, Rename},
    },
    crypto::{
        CHACHA20_TAG_LEN, ENCRYPTED_CHUNK_LEN, Key, PlainKey,
        decrypted_length, nonce_from_counter,
    },
    database::DbPath,
    filename::{FileName, PlainText},
};
use anyhow::Context;
use blake3::{CHUNK_LEN, Hash};
use bytes::Bytes;
use chacha20poly1305::{ChaCha20Poly1305, aead::Aead};
use futures::{StreamExt, stream::TryUnfold};
use http::header::CONTENT_LENGTH;
use reqwest::Body;
use std::{
    fs::Metadata,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::Arc,
    time::UNIX_EPOCH,
};
use tokio::{
    fs::File,
    io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt},
    sync::oneshot::Sender,
};
use tracing::{error, info};
use uuid::Uuid;

pub const TRANSFER_WORKERS: usize = 5;

#[derive(Debug, Clone)]
pub struct Transfer {
    pub id: Uuid,
    pub filename: FileName<PlainText>,
    pub key: Key<PlainKey>,
    pub parent_id: Uuid,
    /// If `Some`, node will be uploaded as new version.
    pub node_id: Option<Uuid>,
    pub path: DbPath,
    pub size: i64,
    pub part_size: i64,
    pub mtime: i64,
    pub upload_id: Option<String>,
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

#[derive(Debug, thiserror::Error)]
pub enum UploadError {
    #[error("Internal Nectan failure.")]
    NectanError,
    #[error("Network failed.")]
    NetworkError,
    // Unrecoverable errors.
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("Not enough storage.")]
    StorageError,
    #[error("File changed during uploading.")]
    FileChanged,
}

impl CloudClient {
    /// Shedules new file upload.
    /// File will be uploaded as soon as there will be any worker to "pick it up".
    pub async fn shedule_file_upload(
        &self,
        parent_id: Uuid,
        path: impl AsRef<Path>,
    ) -> anyhow::Result<()> {
        let key = Key::<PlainKey>::generate();
        let mut filename = FileName::<PlainText>::from_path(&path)?;

        let node_id = self
            .ensure_unique_name(parent_id, &mut filename, &key)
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

    async fn upload(
        self: Arc<Self>,
        transfer: Transfer,
    ) -> anyhow::Result<()> {
        let parent_id = Uuid::new_v4();

        let r = match transfer.upload_id.clone() {
            // Multipart uploads could be already started.
            Some(upload_id) => StartUploadResponse::Multipart {
                node_id: transfer
                    .node_id
                    .expect("Started upload did not had node id."),
                upload_id,
            },
            _ => {
                // Start upload.
                let r = StartUploadRequest {
                    content_length: transfer.size as u64,
                    parent_id,
                    node_id: transfer.node_id,
                };
                self.post::<_, StartUploadResponse>(
                    "nodes/upload",
                    &r,
                )
                .await?
            }
        };

        // Server side assigned node_id.
        let node_id = match *&r {
            StartUploadResponse::SinglePart { node_id, .. } => {
                node_id
            }
            StartUploadResponse::Multipart { node_id, .. } => node_id,
        };

        self.database.set_node_id(transfer.id, node_id).await?;

        let on_progress = Arc::new(|sent, total| {
            println!("Progress updated.");
        });

        let _permit = self.upload_sem.acquire().await.unwrap();

        let key = &transfer.key;
        let cipher = key.cipher();
        let parent_cipher = self.get_cipher(parent_id).await?;

        let (tx, rx) = tokio::sync::oneshot::channel();

        let sealed_key = key.seal(node_id, &parent_cipher);
        let sealed_name = transfer.filename.seal(node_id, &cipher);
        let name_hash = transfer.filename.hash(key.as_bytes());

        let completed = match &r {
            StartUploadResponse::SinglePart { url, node_id } => {
                let file =
                    tokio::fs::File::open(&transfer.path).await?;
                let snapshot = FileSnapshot::take(&file).await?;

                let chunks = snapshot.size.div_ceil(CHUNK_LEN as u64);
                let enc_len =
                    snapshot.size + chunks * CHACHA20_TAG_LEN as u64;

                let stream = encrypted_stream(
                    file,
                    snapshot.size,
                    tx,
                    cipher,
                    on_progress.clone(),
                    snapshot,
                );

                let r = self
                    .client
                    .post(url)
                    .header(CONTENT_LENGTH, enc_len)
                    .body(Body::wrap_stream(stream))
                    .send()
                    .await?
                    .error_for_status()?;

                info!("Upload file response\n{r:#?}");

                let hash = rx.await?;

                // let bytes = r.bytes().await?;
                // let node = postcard::from_bytes::<Node>(&bytes)?;

                CompleteUploadKind::SinglePart { hash }
            }
            StartUploadResponse::Multipart {
                upload_id,
                node_id: _,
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

                    tokio::spawn(async move {
                        if let Err(e) = s
                            .as_ref()
                            .upload_part(transfer, spec)
                            .await
                        {
                            error!("Failed to update part {e}.");
                            // math on error and decide what to do..
                        }
                    });
                }

                let etags = self
                    .database
                    .etags(&transfer)
                    .await?
                    .try_into()
                    .unwrap();

                CompleteUploadKind::Multipart {
                    hash: blake3::hash(b"cipka"),
                    upload_id: upload_id.into(),
                    etags,
                }
            }
        };

        // So basically two options...
        // New version:{
        // Create new version row and bump epoch on node...
        // What if there was new version??? -> NOTHING!!!
        //
        // }

        // Rename action -> new node:{
        // Server needs to know
        //  previously issued node_id,
        //  parent_id,
        //  sealed key and name,
        //  size,
        //  name_hash
        // }

        let upload_as = if transfer.as_new_version {
            UploadAs::NewVersion {
                size: transfer.size,
            }
        } else {
            UploadAs::NewNode {
                size: transfer.size,
                parent_id: transfer.parent_id,
                name_hash,
                sealed_key,
                sealed_name,
            }
        };

        self.post(
            "nodes/upload/complete",
            &CompleteUploadRequest {
                node_id,
                upload_as,
                kind: completed,
            },
        )
        .await
    }

    async fn upload_part(
        &self,
        transfer: Arc<Transfer>,
        part_spec: PartSpec,
    ) -> anyhow::Result<()> {
        assert!(transfer.upload_id.is_some());
        let r = PresignPartRequest {
            upload_id: transfer
                .upload_id
                .as_ref()
                .unwrap()
                .to_string(),
            part_number: part_spec.nth,
            node: transfer
                .node_id
                .expect("Expected transfer node id to be Some."),
        };
        let upload_url = self.presign_part(r).await?;

        let mut file = tokio::fs::OpenOptions::new()
            .write(false)
            .read(true)
            .create(false)
            .open(&transfer.path)
            .await?;

        let meta = file.metadata().await?;
        let snapshot = FileSnapshot::new(&meta)?;

        file.seek(std::io::SeekFrom::Start(part_spec.offset))
            .await?;

        let on_progress = self.on_progress();
        let (tx, _rx) = tokio::sync::oneshot::channel();

        let stream = encrypted_stream(
            file,
            snapshot.size,
            tx,
            transfer.key.cipher(),
            on_progress,
            snapshot,
        );

        let r = self
            .client
            .post(upload_url)
            .header(CONTENT_LENGTH, transfer.part_size)
            .body(Body::wrap_stream(stream))
            .send()
            .await?
            .error_for_status()?;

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

        Ok(())
    }

    pub async fn read(
        &self,
        node: Uuid,
        version: Option<NodeVersion>,
        offset: u64,
        size: u64,
    ) -> anyhow::Result<()> {
        // Check if we have download url for this in cache.

        // let url =

        // self.client
        //     .get()
        //     .header("Range", "bytes=0-1023")
        //     .send()
        //     .await?;
        Ok(())
    }

    fn on_progress(&self) -> Arc<dyn Fn(u64, u64) + Send + Sync> {
        Arc::new(|sent, remaining| {
            let mib = 1024.0 * 1024.0 * 1024.0;
            println!(
                "Sent {}. Remaining {}",
                sent as f32 / mib,
                remaining as f32 / mib
            );
        })
    }

    async fn download(
        &self,
        node: Node,
        version_id: Option<Uuid>,
    ) -> anyhow::Result<()> {
        let r: DownloadResponse = self
            .post(
                "nodes/download",
                &DownloadRequest {
                    node: node.id,
                    version_id,
                },
            )
            .await?;
        self.cached_urls.add(node.id, &r.url, r.link_ttl);
        let _ = self.database.insert_node(&r.node).await;
        let url = r.url;
        let version = r.version;

        let on_progress = self.on_progress();
        let cipher = self.get_cipher(node.id).await?;

        let out_path = temp_path();
        let mut file = tokio::fs::File::create(&out_path).await?;

        let resp =
            self.client.get(url).send().await?.error_for_status()?;

        let total = resp.content_length().unwrap_or(0);

        let mut stream = resp.bytes_stream();
        let mut buf: Vec<u8> =
            Vec::with_capacity(CHUNK_LEN as usize + CHACHA20_TAG_LEN);
        let mut counter = 0u64;
        let mut written = 0u64;

        let result: anyhow::Result<()> = async {
            while let Some(bytes) = stream.next().await {
                buf.extend_from_slice(&bytes?);

                while buf.len() >= ENCRYPTED_CHUNK_LEN {
                    let ct: Vec<u8> =
                        buf.drain(..ENCRYPTED_CHUNK_LEN).collect();
                    let pt = cipher
                        .decrypt(
                            &nonce_from_counter(counter),
                            ct.as_slice(),
                        )
                        .context("Failed to decrypt chunk.")?;

                    file.write_all(&pt).await?;

                    counter += 1;
                    written += pt.len() as u64;
                    on_progress(written, total);
                }
            }

            // Final, partially filled, chunk.
            if !buf.is_empty() {
                let pt = cipher
                    .decrypt(
                        &nonce_from_counter(counter),
                        buf.as_slice(),
                    )
                    .context("Failed to decrypt last chunk")?;

                file.write_all(&pt).await?;
                written += pt.len() as u64;
                on_progress(written, total);
            }

            file.flush().await?;
            file.sync_all().await?;

            Ok(())
        }
        .await;

        // Unseal filename.
        let name = node.sealed_name.open_or_default(node.id, &cipher);

        info!("Unsealed name. {name}");

        if let Err(e) = result {
            let _ = tokio::fs::remove_file(&out_path).await;
            error!("Downloading error {e}");
            return Err(e);
        }

        // Use blake hash of plaintext data as a filename.
        let path =
            PathBuf::from("/home/karol/Documents/Nectan/storage")
                .join(version.hash.to_string());

        tokio::fs::rename(&out_path, &path).await?;
        info!("Downloaded object to {}", out_path.display());

        Ok(())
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
        key: &Key<PlainKey>,
    ) -> anyhow::Result<Option<Uuid>> {
        let name_hash = filename.hash(key.as_bytes());
        let node_id = if let Some(node) = self
            .database
            .check_if_taken(parent_id, name_hash)
            .await
            .context("Failed to ensure name uniquness.")?
        {
            match self.config().name_conflict_behaviour {
                NewVersion => {
                    // File will be uploaded as a new version of already existing node.
                    Some(node.id)
                }
                Rename => {
                    // File will be renamed to <filename> (x).<ext>
                    let unique_name = filename
                        .unique(&key, |h| async move {
                            let is_unique = self
                                .database
                                .check_if_taken(parent_id, h)
                                .await?
                                .is_some();
                            Ok::<_, anyhow::Error>(is_unique)
                        })
                        .await?;
                    *filename = unique_name;
                    None
                }
            }
        } else {
            // Name is not colliding with anything.
            // So there is no new version.
            None
        };
        Ok(node_id)
    }
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
struct FileSnapshot {
    mtime_ns: u64,
    size: u64,
}

impl FileSnapshot {
    async fn take(file: &tokio::fs::File) -> std::io::Result<Self> {
        let meta = file.metadata().await?;
        let mtime_ns = meta
            .modified()?
            .duration_since(UNIX_EPOCH)
            .map_err(std::io::Error::other)?
            .as_nanos() as u64;
        let size = meta.len();
        Ok(FileSnapshot { mtime_ns, size })
    }

    fn new(meta: &Metadata) -> std::io::Result<Self> {
        let mtime_ns = meta
            .modified()?
            .duration_since(UNIX_EPOCH)
            .map_err(std::io::Error::other)?
            .as_nanos() as u64;
        let size = meta.len();
        Ok(FileSnapshot { mtime_ns, size })
    }
}

fn encrypted_stream(
    file: tokio::fs::File,
    size: u64,
    hash_tx: Sender<Hash>,
    cipher: ChaCha20Poly1305,
    on_progress: Arc<dyn Fn(u64, u64) + Send + Sync>,
    snapshot: FileSnapshot,
) -> impl futures::Stream<Item = std::io::Result<bytes::Bytes>>
+ Send
+ 'static {
    futures::stream::try_unfold(
        // Initial stream state.
        (
            file,
            // Remaining bytes.
            size,
            // Monotonic nonce counter.
            0u64,
            // Sent bytes.
            0u64,
            blake3::Hasher::new(),
            Some(hash_tx),
        ),
        move |(
            mut reader,
            remaining,
            counter,
            mut sent,
            mut hasher,
            mut tx,
        )| {
            let on_progress = on_progress.clone();
            let cipher = cipher.clone();

            async move {
                if remaining == 0 {
                    return Ok::<_, std::io::Error>(None);
                }

                let n = remaining.min(CHUNK_LEN as u64);
                let mut buf = vec![0u8; n as usize];
                reader.read_exact(&mut buf).await?;
                hasher.update(&buf);

                let ct = cipher
                    .encrypt(
                        &nonce_from_counter(counter),
                        buf.as_slice(),
                    )
                    .unwrap();

                sent += ct.len() as u64;
                on_progress(sent, remaining);

                let left = remaining - n;

                if left == 0 {
                    let meta = reader.metadata().await?;
                    let s = FileSnapshot::new(&meta)?;
                    if s != snapshot {
                        return Err(std::io::Error::other(
                            "File changed during upload.",
                        ));
                    }

                    let _ =
                        tx.take().unwrap().send(hasher.finalize());
                }

                Ok(Some((
                    Bytes::from(ct),
                    (reader, left, counter + 1, sent, hasher, tx),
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

fn unique_path(dir: &Path, name: impl AsRef<Path>) -> PathBuf {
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
fn temp_path() -> PathBuf {
    PathBuf::from("/home/karol/Documents/Nectan/storage")
        .join(Uuid::new_v4().to_string())
}

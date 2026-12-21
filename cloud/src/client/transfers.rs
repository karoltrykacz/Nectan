use crate::{
    api::{
        Node, NodeType,
        uploads::{
            DownloadRequest, DownloadResponse, PresignPartRequest,
            StartUploadRequest, StartUploadResponse, part_size,
        },
        versions::NodeVersion,
    },
    client::{
        CloudClient,
        NameConflictBehaviour::{NewVersion, Rename},
    },
    crypto::{CHACHA20_TAG_LEN, Key, PlainKey, nonce_from_counter},
    filename::{FileName, PlainText},
};
use anyhow::Context;
use bytes::Bytes;
use chacha20poly1305::aead::Aead;
use futures::StreamExt;
use http::header::CONTENT_LENGTH;
use reqwest::Body;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::UNIX_EPOCH,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tracing::{error, info};
use uuid::Uuid;

#[derive(Debug)]
pub struct Transfer {
    pub id: Uuid,
    pub filename: FileName<PlainText>,
    pub key: Key<PlainKey>,
    pub parent_id: Uuid,
    pub node_id: Uuid,
    pub path: PathBuf,
    pub size: i64,
    pub part_size: i64,
    pub mtime: i64,
    pub upload_id: Option<String>,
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

pub enum UploadError {
    StorageError,
    NectanError,
    NetworkError,
    FileChanged,
    FilenameConflict,
    /// Only unrecoverable error.
    IoError,
}

const CHUNK: u64 = 64 * 1024;
const ENCRYPTED_CHUNK: usize = CHUNK as usize + 16;

impl CloudClient {
    /// Shedules new file upload.
    /// File will be uploaded as soon as there will be any worker to "pick it up".
    pub async fn shedule_file_upload(
        &self,
        parent_id: Uuid,
        path: impl AsRef<Path>,
    ) -> anyhow::Result<()> {
        // Files with non utf8, or too long filenames are not allowed.
        let file = tokio::fs::File::open(&path).await?;
        let meta = file.metadata().await?;
        let start_mtime = meta.modified()?;
        let file_size = meta.len();
        let part_size = part_size(file_size) as i64;
        let key = Key::<PlainKey>::generate();

        let mut filename = FileName::<PlainText>::from_path(&path)?;
        let mut node_id = Uuid::new_v4();

        // Ensure name uniquness.
        let name_hash = filename.hash(key.as_bytes());
        if let Some(node) = self
            .database
            .check_name_collision(parent_id, name_hash)
            .await
            .context("Failed to ensure name uniquness.")?
        {
            match self.config().name_conflict_behaviour {
                NewVersion => {
                    // File will be uploaded as a new version of existing node.
                    node_id = node.id;
                }
                Rename => {
                    // File will be renamed to <filename> (x).<ext>
                    let unique_name = filename
                        .unique(&key, |h| async move {
                            Ok::<_, rusqlite::Error>(
                                self.database
                                    .check_name_collision(
                                        parent_id, h,
                                    )
                                    .await?
                                    .is_some(),
                            )
                        })
                        .await?;
                    filename = unique_name;
                }
            }
        };

        let transfer = Transfer {
            id: Uuid::new_v4(),
            filename,
            parent_id,
            key: Key::<PlainKey>::generate(),
            node_id,
            path: path.as_ref().to_path_buf(),
            size: file_size as i64,
            part_size,
            mtime: start_mtime
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0),
            upload_id: None,
        };
        self.database.new_transfer(transfer).await?;

        // Edge case: if for some weird reason

        Ok(())
    }

    pub async fn run_upload_worker(self: Arc<Self>) {
        loop {
            // Wait for work nudge.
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
        let r = StartUploadRequest {
            content_length: 0,
            parent_id,
            last_known_parent_epoch: 0,
        };

        let r = match transfer.upload_id.clone() {
            Some(upload_id) => {
                // Check if epoch is still the same..
                // Because until we uploaded this file, in the same place there could POP, another
                // one...

                StartUploadResponse::Multipart {
                    node_id: transfer.node_id,
                    upload_id,
                }
            }
            _ => {
                self.post::<_, StartUploadResponse>(
                    "nodes/upload",
                    &r,
                )
                .await?
            }
        };

        match &r {
            StartUploadResponse::SinglePart { url, node_id } => {
                // PUT the whole file to `url`.

                let _permit = self.sem.acquire().await.unwrap();

                let file =
                    tokio::fs::File::open(transfer.path).await?;
                let meta = file.metadata().await?;
                let file_size = meta.len();
                let mtime = meta.modified()?;

                let chunks = file_size.div_ceil(CHUNK as u64);
                let enc_len =
                    file_size + chunks * CHACHA20_TAG_LEN as u64;

                let on_progress = Arc::new(|sent, total| {
                    println!("Progress updated.");
                });

                let key = Key::<PlainKey>::generate();

                // Cipher used to encrypt the file and filename.
                let cipher = key.cipher();

                // Seal node DEK key with parent dir DEK.
                let parent_cipher =
                    self.get_cipher(parent_id).await?;

                // Stream file in chunks.
                let on_progress = Arc::new(on_progress);
                let (tx, rx) = tokio::sync::oneshot::channel();
                let cp = cipher.clone();

                let stream = futures::stream::try_unfold(
                    // Initial stream state.
                    (
                        file.try_clone().await?,
                        file_size,
                        // Remaining bytes.
                        0u64,
                        // Monotonic nonce counter.
                        0u64,
                        blake3::Hasher::new(),
                        Some(tx),
                    ),
                    move |(
                        mut reader,
                        remaining,
                        counter,
                        mut sent,
                        mut hasher,
                        mut tx,
                    )| {
                        let cipher = cp.clone();
                        let on_progress = on_progress.clone();

                        async move {
                            if remaining == 0 {
                                return Ok::<_, std::io::Error>(None);
                            }

                            let n = remaining.min(CHUNK);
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
                                if meta.modified()? != mtime
                                    || meta.len() != file_size
                                {
                                    return Err(
                                        std::io::Error::other(
                                            "file changed during upload",
                                        ),
                                    );
                                }
                                if let Some(tx) = tx.take() {
                                    let _ =
                                        tx.send(hasher.finalize());
                                }
                            }

                            Ok(Some((
                                Bytes::from(ct),
                                (
                                    reader,
                                    left,
                                    counter + 1,
                                    sent,
                                    hasher,
                                    tx,
                                ),
                            )))
                        }
                    },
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

                let sealed_key = key.seal(*node_id, &parent_cipher);
                let sealed_name =
                    transfer.filename.seal(*node_id, &cipher);
                let name_hash =
                    transfer.filename.hash(key.as_bytes());

                // Allright now we have uploaded the file to the s3 storage...
                // BUT!!!
                // The file MAY BE UPLOADED TO WRONG FUCKING LOCATION!!!
                // So we MUST check for changes BEFORE uploading!

                let node = Node {
                    id: *node_id,
                    name_hash,
                    parent_id: Some(parent_id),
                    node_type: NodeType::File,
                    sealed_name,
                    sealed_key,
                    owner: self.user_id,
                    epoch: 0,
                    size: enc_len,
                    deleted_at: None,
                };

                let hash = rx.await?;
                let bytes = r.bytes().await?;
                let node = postcard::from_bytes::<Node>(&bytes)?;

                // TODO complete the upload!

                info!(
                    "Uploaded and acknowledged file {node:#?}. [BLAKE3 {hash}]"
                );
            }
            StartUploadResponse::Multipart { upload_id, node_id } => {
                // transfer.upload_id = Some(upload_id.clone()); // persist for resume
                // list done parts, presign + PUT the missing ones, then complete
                let mut part = 0;
                while let Some(spec) = self
                    .database
                    .next_missing_part(&transfer, part)
                    .await?
                {
                    info!("Uploading part. {spec:?}");
                }
            }
        }

        // let r = match r {
        //     StartUploadResponse::SinglePart { url } => {
        //         info!("Starting single part upload.");
        //         let permit =
        //             self.sem.clone().acquire_owned().await.unwrap();
        //         // Upload here
        //     }
        //     StartUploadResponse::Multipart { upload_id } => {
        //         info!("Starting multipart upload.");
        //         loop {
        //             // self.database.get_next
        //         }
        //
        //         // Spawn task.
        //
        //         // Get permit.
        //         // Get part.
        //         // Open file.
        //         // Seek to position.
        //         // Stream bytes.
        //         // Drop permit.
        //     }
        // };

        // Since server never sees the filenames,
        // uniquness of names must be ensured on client side.
        //
        // Check if filename is colliding with some other name inside parent.

        // Finally complete upload.
        self.post("nodes/upload/complete", &r).await
    }

    async fn read(
        &self,
        node: Uuid,
        version: Option<NodeVersion>,
        offset: u64,
        size: u64,
        on_progress: impl Fn(u64, u64) + Send + Sync + 'static,
    ) -> anyhow::Result<()> {
        Ok(())
    }

    /// TODO make this multithreaded.
    async fn download(
        &self,
        node: Uuid,
        version: Option<NodeVersion>,
        on_progress: impl Fn(u64, u64) + Send + Sync + 'static,
    ) -> anyhow::Result<()> {
        // Fetch download url for newest or provided version of the file.
        let r: DownloadResponse = self
            .post(
                "nodes/download",
                &DownloadRequest {
                    node,
                    version_id: version.map(|v| v.version_id),
                },
            )
            .await?;

        let cipher = self.get_cipher(node).await?;
        let hash = r.version.sealed_hash.open(node, &cipher)?;

        // Unseal filename.
        let name = r.node.sealed_name.open_or_default(node, &cipher);

        let temp_id = Uuid::new_v4();
        let out_path =
            PathBuf::from("/home/karol/Documents/Nectan/storage")
                .join(temp_id.to_string());

        let resp = self
            .client
            .get(r.url)
            .send()
            .await?
            .error_for_status()?;

        let enc_total = resp.content_length().unwrap_or(0);
        let chunks = enc_total
            .div_ceil(CHUNK as u64 + CHACHA20_TAG_LEN as u64);
        let total = enc_total
            .saturating_sub(chunks * CHACHA20_TAG_LEN as u64);

        let mut file = tokio::fs::File::create(&out_path).await?;
        let mut stream = resp.bytes_stream();
        let mut buf: Vec<u8> =
            Vec::with_capacity(CHUNK as usize + CHACHA20_TAG_LEN);
        let mut counter = 0u64;
        let mut written = 0u64;

        let result: anyhow::Result<()> = async {
            while let Some(bytes) = stream.next().await {
                buf.extend_from_slice(&bytes?);

                while buf.len() >= ENCRYPTED_CHUNK {
                    let ct: Vec<u8> =
                        buf.drain(..ENCRYPTED_CHUNK).collect();
                    let pt = cipher
                        .decrypt(
                            &nonce_from_counter(counter),
                            ct.as_slice(),
                        )
                        .map_err(|_| {
                            anyhow::anyhow!(
                                "Decryption failed (chunk {counter})"
                            )
                        })?;

                    file.write_all(&pt).await?;

                    counter += 1;
                    written += pt.len() as u64;
                    on_progress(written, total);
                }
            }
            // Final, paritially filled, chunk.
            if !buf.is_empty() {
                let pt = cipher
                    .decrypt(
                        &nonce_from_counter(counter),
                        buf.as_slice(),
                    )
                    .map_err(|_| {
                        anyhow::anyhow!(
                            "decryption failed (last chunk)"
                        )
                    })?;
                file.write_all(&pt).await?;
                written += pt.len() as u64;
                on_progress(written, total);
            }
            file.flush().await?;
            file.sync_all().await?;
            Ok(())
        }
        .await;

        if let Err(e) = result {
            let _ = tokio::fs::remove_file(&out_path).await;
            error!("Downloading error {e}");
            return Err(e);
        }

        // Use blake3 hash as a filename!
        let path =
            PathBuf::from("/home/karol/Documents/Nectan/storage")
                .join(temp_id.to_string());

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
}

// tokio::task::spawn_blocking(move || {
//     let file = std::fs::File::open(&p)?;
//     let mut hasher = blake3::Hasher::new();
//     hasher.update_reader(file)?;
//     Ok::<blake3::Hash, std::io::Error>(hasher.finalize())
// });
//
// let hash = match hash_task {
//     Some(h) => Some(h.await??),
//     None => None,
// };
//
//
//

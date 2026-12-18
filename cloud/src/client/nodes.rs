//! Cloud Client Node Operations.

use crate::{
    api::{
        AckUploadRequest, CreateDirectoryRequest, DeleteNodeRequest,
        GetFileRequest, GetFileResponse, MIN_PART_SIZE, Node,
        NodeType, PutFileRequest, PutFileResponse,
        node_operations::{
            MoveNodeRequest, RenameNodeRequest, RenameNodeResponse,
        },
    },
    client::{
        CHUNK, CloudClient, ENCRYPTED_CHUNK, NECTAN_URL, unique_path,
    },
    crypto::{
        CHACHA20_TAG_LEN, Key, PlainKey, nonce_from_counter, open,
    },
    filename::{FileName, PlainText},
};
use anyhow::{Context, bail};
use bytes::Bytes;
use chacha20poly1305::aead::Aead;
use futures::StreamExt;
use http::{StatusCode, header::CONTENT_LENGTH};
use reqwest::Body;
use std::{fs::Metadata, path::Path, sync::Arc};
use tokio::{
    fs::File,
    io::{AsyncReadExt, AsyncWriteExt},
};
use tracing::{error, info};
use uuid::Uuid;

pub enum UploadStatus {
    Initializing,
    Uploading,
    Error(String),
}

pub enum Upload {
    Initializing,
    Uploading,
    Error(String),
}

impl UploadStatus {
    // pub fn as_str(&self) -> String {
    //     match self {
    //         Self::Initializing => "Initializing",
    //     }
    // }
}

impl CloudClient {
    /// Create new directory.
    pub async fn create_dir(
        &self,
        parent_id: Uuid,
        name: FileName<PlainText>,
    ) -> anyhow::Result<Node> {
        info!("Creating directory [{name}]");
        let bearer = self.bearer().await?;

        let r = self
            .prepare_id()
            .await
            .context("Failed to prepare directory id.")?;

        let dir_id = r.id;
        let auth_hash = r.hash;

        // Create new random key.
        // Data encryption key is used to encrypt directory name and optional metadata.
        let key = Key::<PlainKey>::generate();

        // Seal directory name with DEK.
        let sealed_name = name.seal(dir_id, &key.cipher());

        // Seal directory DEK with parent directory DEK.
        let parent_cipher = self.get_cipher(parent_id).await?;
        let sealed_key = key.seal(dir_id, &parent_cipher);

        let node = Node {
            id: dir_id,
            parent_id: Some(parent_id),
            node_type: NodeType::Directory,
            sealed_name,
            sealed_key,
            owner: self.user_id,
            epoch: 0,
            size: 0,
            deleted_at: None,
        };

        // Finally send prepared folder to the server.
        let r = CreateDirectoryRequest { node, auth_hash };
        let body = postcard::to_allocvec(&r).unwrap();
        let url = format!("{NECTAN_URL}/nodes/create_directory");
        let r = self
            .client
            .post(url)
            .body(body)
            .bearer_auth(bearer)
            .send()
            .await?
            .error_for_status()?;
        let r = postcard::from_bytes::<Node>(&r.bytes().await?)?;
        info!("CREATED [{name}]");
        Ok(r)
    }

    /// Move node.
    pub async fn move_node(
        &self,
        node: &Node,
        destination: Uuid,
    ) -> anyhow::Result<()> {
        let bearer = self.bearer().await?;
        let node_cipher = self.get_cipher(node.id).await?;
        let destination_node_cipher =
            self.get_cipher(destination).await?;

        let new_name = node
            .sealed_name
            .open(node.id, &node_cipher)?
            .seal(destination, &destination_node_cipher);

        let new_key = node
            .sealed_key
            .open(node.id, &node_cipher)?
            .seal(destination, &destination_node_cipher);

        let r = MoveNodeRequest {
            node_id: node.id,
            new_parent: destination,
            new_name,
            new_key,
        };

        let body = postcard::to_allocvec(&r).unwrap();
        self.client
            .post(format!("{NECTAN_URL}/nodes/move"))
            .body(body)
            .bearer_auth(bearer)
            .send()
            .await?
            .error_for_status()?;

        info!("Moved node.");
        Ok(())
    }

    /// Delete node.
    pub async fn delete_node(
        &self,
        root: Uuid,
    ) -> anyhow::Result<()> {
        info!("Deleting [{root}]");
        let bearer = self.bearer().await?;
        let r = DeleteNodeRequest { root };
        let body = postcard::to_allocvec(&r).unwrap();
        self.client
            .post(format!("{NECTAN_URL}/nodes/delete"))
            .body(body)
            .bearer_auth(bearer)
            .send()
            .await?
            .error_for_status()?;
        info!("Deleted [{root}]");
        Ok(())
    }

    pub async fn delete_many(
        &self,
        roots: Vec<Uuid>,
    ) -> anyhow::Result<()> {
        // Call delete repeadetly...
        Ok(())
    }

    /// Returns old node.
    pub async fn rename_node(
        &self,
        node: Uuid,
        name: impl Into<String>,
    ) -> anyhow::Result<Node> {
        let filename = FileName::<PlainText>::new(name)?;
        info!("Renaming to {filename}");

        let bearer = self.bearer().await?;
        let cipher = self.get_cipher(node).await?;
        let new_name = filename.seal(node, &cipher);

        let r = RenameNodeRequest { node, new_name };
        let body = postcard::to_allocvec(&r).unwrap();

        let r = self
            .client
            .post(format!("{NECTAN_URL}/nodes/rename"))
            .body(body)
            .bearer_auth(bearer)
            .send()
            .await?
            .error_for_status()?;

        let r = postcard::from_bytes::<RenameNodeResponse>(
            &r.bytes().await?,
        )?;

        info!("Renamed [{node}].");
        Ok(r.old_node)
    }

    /// Add file to uploader worker.
    pub async fn upload_file(
        &self,
        parent_id: Uuid,
        path: impl AsRef<Path>,
    ) -> anyhow::Result<()> {
        let filename = FileName::<PlainText>::from_path(&path)?;
        let file = tokio::fs::File::open(path).await?;
        let meta = file.metadata().await?;
        let total = meta.len();

        if total < MIN_PART_SIZE {
            // If file is smaller than minium part of multipart upload.
            // Create single part upload.
            self.upload_single_part(file, meta, filename).await?;
        } else {
            // Otherwise create multipart upload.
        }

        Ok(())
    }

    fn upload_single_part_file(
        self: Arc<Self>,
    ) -> anyhow::Result<()> {
        // Pick .
        Ok(())
    }

    fn upload_part(self: Arc<Self>) -> anyhow::Result<()> {
        /// I want to treat.
        // let key = Key::<PlainKey>::generate();
        //
        // // Cipher used to encrypt the file and filename.
        // let cipher = key.cipher();
        //
        // // Seal name with node's key.
        // let sealed_name =
        //     filename.seal(put_response.file_id, &cipher);
        //
        // // Seal node DEK key with parent dir DEK.
        // // Note that if we will want to move a node. We will only need te rewrap node DEK,
        // // since the DEK is stable and independent of anything.
        // let parent_cipher = self.get_cipher(parent_id).await?;
        //
        // let sealed_key =
        //     key.seal(put_response.file_id, &parent_cipher);
        Ok(())
    }

    // pub async fn upload_file(
    //     &self,
    //     parent_id: Uuid,
    //     path: impl AsRef<Path>,
    //     on_progress: impl Fn(u64, u64) + Send + Sync + 'static,
    // ) -> anyhow::Result<Node> {
    //
    //     // Total lenght of encrypted file.
    //     // The upload will survive if the parent node was moved.
    //     // However the parent node may be null.
    //     // In that case. I could:
    //     // 1) Put files under root -> but this could compromise security.
    //     // 2) Put files under next avaliable node -> but this could compromise security.
    //     // 3) Just don't send files.
    //     //
    //     // Google drive seeems to don't care if the node is deleted.
    //     //
    //     // is_deleted = true instead ???
    //     let r = match r.status() {
    //         StatusCode::INSUFFICIENT_STORAGE => {
    //             todo!("Storage. Not implemented.")
    //         }
    //         StatusCode::INTERNAL_SERVER_ERROR => {
    //             bail!("Internal server error.")
    //         }
    //         _ => r.error_for_status()?,
    //     };
    //
    //     let put_response = postcard::from_bytes::<PutFileResponse>(
    //         &r.bytes().await?,
    //     )
    //     .unwrap();
    //     info!("Put file response {put_response:#?}");
    //
    //     let key = Key::<PlainKey>::generate();
    //
    //     // Cipher used to encrypt the file and filename.
    //     let cipher = key.cipher();
    //
    //     // Seal name with node's key.
    //     let sealed_name =
    //         filename.seal(put_response.file_id, &cipher);
    //
    //     // Seal node DEK key with parent dir DEK.
    //     // Note that if we will want to move a node. We will only need te rewrap node DEK,
    //     // since the DEK is stable and independent of anything.
    //     let parent_cipher = self.get_cipher(parent_id).await?;
    //
    //     let sealed_key =
    //         key.seal(put_response.file_id, &parent_cipher);
    //
    //     // Stream file in chunks.
    //     let on_progress = Arc::new(on_progress);
    //     let (tx, rx) = tokio::sync::oneshot::channel();
    //     let stream = futures::stream::try_unfold(
    //         (
    //             file.try_clone().await?,
    //             total,
    //             0u64,
    //             0u64,
    //             blake3::Hasher::new(),
    //             Some(tx),
    //         ),
    //         move |(
    //             mut reader,
    //             remaining,
    //             counter,
    //             mut sent,
    //             mut hasher,
    //             mut tx,
    //         )| {
    //             let cipher = cipher.clone();
    //             let on_progress = on_progress.clone();
    //
    //             async move {
    //                 if remaining == 0 {
    //                     return Ok::<_, std::io::Error>(None);
    //                 }
    //
    //                 let n = remaining.min(CHUNK);
    //                 let mut buf = vec![0u8; n as usize];
    //                 reader.read_exact(&mut buf).await?;
    //                 hasher.update(&buf);
    //
    //                 let ct = cipher
    //                     .encrypt(
    //                         &nonce_from_counter(counter),
    //                         buf.as_slice(),
    //                     )
    //                     .map_err(|_| {
    //                         std::io::Error::other("Encrypting failed")
    //                     })?;
    //
    //                 sent += ct.len() as u64;
    //                 on_progress(sent, remaining);
    //
    //                 let left = remaining - n;
    //                 if left == 0 {
    //                     let meta = reader.metadata().await?;
    //                     if meta.modified()? != mtime
    //                         || meta.len() != total
    //                     {
    //                         return Err(std::io::Error::other(
    //                             "file changed during upload",
    //                         ));
    //                     }
    //                     if let Some(tx) = tx.take() {
    //                         let _ = tx.send(hasher.finalize());
    //                     }
    //                 }
    //
    //                 Ok(Some((
    //                     Bytes::from(ct),
    //                     (reader, left, counter + 1, sent, hasher, tx),
    //                 )))
    //             }
    //         },
    //     );
    //
    //     let r = self
    //         .client
    //         .post(put_response.url)
    //         .header(CONTENT_LENGTH, enc_len)
    //         .body(Body::wrap_stream(stream))
    //         .send()
    //         .await?
    //         .error_for_status()?;
    //
    //     info!("Upload file response\n{r:#?}");
    //
    //     let node = Node {
    //         id: put_response.file_id,
    //         parent_id: Some(parent_id),
    //         node_type: NodeType::File,
    //         sealed_name,
    //         sealed_key,
    //         owner: self.user_id,
    //         epoch: 0,
    //         size: enc_len,
    //         deleted_at: None,
    //     };
    //
    //     // Ack file upload.
    //     let r = AckUploadRequest { node };
    //     let body = postcard::to_allocvec(&r).unwrap();
    //     let r = self
    //         .client
    //         .post(format!("{NECTAN_URL}/ack_upload"))
    //         .body(body)
    //         .bearer_auth(bearer)
    //         .send()
    //         .await?
    //         .error_for_status()?;
    //
    //     // TODO match on error this.
    //
    //     let hash = rx.await?;
    //     let bytes = r.bytes().await?;
    //     let node = postcard::from_bytes::<Node>(&bytes)?;
    //
    //     info!(
    //         "Uploaded and acknowledged file {node:#?}. [BLAKE3 {hash}]"
    //     );
    //
    //     Ok(node)
    // }

    // pub async fn download(
    //     &self,
    //     node: Uuid,
    //     on_progress: impl Fn(u64, u64) + Send + Sync + 'static,
    // ) -> anyhow::Result<()> {
    //     let bearer = self.bearer().await?;
    //     let r = GetFileRequest { node };
    //     let body = postcard::to_allocvec(&r).unwrap();
    //
    //     let r = self
    //         .client
    //         .put(format!("{NECTAN_URL}/get_file"))
    //         .body(body)
    //         .bearer_auth(bearer)
    //         .send()
    //         .await?
    //         .error_for_status()?
    //         .bytes()
    //         .await?;
    //
    //     let r = postcard::from_bytes::<GetFileResponse>(&r).unwrap();
    //     info!("Obtained download url {r:#?}");
    //
    //     let cipher = self.get_cipher(node).await?;
    //
    //     // Unseal filename.
    //     let name = r
    //         .node
    //         .sealed_name
    //         .open(node, &cipher)
    //         .unwrap_or_default();
    //
    //     let out_path = unique_path(&dest, name.as_str());
    //     let part_path = out_path.with_extension("part");
    //
    //     let resp = self
    //         .client
    //         .get(r.url)
    //         .send()
    //         .await?
    //         .error_for_status()?;
    //
    //     let enc_total = resp.content_length().unwrap_or(0);
    //     let chunks = enc_total.div_ceil(CHUNK as u64 + 16);
    //     let total = enc_total.saturating_sub(chunks * 16);
    //
    //     let mut file = tokio::fs::File::create(&part_path).await?;
    //     let mut stream = resp.bytes_stream();
    //     let mut buf: Vec<u8> =
    //         Vec::with_capacity(CHUNK as usize + 16);
    //     let mut counter = 0u64;
    //     let mut written = 0u64;
    //
    //     let result: anyhow::Result<()> = async {
    //         while let Some(bytes) = stream.next().await {
    //             buf.extend_from_slice(&bytes?);
    //
    //             while buf.len() >= ENCRYPTED_CHUNK {
    //                 let ct: Vec<u8> =
    //                     buf.drain(..ENCRYPTED_CHUNK).collect();
    //                 let pt = cipher
    //                     .decrypt(
    //                         &nonce_from_counter(counter),
    //                         ct.as_slice(),
    //                     )
    //                     .map_err(|_| {
    //                         anyhow::anyhow!(
    //                             "decryption failed (chunk {counter})"
    //                         )
    //                     })?;
    //
    //                 file.write_all(&pt).await?;
    //
    //                 counter += 1;
    //                 written += pt.len() as u64;
    //                 on_progress(written, total);
    //             }
    //         }
    //         // Final, paritially filled, chunk.
    //         if !buf.is_empty() {
    //             let pt = cipher
    //                 .decrypt(
    //                     &nonce_from_counter(counter),
    //                     buf.as_slice(),
    //                 )
    //                 .map_err(|_| {
    //                     anyhow::anyhow!(
    //                         "decryption failed (last chunk)"
    //                     )
    //                 })?;
    //             file.write_all(&pt).await?;
    //             written += pt.len() as u64;
    //             on_progress(written, total);
    //         }
    //         file.flush().await?;
    //         file.sync_all().await?;
    //         Ok(())
    //     }
    //     .await;
    //
    //     if let Err(e) = result {
    //         let _ = tokio::fs::remove_file(&part_path).await;
    //         error!("Downloading error {e}");
    //         return Err(e);
    //     }
    //
    //     tokio::fs::rename(&part_path, &out_path).await?;
    //     info!("Downloaded object to {}", out_path.display());
    //
    //     Ok(())
    // }
}

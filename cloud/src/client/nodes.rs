//! Cloud Client Node Operations.

use crate::{
    api::{
        CreateDirectoryRequest, DeleteNodeRequest, ListDirRequest,
        ListDirResponse, Node, NodeType,
        node_operations::{
            MoveNodeRequest, RenameNodeRequest, RenameNodeResponse,
        },
    },
    client::CloudClient,
    crypto::{Key, PlainKey},
    filename::{FileName, PlainText},
};
use anyhow::Context;
use tracing::info;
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
    /// TODO write errors.
    /// Create new directory.
    pub async fn create_dir(
        &self,
        parent_id: Uuid,
        name: FileName<PlainText>,
    ) -> anyhow::Result<Node> {
        info!("Creating directory [{name}]");

        let r = self
            .prepare_id()
            .await
            .context("Failed to prepare directory id.")?;

        // Create new random key.
        // Data encryption key is used to encrypt directory name and optional metadata.
        let key = Key::<PlainKey>::generate();

        // Seal directory name with DEK.
        let sealed_name = name.seal(r.id, &key.cipher());

        // Seal directory DEK with parent directory DEK.
        let parent_cipher = self.get_cipher(parent_id).await?;
        let sealed_key = key.seal(r.id, &parent_cipher);

        // Create keyed hash.
        let name_hash = name.hash(key.as_bytes());

        let node = Node {
            id: r.id,
            name_hash,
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
        let old_node = self
            .post::<_, Node>(
                "nodes/create_dir",
                &CreateDirectoryRequest {
                    node,
                    auth_hash: r.hash,
                },
            )
            .await?;
        info!("Created directory [{name}]");
        Ok(old_node)
    }

    /// Move node.
    pub async fn move_node(
        &self,
        node: &Node,
        destination: Uuid,
    ) -> anyhow::Result<()> {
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

        self.post::<_, ()>("nodes/move", &r).await;
        info!("Moved node.");
        Ok(())
    }

    /// Delete node.
    pub async fn delete_node(
        &self,
        root: Uuid,
    ) -> anyhow::Result<()> {
        info!("Deleting [{root}]");
        self.post::<_, ()>(
            "nodes/delete",
            &DeleteNodeRequest { root },
        )
        .await?;
        info!("Deleted [{root}]");
        Ok(())
    }

    pub async fn delete_many(
        &self,
        nodes: Vec<Uuid>,
    ) -> anyhow::Result<()> {
        // Call delete repeadetly...
        Ok(())
    }

    pub async fn rename_node(
        &self,
        node: Uuid,
        new_name: FileName<PlainText>,
    ) -> anyhow::Result<RenameNodeResponse> {
        let cipher = self.get_cipher(node).await?;
        let new_name = new_name.seal(node, &cipher);
        self.post::<_, _>(
            "nodes/rename",
            &RenameNodeRequest { node, new_name },
        )
        .await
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

    pub async fn list_root_dir(
        &self,
    ) -> anyhow::Result<ListDirResponse> {
        self.post("nodes/list_root_dir", &()).await
    }

    pub async fn list_dir(
        &self,
        root: Uuid,
    ) -> anyhow::Result<ListDirResponse> {
        self.post("nodes/list_dir", &ListDirRequest { root }).await
    }
}

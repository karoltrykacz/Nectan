use crate::{
    api::{
        Node,
        share::SharedNode,
        uploads::{DownloadRequest, DownloadResponse},
        versions::NodeVersion,
    },
    client::{CloudClient, upload::temp_path},
    crypto::{
        CHACHA20_TAG_LEN, CHUNK_LEN, ENCRYPTED_CHUNK_LEN, Key,
        PlainKey, nonce_from_counter,
    },
    sparse_file_storage::ChunkFetcher,
};
use anyhow::Context;
use bytes::Bytes;
use chacha20poly1305::aead::Aead;
use futures::StreamExt;
use http::header::RANGE;
use std::{path::PathBuf, sync::Arc};
use tokio::io::AsyncWriteExt;
use tracing::{error, info};
use uuid::Uuid;

impl CloudClient {
    async fn download_session(
        &self,
        node: Uuid,
        version_id: Option<Uuid>,
        shared: bool,
    ) -> anyhow::Result<(NodeVersion, String)> {
        if let Some(version_id) = version_id {
            let url = self.cached_urls.get(&version_id);
            let version = self
                .cached_versions
                .lock()
                .await
                .get(&version_id)
                .cloned();
            if let (Some(version), Some(url)) = (version, url) {
                return Ok((version, url));
            }
        }

        let path = if shared {
            "nodes/download_shared"
        } else {
            "nodes/download"
        };
        let r = self
            .post::<_, DownloadResponse>(
                path,
                &DownloadRequest { node, version_id },
            )
            .await?;

        if !shared {
            let _ = self.database.insert_node(&r.node).await;
        }

        self.cached_urls.add(
            r.version.version_id,
            &r.url,
            r.link_ttl,
        );
        self.cached_versions
            .lock()
            .await
            .insert(r.version.version_id, r.version.clone());
        Ok((r.version, r.url))
    }

    fn encrypted_chunk_fetcher(&self, url: String) -> ChunkFetcher {
        let client = self.client.clone();
        Arc::new(move |offset, len| {
            let client = client.clone();
            let url = url.clone();
            Box::pin(async move {
                let end = offset + len - 1;
                let range = format!("bytes={offset}-{end}");
                let response = client
                    .get(url)
                    .header(RANGE, range)
                    .send()
                    .await?
                    .error_for_status()?;
                let bytes = response.bytes().await?;
                if bytes.len() as u64 != len {
                    anyhow::bail!(
                        "Expected {len} encrypted bytes, got {}",
                        bytes.len()
                    );
                }
                Ok(bytes.to_vec())
            })
        })
    }

    pub async fn read(
        &self,
        node: Uuid,
        version_id: Uuid,
        offset: u64,
        size: u64,
    ) -> anyhow::Result<Bytes> {
        let node = self
            .database
            .get_node(node)
            .await?
            .context("Node not found.")?;
        let node_key = self.get_key(node.id).await?;
        self.read_with_key(
            node.id, node_key, version_id, offset, size, false,
        )
        .await
    }

    pub async fn read_shared(
        &self,
        shared: &SharedNode,
        node: Uuid,
        version_id: Uuid,
        offset: u64,
        size: u64,
    ) -> anyhow::Result<Bytes> {
        let node_key = self.get_shared_node_key(shared, node).await?;
        self.read_with_key(
            node, node_key, version_id, offset, size, true,
        )
        .await
    }

    async fn read_with_key(
        &self,
        node: Uuid,
        node_key: Key<PlainKey>,
        version_id: Uuid,
        offset: u64,
        size: u64,
        shared: bool,
    ) -> anyhow::Result<Bytes> {
        info!("Read bytes {offset}-{size}");
        if size == 0 {
            return Ok(Bytes::new());
        }

        let version_cipher =
            self.get_version_cipher(&node_key, node, version_id);
        let (version, url) = self
            .download_session(node, Some(version_id), shared)
            .await?;
        let version_size = u64::try_from(version.size)
            .context("Invalid negative version size.")?;
        let size = size.min(version_size.saturating_sub(offset));
        if size == 0 {
            return Ok(Bytes::new());
        }

        let file =
            self.storage.open(version.hash, version_size).await?;
        let fetch = self.encrypted_chunk_fetcher(url);
        let mut output = vec![
            0;
            usize::try_from(size).context(
                "Read size is too large."
            )?
        ];
        let read = file
            .read_at(offset, &mut output, &version_cipher, &fetch)
            .await?;
        output.truncate(read);
        Ok(Bytes::from(output))
    }

    async fn download(
        &self,
        node: Node,
        version_id: Option<Uuid>,
    ) -> anyhow::Result<()> {
        let (version, url) =
            self.download_session(node.id, version_id, false).await?;

        let on_progress = self.on_progress();
        let node_key = self.get_key(node.id).await?;
        let cipher = self.get_version_cipher(
            &node_key,
            node.id,
            version.version_id,
        );

        let out_path = temp_path();
        let mut file = tokio::fs::File::create(&out_path).await?;

        let resp =
            self.client.get(url).send().await?.error_for_status()?;

        let total = version.size as u64;

        let mut stream = resp.bytes_stream();
        let mut buf: Vec<u8> =
            Vec::with_capacity(CHUNK_LEN as usize + CHACHA20_TAG_LEN);
        let mut counter = 0u64;
        let mut written = 0u64;

        let result: anyhow::Result<()> = async {
            while let Some(bytes) = stream.next().await {
                buf.extend_from_slice(&bytes?);

                while buf.len() as u64 >= ENCRYPTED_CHUNK_LEN {
                    let ct: Vec<u8> = buf
                        .drain(..ENCRYPTED_CHUNK_LEN as usize)
                        .collect();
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
        let name = node
            .sealed_name
            .open_or_default(node.id, &node_key.cipher());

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
        info!("Downloaded object to {}", path.display());

        Ok(())
    }
}

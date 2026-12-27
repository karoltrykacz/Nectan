use crate::{
    api::{
        Node,
        uploads::{DownloadRequest, DownloadResponse},
    },
    client::{CloudClient, upload::temp_path},
    crypto::{
        CHACHA20_TAG_LEN, CHUNK_LEN, ENCRYPTED_CHUNK_LEN,
        encrypted_length, nonce_from_counter,
    },
};
use anyhow::Context;
use bytes::Bytes;
use chacha20poly1305::aead::Aead;
use futures::StreamExt;
use http::header::RANGE;
use std::path::PathBuf;
use tokio::io::AsyncWriteExt;
use tracing::{error, info};
use uuid::Uuid;

impl CloudClient {
    /// Stateless reading requires providing version id.
    pub async fn read(
        &self,
        node: Uuid,
        version_id: Uuid,
        offset: u64,
        size: u64,
    ) -> anyhow::Result<Bytes> {
        info!("Read bytes {offset}-{size}");
        if size == 0 {
            return Ok(Bytes::new());
        }

        let node = self
            .database
            .get_node(node)
            .await?
            .context("Node not found.")?;

        let node_key = self.get_key(node.id).await?;
        let version_cipher =
            self.get_version_cipher(&node_key, node.id, version_id);

        let r: DownloadResponse = self
            .post(
                "nodes/download",
                &DownloadRequest {
                    node: node.id,
                    version_id: Some(version_id),
                },
            )
            .await?;

        // Calc chunk bounds.
        let first_chunk = offset / CHUNK_LEN as u64;
        let last_chunk = (offset + size).div_ceil(CHUNK_LEN);

        let download_start = first_chunk * ENCRYPTED_CHUNK_LEN;
        let encrypted_size = encrypted_length(r.version.size as u64);
        let download_end_inclusive = (last_chunk
            * ENCRYPTED_CHUNK_LEN)
            .saturating_sub(1)
            .min(encrypted_size.saturating_sub(1));

        let download_len =
            download_end_inclusive - download_start + 1;
        let total_decrypted_chunks_len =
            (last_chunk - first_chunk) * CHUNK_LEN;

        let range_header = format!(
            "bytes={}-{}",
            download_start, download_end_inclusive
        );
        info!("Downloading range [{range_header}]");

        let resp = self
            .client
            .get(r.url)
            .header(RANGE, &range_header)
            .send()
            .await?
            .error_for_status()?;

        let mut counter = first_chunk;
        let mut written = 0u64;
        let mut stream = resp.bytes_stream();
        let mut buf: Vec<u8> =
            Vec::with_capacity(download_len as usize);
        let mut decrypted_buf: Vec<u8> =
            Vec::with_capacity(total_decrypted_chunks_len as usize);

        while let Some(chunk) = stream.next().await {
            let bytes = chunk.context("Network error.")?;
            buf.extend_from_slice(&bytes);

            while buf.len() as u64 >= ENCRYPTED_CHUNK_LEN {
                let ct: Vec<u8> = buf
                    .drain(..ENCRYPTED_CHUNK_LEN as usize)
                    .collect();
                let pt = version_cipher
                    .decrypt(
                        &nonce_from_counter(counter),
                        ct.as_slice(),
                    )
                    .context("Failed to decrypt chunk.")?;

                decrypted_buf.write_all(&pt).await?;
                counter += 1;
                written += pt.len() as u64;
                info!(
                    "On progress {written}/{total_decrypted_chunks_len}"
                )
                // on_progress(written, total);
            }
        }

        // Decrypt last chunk.
        if !buf.is_empty() {
            let pt = version_cipher
                .decrypt(&nonce_from_counter(counter), buf.as_slice())
                .context("Failed to decrypt final chunk.")?;
            decrypted_buf.extend_from_slice(&pt);
        }

        let start_trim = (offset % CHUNK_LEN) as usize;
        let end_trim =
            (start_trim + size as usize).min(decrypted_buf.len());

        let result =
            Bytes::from(decrypted_buf).slice(start_trim..end_trim);

        info!("Readed range {range_header}");

        Ok(result)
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

use crate::{
    api::{
        CompleteMultipartUploadRequest, Node, PutFileRequest,
        PutFileResponse,
    },
    bounded_vec::BoundedVec,
    client::{CHUNK, CloudClient},
    crypto::CHACHA20_TAG_LEN,
    filename::{FileName, PlainText},
};
use std::{
    any,
    fs::{File, Metadata},
};

impl CloudClient {
    /// File grows a tiny bit after encrypting.
    /// For a 1GiB file there are 16_384 64 KiB chunks.
    /// Which gives a 256 KiB of overhead.
    /// Im considering this overhead negligible.
    async fn upload_single_part(
        &self,
        file: File,
        meta: Metadata,
        filename: FileName<PlainText>,
    ) -> anyhow::Result<()> {
        let file_size = meta.len();
        let chunks = file_size.div_ceil(CHUNK as u64);
        let content_length =
            file_size + chunks * CHACHA20_TAG_LEN as u64;
        // Register mtime as early as possible.
        let mtime = meta.modified()?;

        let r = PutFileRequest { content_length };
        let body = postcard::to_allocvec(&r).unwrap();

        // Obtain presigned upload url
        let bearer = self.bearer().await?;
        let url = self.url.join("nodes/upload").unwrap();
        let r = self
            .client
            .post(url)
            .body(body)
            .bearer_auth(bearer)
            .send()
            .await?
            .error_for_status()?;

        // Handle errors.

        let put_response = postcard::from_bytes::<PutFileResponse>(
            &r.bytes().await?,
        )
        .unwrap();
        // Insert transfer to db (for eventual recovery).

        // Insert transfer to queue.

        Ok(())
    }
    async fn complete_multipart_upload(
        &self,
        node: Node,
        upload_id: String,
        etags: Vec<String>,
    ) -> anyhow::Result<()> {
        let etags = BoundedVec::try_from_vec(etags).unwrap();
        let r = CompleteMultipartUploadRequest {
            node,
            upload_id,
            etags,
        };
        let bearer = self.bearer().await?;
        let body = postcard::to_allocvec(&r).unwrap();
        let url = self.url.join("nodes/multipart/complete").unwrap();
        self.client
            .post(url)
            .body(body)
            .bearer_auth(bearer)
            .send()
            .await?
            .error_for_status()?;
        Ok(())
    }

    async fn presign_part(&self) -> anyhow::Result<()> {
        let r = Mul {
            node,
            upload_id,
            etags,
        };
        let bearer = self.bearer().await?;
        let body = postcard::to_allocvec(&r).unwrap();
        let url = self.url.join("nodes/multipart/part").unwrap();
        self.client
            .post(url)
            .body(body)
            .bearer_auth(bearer)
            .send()
            .await?
            .error_for_status()?;

        Ok(())
    }

    // .route("/nodes/multipart/part", post(handle_presign_upload_part))
}

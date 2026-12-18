use crate::{
    api::versions::{
        DeleteVersionRequest, FetchAllVersionsRequest,
        FetchLatestVersionRequest, NodeVersion, PruneVersionsRequest,
    },
    client::CloudClient,
};
use std::time::Instant;
use tracing::{info, trace};

impl CloudClient {
    /// # Fetches
    /// Fetches the latest version for a node.
    pub async fn fetch_latest_version(
        &self,
        req: FetchLatestVersionRequest,
    ) -> anyhow::Result<NodeVersion> {
        let bearer = self.bearer().await?;
        let url = self.url.join("nodes/versions/latest")?;
        let body = postcard::to_allocvec(&req)?;

        let r = self
            .client
            .post(url)
            .bearer_auth(bearer)
            .body(body)
            .send()
            .await?
            .error_for_status()?;

        trace!("Deserializing latest version for node {}.", req.node);
        let bytes = r.bytes().await?;
        Ok(postcard::from_bytes::<NodeVersion>(&bytes)?)
    }

    /// # Fetches
    /// Fetches all versions of a node.
    pub async fn fetch_all_versions(
        &self,
        req: FetchAllVersionsRequest,
    ) -> anyhow::Result<Vec<NodeVersion>> {
        let bearer = self.bearer().await?;
        let url = self.url.join("nodes/versions/all")?;
        let body = postcard::to_allocvec(&req)?;

        let r = self
            .client
            .post(url)
            .bearer_auth(bearer)
            .body(body)
            .send()
            .await?
            .error_for_status()?;

        trace!("Deserializing versions for node {}.", req.node);
        let s = Instant::now();
        let versions = postcard::from_bytes::<Vec<NodeVersion>>(
            &r.bytes().await?,
        )?;
        let e = s.elapsed();
        info!(
            "Deserialized {} versions for node {} in {e:?}.",
            versions.len(),
            req.node
        );
        Ok(versions)
    }

    /// # Deletes
    /// Deletes all previous versions, leaving the current version intact.
    pub async fn delete_versions_except_current(
        &self,
        req: PruneVersionsRequest,
    ) -> anyhow::Result<()> {
        let bearer = self.bearer().await?;
        let url = self.url.join("nodes/versions/prune")?;
        let body = postcard::to_allocvec(&req)?;

        self.client
            .post(url)
            .bearer_auth(bearer)
            .body(body)
            .send()
            .await?
            .error_for_status()?;

        info!(
            "Deleted previous versions for node {} (keeping current).",
            req.node
        );
        Ok(())
    }

    /// # Deletes
    /// Deletes a specific version of a node.
    pub async fn delete_version(
        &self,
        req: DeleteVersionRequest,
    ) -> anyhow::Result<()> {
        let bearer = self.bearer().await?;
        let url = self.url.join("nodes/versions/delete")?;
        let body = postcard::to_allocvec(&req)?;

        self.client
            .post(url)
            .bearer_auth(bearer)
            .body(body)
            .send()
            .await?
            .error_for_status()?;

        info!(
            "Deleted version {} for node {}.",
            req.version, req.node
        );
        Ok(())
    }
}

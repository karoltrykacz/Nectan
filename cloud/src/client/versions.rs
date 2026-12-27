use crate::{
    api::versions::{
        DeleteVersionRequest, FetchAllVersionsRequest,
        FetchLatestVersionRequest, NodeVersion, PruneVersionsRequest,
    },
    client::CloudClient,
};
use uuid::Uuid;

impl CloudClient {
    /// Fetches the latest version for a node.
    pub async fn fetch_latest_version(
        &self,
        node: Uuid,
    ) -> anyhow::Result<NodeVersion> {
        let r = FetchLatestVersionRequest { node };
        self.post("nodes/versions/latest", &r).await
    }

    /// Fetches all versions of a node.
    pub async fn fetch_all_versions(
        &self,
        node: Uuid,
    ) -> anyhow::Result<Vec<NodeVersion>> {
        let r = FetchAllVersionsRequest { node };
        self.post("nodes/versions/latest", &r).await
    }

    /// Deletes all previous versions, leaving the current version.
    pub async fn prune_versions(
        &self,
        node: Uuid,
    ) -> anyhow::Result<()> {
        let r = PruneVersionsRequest { node };
        self.post("nodes/versions/prune", &r).await
    }

    /// Deletes a specific version of a node.
    pub async fn delete_version(
        &self,
        node: Uuid,
        version: Uuid,
    ) -> anyhow::Result<()> {
        let r = DeleteVersionRequest { node, version };
        self.post("nodes/versions/delete", &r).await
    }
}

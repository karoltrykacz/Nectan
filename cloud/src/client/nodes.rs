//! Cloud Client Node Operations.

mod create_dir;
mod delete;
mod move_node;
mod rename;

use crate::{
    api::{ListDirRequest, ListDirResponse},
    client::CloudClient,
};
use uuid::Uuid;

impl CloudClient {
    /// Fetch directory.
    #[must_use]
    pub async fn fetch_dir(
        &self,
        root: Uuid,
    ) -> anyhow::Result<ListDirResponse> {
        let r = self
            .post("nodes/list_dir", &ListDirRequest { root })
            .await?;

        Ok(r)
    }

    /// Helper to fetch root directory.
    #[must_use]
    pub async fn fetch_root_dir(
        &self,
    ) -> anyhow::Result<ListDirResponse> {
        let r = self.fetch_dir(self.root_node_id).await?;
        // TODO Update nodes in db.
        Ok(r)
    }
}

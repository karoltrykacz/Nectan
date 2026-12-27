use crate::{
    api::{EpochsModel, Node},
    client::CloudClient,
};
use std::{sync::Arc, time::Instant};
use tracing::{debug, error, info, trace};
use uuid::Uuid;

impl CloudClient {
    pub async fn sync_all(&self) -> anyhow::Result<()> {
        info!("Syncing all nodes.");
        let url = self.url.join("nodes/list").unwrap();
        let bearer = self.bearer().await?;

        let r = self
            .client
            .post(url)
            .bearer_auth(bearer)
            .send()
            .await?
            .error_for_status()?;

        let nodes =
            postcard::from_bytes::<Vec<Node>>(&r.bytes().await?)?;

        info!("Downloaded ALL nodes.");
        let db = self.database.clone();
        tokio::task::spawn_blocking(move || {
            db.replace_nodes(&nodes)?;
            Ok::<(), anyhow::Error>(())
        })
        .await
        .unwrap()?;
        info!("Synced ALL nodes.");
        Ok(())
    }

    /// List only changed nodes.
    /// Nodes are compared by epoch.
    pub async fn list_changed(
        &self,
        model: &EpochsModel,
    ) -> anyhow::Result<Vec<Node>> {
        let r = self.post("nodes/changed", model).await?;
        debug!("Successfully listed changed nodes.");
        Ok(r)
    }

    /// This alone won't send newly created directories.
    /// However we will see that some directories are changed and will fetch them one by one.
    ///
    /// Changed dirs are synced one by one in custom tokio job.
    pub async fn sync(&self) -> anyhow::Result<()> {
        let dirs = self.database.list_dirs().await?;

        info!("Got {} dirs.", dirs.len());

        let model = EpochsModel::from_nodes(&dirs).unwrap();
        let changed = self.list_changed(&model).await?;

        info!("{} dirs changed.", changed.len());

        let s = self.clone();

        tokio::spawn(async move {
            for node in changed {
                let Ok(dir) = s.fetch_dir(node.id).await else {
                    continue;
                };
                let _ = s.database.insert_node(&dir.root).await;
                let _ = s.database.insert_nodes(dir.children).await;
            }
        });

        Ok(())
    }

    pub async fn sync_node(
        &self,
        node: Uuid,
    ) -> anyhow::Result<Node> {
        debug!("Get node {node}");
        let node: Node = self.post("nodes/get", &node).await?;
        if let Err(e) = self.database.insert_node(&node).await {
            error!("Post sync node error {e}. Syncing tree.");
            self.sync().await;
        }
        Ok(node)
    }

    pub fn sync_node_detached(&self, node: Uuid) {
        let s = self.clone();
        tokio::spawn(async move {
            s.sync_node(node).await;
        });
    }

    /// TODO
    pub fn sync_nodes_detached(&self, nodes: Vec<Uuid>) {
        let s = self.clone();
        tokio::spawn(async move {
            for node in nodes {
                s.sync_node(node).await;
            }
        });
    }
}

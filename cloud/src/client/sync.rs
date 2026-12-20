use crate::{
    api::{EpochsModel, Node},
    client::CloudClient,
};
use std::{sync::Arc, time::Instant};
use tracing::{info, trace};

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
        let bearer = self.bearer().await?;

        let url = self.url.join("nodes/changed").unwrap();
        let body = postcard::to_allocvec(&model).unwrap();

        let r = self
            .client
            .post(url)
            .body(body)
            .bearer_auth(bearer)
            .send()
            .await?
            .error_for_status()?;
        trace!("Deserializing [CHANGED] nodes.");
        let s = Instant::now();

        let nodes =
            postcard::from_bytes::<Vec<Node>>(&r.bytes().await?)?;

        let e = s.elapsed();
        info!(
            "Deserialized {} [CHANGED] nodes in {e:?}.",
            nodes.len()
        );
        // TODO Dump it straight into the database!
        Ok(nodes)
    }

    /// This alone won't send newly created directories.
    /// However we will see that some directories are changed and will fetch them one by one.
    ///
    /// Changed dirs are synced one by one in custom tokio job.
    pub async fn sync(self: Arc<Self>) -> anyhow::Result<()> {
        let dirs = self.database.list_dirs().await?;
        let model = EpochsModel::from_nodes(&dirs).unwrap();
        let changed = self.list_changed(&model).await?;

        info!("{} dirs changed.", changed.len());

        tokio::spawn(async move {
            for node in changed {
                let Ok(dir) = self.list_dir(node.id).await else {
                    continue;
                };
            }
        });

        Ok(())
    }

    pub async fn sync_node(&self, node: &Node) -> anyhow::Result<()> {
        // let bearer = self.bearer().await?;
        // let r = ListDirRequest { root };
        // let body = postcard::to_allocvec(&r).unwrap();
        // let r = self
        //     .client
        //     .get(format!("{NECTAN_URL}/list_dir"))
        //     .body(body)
        //     .bearer_auth(bearer)
        //     .send()
        //     .await?
        //     .error_for_status()?;
        // Ok(postcard::from_bytes::<ListDirResponse>(
        //     &r.bytes().await?,
        // )?)
        Ok(())
    }
}

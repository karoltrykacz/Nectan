use tracing::info;

use crate::{api::Node, client::CloudClient};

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
}

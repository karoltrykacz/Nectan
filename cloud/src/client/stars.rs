use crate::{
    api::stars::{ListStarredResponse, StarNodeRequest},
    client::CloudClient,
};
use tracing::{info, trace};

impl CloudClient {
    pub async fn star_node(
        &self,
        r: StarNodeRequest,
    ) -> anyhow::Result<()> {
        trace!("Starring node [{:?}].", r.node);
        self.post::<_, ()>("nodes/star", &r).await?;
        info!("Starred node.");
        Ok(())
    }

    pub async fn list_starred_nodes(
        &self,
    ) -> anyhow::Result<ListStarredResponse> {
        trace!("Listing starred nodes.");
        self.post("nodes/starred", &()).await.map_err(Into::into)
    }
}

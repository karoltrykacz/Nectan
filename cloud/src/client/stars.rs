
use crate::api::NECTAN_URL;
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
        let bearer = self.bearer().await?;
        let body = postcard::to_allocvec(&r).unwrap();

        self.client
            .post(format!("{NECTAN_URL}/nodes/star"))
            .body(body)
            .bearer_auth(bearer)
            .send()
            .await?
            .error_for_status()?;

        info!("Starred node.");
        Ok(())
    }

    pub async fn list_starred_nodes(
        &self,
    ) -> anyhow::Result<ListStarredResponse> {
        trace!("Listing starred nodes.");
        let bearer = self.bearer().await?;
        let r = self
            .client
            .post(format!("{NECTAN_URL}/nodes/starred"))
            .bearer_auth(bearer)
            .send()
            .await?
            .error_for_status()?;
        let r = postcard::from_bytes(&r.bytes().await?)?;
        Ok(r)
    }
}

use crate::api::NECTAN_URL;
use crate::api::frecent::BumpFrecentRequest;
use crate::{api::frecent::ListFrecentResponse, client::CloudClient};
use tracing::trace;
use uuid::Uuid;

impl CloudClient {
    /// Bumps node.
    pub async fn bump_frecent(
        &self,
        item: Uuid,
    ) -> anyhow::Result<()> {
        let body =
            postcard::to_allocvec(&BumpFrecentRequest { item })
                .unwrap();
        let bearer = self.bearer().await?;
        self.client
            .post(format!("{NECTAN_URL}/nodes/frecent/bump"))
            .body(body)
            .bearer_auth(bearer)
            .send()
            .await?
            .error_for_status()?;
        Ok(())
    }

    /// List frecent nodes.
    pub async fn list_frecent_nodes(
        &self,
    ) -> anyhow::Result<ListFrecentResponse> {
        trace!("Listing frecent nodes");
        let bearer = self.bearer().await?;
        let bytes = self
            .client
            .post(format!("{NECTAN_URL}/nodes/frecent"))
            .bearer_auth(bearer)
            .send()
            .await?
            .error_for_status()?
            .bytes()
            .await?;
        let r = postcard::from_bytes(&bytes)?;
        Ok(r)
    }
}

use crate::api::frecent::BumpFrecentRequest;
use crate::{api::frecent::ListFrecentResponse, client::CloudClient};
use uuid::Uuid;

impl CloudClient {
    /// Bump node frecent score.
    pub async fn bump_frecent(
        &self,
        item: Uuid,
    ) -> anyhow::Result<()> {
        self.post("nodes/frecent/bump", &BumpFrecentRequest { item })
            .await
    }

    pub async fn list_frecent_nodes(
        &self,
    ) -> anyhow::Result<ListFrecentResponse> {
        self.post("nodes/frecent", &()).await
    }
}

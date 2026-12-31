use crate::{api::Node, client::CloudClient};
use uuid::Uuid;

impl CloudClient {
    pub async fn get_node(
        &self,
        id: Uuid,
    ) -> anyhow::Result<Option<Node>> {
        self.database.get_node(id).await
    }

    pub(crate) fn purge_db(&self) -> anyhow::Result<()> {
        self.database.purge_tables()
    }

    pub(crate) fn create_db_tables(&self) -> anyhow::Result<()> {
        self.database.create_tables()
    }
}

use crate::{
    api::{
        Node,
        nodes::rename::{RenameNodeError, RenameNodeRequest},
    },
    client::CloudClient,
    filename::{FileName, PlainText},
};
use anyhow::Context;
use tracing::debug;

impl CloudClient {
    /// Rename node.
    pub async fn rename_node(
        &self,
        node: &Node,
        new_name: FileName<PlainText>,
    ) -> Result<(), RenameNodeError> {
        debug!("Renaming node.");
        let key = self
            .get_key(node.id)
            .await
            .context("Failed to unseal node.")?;

        let name_hash = new_name.hash(key.as_bytes());
        let Some(parent_id) = node.parent_id else {
            return Err(RenameNodeError::IsRoot);
        };

        if let Some(_node) =
            self.database.check_if_taken(parent_id, name_hash).await?
        {
            return Err(RenameNodeError::NameConflict);
        }

        let new_name = new_name.seal(node.id, &key.cipher());
        self.post::<_, ()>(
            "nodes/rename",
            &RenameNodeRequest {
                node: node.id,
                new_name: new_name.clone(),
                name_hash,
            },
        )
        .await?;

        self.or_sync(
            node.id,
            self.database.rename_node(node.id, new_name, name_hash),
        )
        .await;

        Ok(())
    }
}

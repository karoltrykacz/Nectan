use crate::{
    api::{
        NodeType,
        nodes::move_node::{MoveNodeError, MoveNodeRequest},
    },
    client::CloudClient,
    crypto::{Key, PlainKey},
};
use anyhow::Context;
use tracing::info;
use uuid::Uuid;

impl CloudClient {
    pub async fn move_node(
        &self,
        node: Uuid,
        destination: Uuid,
    ) -> Result<(), MoveNodeError> {
        let Ok(Some(dest_node_type)) =
            self.database.get_node_type(destination).await
        else {
            return Err(MoveNodeError::NotFound);
        };
        if dest_node_type != NodeType::Directory {
            return Err(MoveNodeError::DestinationNotDir);
        }

        let Ok(Some(node)) = self.database.get_node(node).await
        else {
            return Err(MoveNodeError::NotFound);
        };

        let Some(parent_id) = node.parent_id else {
            return Err(MoveNodeError::IsRoot);
        };

        let node_parent_cipher = self
            .get_cipher(parent_id)
            .await
            .context("Failed to get parent node cipher.")?;

        let node_cipher = self
            .get_cipher(node.id)
            .await
            .context("Failed to get node cipher.")?;

        let dest_key = self
            .get_key(destination)
            .await
            .context("Failed to get destination key.")?;

        let new_key = node
            .sealed_key
            .open(node.id, &node_parent_cipher)
            .context("Failed to open node sealed key.")?
            .seal(node.id, &dest_key.cipher());

        let name_hash_key =
            blake3::derive_key("name-hash", dest_key.as_bytes());
        let name_hash_key =
            Key::<PlainKey>::from_bytes(&name_hash_key).unwrap();

        let name_hash = node
            .sealed_name
            .open(node.id, &node_cipher)
            .context("Failed to open node sealed name.")?
            .hash(name_hash_key.as_bytes());

        if let Some(_node) = self
            .database
            .check_if_taken(destination, name_hash)
            .await?
        {
            return Err(MoveNodeError::NameConflict);
        }

        let r = MoveNodeRequest {
            node_id: node.id,
            new_parent: destination,
            new_key,
            name_hash,
        };

        self.post_with_error::<_, (), MoveNodeError>(
            "nodes/move",
            &r,
        )
        .await?;
        info!("Moved node.");

        self.or_sync_multiple(
            &vec![node.id, destination],
            self.database.move_node(
                node.id,
                destination,
                r.new_key.clone(),
                name_hash,
            ),
        )
        .await;

        Ok(())
    }
}

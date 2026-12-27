use std::borrow::Borrow;

use crate::api::nodes::delete::DeleteNodeRequest;
use crate::api::nodes::{NODES_BATCH, delete::TrashNodeRequest};
use crate::bounded_vec;
use crate::{bounded_vec::BoundedVec, client::CloudClient};
use tracing::{debug, info};
use uuid::Uuid;

impl CloudClient {
    /// Trash node.
    pub async fn trash_node(&self, node: Uuid) -> anyhow::Result<()> {
        debug!("Trashing [{node}]");
        self.post::<_, ()>(
            "nodes/trash",
            &TrashNodeRequest {
                nodes: bounded_vec![node],
            },
        )
        .await?;
        self.or_sync(node, self.database.trash_nodes(vec![node]))
            .await;
        info!("Trashed [{node}]");
        Ok(())
    }

    /// Trash nodes.
    pub async fn trash_nodes(
        &self,
        nodes: BoundedVec<Uuid, NODES_BATCH>,
    ) -> anyhow::Result<()> {
        debug!("Trashing multiple nodes.");
        let r = TrashNodeRequest { nodes };
        self.post::<_, ()>("nodes/trash", &r).await?;
        let nodes = r.nodes.as_slice();
        self.or_sync_multiple(
            nodes,
            self.database.trash_nodes(nodes.to_vec()),
        )
        .await;
        info!("Trashed multiple nodes.");
        Ok(())
    }

    /// Permanently delete node.
    ///
    /// This may take substantially more time as the server waits for objects to be actually deleted.
    pub async fn delete_node(
        &self,
        node: Uuid,
    ) -> anyhow::Result<()> {
        debug!("Deleting [{node}]");
        self.post::<_, ()>(
            "nodes/delete",
            &DeleteNodeRequest {
                nodes: bounded_vec![node],
            },
        )
        .await?;
        self.or_sync(node, self.database.delete_nodes(vec![node]))
            .await;
        info!("Deleted [{node}]");
        Ok(())
    }

    /// Permanently delete nodes.
    ///
    /// This may take substantially more time as the server waits for objects to be actually deleted.
    pub async fn delete_nodes(
        &self,
        nodes: impl IntoIterator<Item: Borrow<Uuid>>,
    ) -> anyhow::Result<()> {
        debug!("Deleting multiple nodes.");
        let mut nodes = nodes.into_iter().map(|n| *n.borrow());
        loop {
            let chunk: Vec<Uuid> =
                nodes.by_ref().take(NODES_BATCH).collect();
            if chunk.is_empty() {
                return Ok(());
            }
            debug!("Deleting batch of {} nodes.", chunk.len());
            let r = DeleteNodeRequest {
                nodes: BoundedVec::try_from_vec(chunk)?,
            };
            self.post::<_, ()>("nodes/delete", &r).await?;
            let nodes = r.nodes.as_slice();
            info!("Deleting batch of {} nodes.", nodes.len());
            self.or_sync_multiple(
                &nodes,
                self.database.delete_nodes(nodes.to_vec()),
            )
            .await;
        }
    }
}

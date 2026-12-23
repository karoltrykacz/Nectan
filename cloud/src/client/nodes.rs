//! Cloud Client Node Operations.

use std::borrow::Borrow;

use crate::api::node_operations::NODES_BATCH;
use crate::bounded_vec;
use crate::{
    api::{
        CreateDirectoryRequest, ListDirRequest, ListDirResponse,
        Node, NodeType,
        node_operations::{
            DeleteNodeRequest, MoveNodeRequest, RenameNodeRequest,
            TrashNodeRequest,
        },
    },
    bounded_vec::BoundedVec,
    client::CloudClient,
    crypto::{Key, PlainKey},
    filename::{FileName, PlainText},
};
use anyhow::Context;
use tracing::{debug, error, info, trace, warn};
use uuid::Uuid;

pub enum UploadStatus {
    Initializing,
    Uploading,
    Error(String),
}

pub enum Upload {
    Initializing,
    Uploading,
    Error(String),
}

impl UploadStatus {
    // pub fn as_str(&self) -> String {
    //     match self {
    //         Self::Initializing => "Initializing",
    //     }
    // }
}

impl CloudClient {
    /// TODO write errors.
    /// Create new directory.
    pub async fn create_dir(
        &self,
        parent_id: Uuid,
        name: impl Into<String>,
    ) -> anyhow::Result<Node> {
        debug!("Creating directory.");
        let name = FileName::<PlainText>::new(name)?;

        // Create new random key.
        // Data encryption key is used to encrypt directory name and optional metadata.
        let key = Key::<PlainKey>::generate();

        let r = self.obtain_nonce().await?;
        let node_id = r.nonce;
        let parent_key = self.get_key(parent_id).await?;
        let parent_cipher = parent_key.cipher();

        // Create keyed hash using derived secret from parent dir stable data encryption key.
        let name_hash_key = blake3::derive_key(
            "name-hash-secret",
            parent_key.as_bytes(),
        );
        let name_hash = name.hash(&name_hash_key);

        if let Some(already_existing) =
            self.database.check_if_taken(parent_id, name_hash).await?
        {
            warn!("Directory already exists.");
            return Ok(already_existing);
        }

        // Seal directory name with DEK.
        let sealed_name = name.seal(node_id, &key.cipher());

        // Seal directory DEK with parent directory DEK.
        let sealed_key = key.seal(node_id, &parent_cipher);

        let node = Node {
            id: node_id,
            name_hash,
            parent_id: Some(parent_id),
            node_type: NodeType::Directory,
            sealed_name,
            sealed_key,
            owner: self.user_id,
            epoch: 0,
            size: 0,
            deleted_at: None,
        };

        let r = CreateDirectoryRequest {
            node,
            auth_hash: r.hash,
        };

        // Finally send prepared folder to the server.
        self.post::<_, Node>("nodes/create_dir", &r).await?;

        self.or_sync(node_id, self.database.insert_node(&r.node))
            .await;

        info!("Created directory [{name}]");

        Ok(r.node)
    }

    /// Move node.
    ///
    /// Rewraps node data encryption key and changes node parent id.
    ///
    /// Destination is new node cipher.
    pub async fn move_node(
        &self,
        node: &Node,
        destination: Uuid,
    ) -> anyhow::Result<()> {
        let old_parent =
            node.parent_id.context("Cannot move root node.")?;

        let old_parent_cipher = self.get_cipher(old_parent).await?;
        let destination_cipher = self.get_cipher(destination).await?;

        // Open sealed key.
        // And reseal using new key.
        let new_key = node
            .sealed_key
            .open(node.id, &old_parent_cipher)?
            .seal(node.id, &destination_cipher);

        let r = MoveNodeRequest {
            node_id: node.id,
            new_parent: destination,
            new_key,
        };

        self.post::<_, ()>("nodes/move", &r).await?;
        // TODO OR SYNC

        info!("Moved node.");
        Ok(())
    }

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

    /// Trash node.
    pub async fn trash_nodes(
        &self,
        nodes: bounded_vec::BoundedVec<Uuid, NODES_BATCH>,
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

    /// Rename node.
    pub async fn rename_node(
        &self,
        node: Uuid,
        new_name: FileName<PlainText>,
    ) -> anyhow::Result<()> {
        debug!("Renaming node.");
        let key = self.get_key(node).await?;
        let name_hash = new_name.hash(key.as_bytes());
        let new_name = new_name.seal(node, &key.cipher());
        let () = self
            .post(
                "nodes/rename",
                &RenameNodeRequest {
                    node,
                    new_name: new_name.clone(),
                    name_hash,
                },
            )
            .await?;
        self.or_sync(
            node,
            self.database.rename_node(node, new_name, name_hash),
        )
        .await;
        Ok(())
    }

    /// List directory.
    #[must_use]
    pub async fn list_dir(
        &self,
        root: Uuid,
    ) -> anyhow::Result<ListDirResponse> {
        debug!("Listing dir.");
        let r = self
            .post("nodes/list_dir", &ListDirRequest { root })
            .await?;
        // TODO Update nodes in db.

        Ok(r)
    }

    /// Helper to list root directory.
    #[must_use]
    pub async fn list_root_dir(
        &self,
    ) -> anyhow::Result<ListDirResponse> {
        let r = self.list_dir(self.root_node_id).await?;
        // TODO Update nodes in db.
        Ok(r)
    }
}

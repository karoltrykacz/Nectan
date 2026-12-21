//! Cloud Client Node Operations.

use crate::{
    api::{
        CreateDirectoryRequest, DeleteNodeRequest, ListDirRequest,
        ListDirResponse, Node, NodeType,
        node_operations::{
            MoveNodeRequest, RenameNodeRequest, RenameNodeResponse,
        },
    },
    client::{CloudClient, kms::KmsError},
    crypto::{Key, PlainKey},
    filename::{FileName, PlainText},
};
use anyhow::Context;
use thiserror::Error;
use tracing::info;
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
        name: FileName<PlainText>,
    ) -> anyhow::Result<Node> {
        info!("Creating directory [{name}]");

        let r = self.prepare_id().await?;

        // Create new random key.
        // Data encryption key is used to encrypt directory name and optional metadata.
        let key = Key::<PlainKey>::generate();

        // Seal directory name with DEK.
        let sealed_name = name.seal(r.id, &key.cipher());

        // Seal directory DEK with parent directory DEK.
        let parent_cipher = self.get_cipher(parent_id).await?;
        let sealed_key = key.seal(r.id, &parent_cipher);

        // Create keyed hash.
        let name_hash = name.hash(key.as_bytes());

        let node = Node {
            id: r.id,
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

        // Finally send prepared folder to the server.
        let old_node = self
            .post::<_, Node>(
                "nodes/create_dir",
                &CreateDirectoryRequest {
                    node,
                    auth_hash: r.hash,
                },
            )
            .await?;
        info!("Created directory [{name}]");
        Ok(old_node)
    }

    /// Move node.
    /// Rewraps node data encryption key.
    pub async fn move_node(
        &self,
        node: &Node,
        destination: Uuid,
    ) -> anyhow::Result<()> {
        let node_cipher = self.get_cipher(node.id).await?;
        let destination_node_cipher =
            self.get_cipher(destination).await?;

        let new_name = node
            .sealed_name
            // Open sealed name.
            .open(node.id, &node_cipher)?
            // And seal using new key.
            .seal(destination, &destination_node_cipher);

        let new_key = node
            .sealed_key
            // Open sealed key.
            .open(node.id, &node_cipher)?
            // And seal using new key.
            .seal(destination, &destination_node_cipher);

        let r = MoveNodeRequest {
            node_id: node.id,
            new_parent: destination,
            new_name,
            new_key,
        };

        self.post::<_, ()>("nodes/move", &r).await?;
        info!("Moved node.");
        Ok(())
    }

    /// Delete node.
    pub async fn delete_node(
        &self,
        root: Uuid,
    ) -> anyhow::Result<()> {
        info!("Deleting [{root}]");
        self.post::<_, ()>(
            "nodes/delete",
            &DeleteNodeRequest { root },
        )
        .await?;
        info!("Deleted [{root}]");
        Ok(())
    }

    pub async fn delete_many(
        &self,
        nodes: Vec<Uuid>,
    ) -> anyhow::Result<()> {
        // Call delete repeadetly...
        Ok(())
    }

    /// Rename node.
    pub async fn rename_node(
        &self,
        node: Uuid,
        new_name: FileName<PlainText>,
    ) -> anyhow::Result<RenameNodeResponse> {
        let key = self.get_key(node).await?;
        let name_hash = new_name.hash(key.as_bytes());
        let new_name = new_name.seal(node, &key.cipher());
        self.post::<_, _>(
            "nodes/rename",
            &RenameNodeRequest {
                node,
                new_name,
                name_hash,
            },
        )
        .await
    }

    /// List directory.
    pub async fn list_dir(
        &self,
        root: Uuid,
    ) -> anyhow::Result<ListDirResponse> {
        self.post("nodes/list_dir", &ListDirRequest { root }).await
    }

    /// Helper to list root directory.
    pub async fn list_root_dir(
        &self,
    ) -> anyhow::Result<ListDirResponse> {
        self.list_dir(self.root_node_id).await
    }
}

pub mod copy;
pub mod delete;
pub mod move_node;
pub mod rename;

use crate::api::Node;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const NODES_BATCH: usize = 4096;

#[derive(Debug, Serialize, Deserialize)]
pub struct FetchEpoch {
    pub node: Uuid,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ListRecursiveRequest {
    pub node_id: Uuid,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct FetchPathRequest {
    pub node: Uuid,
}

#[derive(Serialize, Deserialize)]
pub struct ListRecursiveResponse {
    pub node: Node,
    /// The hierarchy of children is flattened.
    /// Tree must be rebuilt on client side.
    pub children: Vec<Node>,
}

#[derive(Debug, Serialize, Deserialize, thiserror::Error)]
pub enum InsertNodeError {
    #[error("Parent node not found.")]
    ParentNotFound,
    #[error("Parent node belongs to a different owner.")]
    NotOwner,
    #[error("Parent node is not a folder.")]
    ParentNotFolder,
    #[error("A node with this id already exists.")]
    IdExists,
    #[error("Only user creation can insert a root node.")]
    RootNotAllowed,
    #[error("Not a directory.")]
    NotADirectory,
    #[error("Not a file.")]
    NotAFile,
    #[error("Node with that name already exists.")]
    NameConflict,
    #[error(transparent)]
    #[serde(skip)]
    Other(#[from] anyhow::Error),
}

use crate::{
    api::Node,
    crypto::{Key, SealedKey},
    filename::{FileName, SealedName},
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Serialize, Deserialize)]
pub struct FetchEpoch {
    pub node: Uuid,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct RenameNodeRequest {
    pub node: Uuid,
    pub new_name: FileName<SealedName>,
    /// Keyed hash of plaintext filename.
    pub name_hash: blake3::Hash,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct RenameNodeResponse {
    pub old_node: Node,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct MoveNodeRequest {
    pub node_id: Uuid,
    /// New parent of moved node
    pub new_parent: Uuid,
    /// Moving node will require rewrapping its key and name.
    pub new_name: FileName<SealedName>,
    pub new_key: Key<SealedKey>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ListRecursiveRequest {
    pub node_id: Uuid,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct FetchPathRequest {
    pub node: Uuid,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ListRecursiveResponse {
    pub node: Node,
    /// The hierarchy of children is flattened.
    /// Tree must be rebuilt on client side.
    pub children: Vec<Node>,
}

#[derive(Debug, thiserror::Error)]
pub enum MoveError {
    #[error("Node not found.")]
    NotFound,
    #[error("Target parent not found.")]
    ParentNotFound,
    #[error("Target parent is not a folder.")]
    ParentNotFolder,
    #[error("Cannot move the root node.")]
    IsRoot,
    #[error("Cannot move a folder into itself or its own subtree.")]
    Cycle,
    #[cfg(feature = "sqlx")]
    #[error(transparent)]
    Db(#[from] sqlx::Error),
}

#[derive(Debug, thiserror::Error)]
pub enum InsertError {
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
    /// User tries to insert file node as directory node
    NotADirectory,
    #[error("Not a file.")]
    /// User tries to insert file node as directory node
    NotAFile,
    #[cfg(feature = "sqlx")]
    #[error(transparent)]
    Db(#[from] sqlx::Error),
}

#[derive(Debug, thiserror::Error)]
pub enum DeleteError {
    #[error("Node not found.")]
    NotFound,
    #[error("Root node cannot be deleted.")]
    IsRoot,
    #[error("Node changed during delete, please retry.")]
    Conflict,
    #[cfg(feature = "sqlx")]
    #[error(transparent)]
    Db(#[from] sqlx::Error),
}

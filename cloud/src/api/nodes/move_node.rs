use crate::crypto::{Key, SealedKey};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Moving node requires to rewrap node key and name hash.
#[derive(Debug, Serialize, Deserialize)]
pub struct MoveNodeRequest {
    pub node_id: Uuid,
    /// New parent of moved node.
    pub new_parent: Uuid,
    /// New key.
    pub new_key: Key<SealedKey>,
    /// New namehash.
    pub name_hash: blake3::Hash,
}

#[derive(Debug, Serialize, Deserialize, thiserror::Error)]
pub enum MoveNodeError {
    #[error("Node not found.")]
    NotFound,
    #[error("Destination must be a directory.")]
    DestinationNotDir,
    #[error("Target parent not found.")]
    ParentNotFound,
    #[error("Target parent is not a folder.")]
    ParentNotFolder,
    #[error("Cannot move the root node.")]
    IsRoot,
    #[error("Cannot move a folder into itself or its own subtree.")]
    Cycle,
    #[error("Destination already contains node with that name.")]
    NameConflict,
    #[error(transparent)]
    #[serde(skip)]
    Other(#[from] anyhow::Error),
}

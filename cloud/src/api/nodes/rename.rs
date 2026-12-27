use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::filename::{FileName, SealedName};

#[derive(Debug, Serialize, Deserialize)]
pub struct RenameNodeRequest {
    pub node: Uuid,
    pub new_name: FileName<SealedName>,
    /// Keyed hash of plaintext filename.
    pub name_hash: blake3::Hash,
}

#[derive(Debug, Serialize, Deserialize, thiserror::Error)]
pub enum RenameNodeError {
    #[error("Node not found.")]
    NotFound,
    #[error("Root node cannot be renamed.")]
    IsRoot,
    #[error("Parent changed, please resync and retry.")]
    Conflict,
    #[error("A node with that name already exists.")]
    NameConflict,
    #[error(transparent)]
    #[serde(skip)]
    Other(#[from] anyhow::Error),
}

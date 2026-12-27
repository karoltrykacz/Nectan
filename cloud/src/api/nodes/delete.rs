use crate::bounded_vec::BoundedVec;

use crate::api::nodes::NODES_BATCH;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Serialize, Deserialize)]
pub struct DeleteNodeRequest {
    pub nodes: BoundedVec<Uuid, NODES_BATCH>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct TrashNodeRequest {
    pub nodes: BoundedVec<Uuid, NODES_BATCH>,
}

#[derive(Debug, Serialize, thiserror::Error)]
pub enum DeleteNodeError {
    #[error("Node not found.")]
    NotFound,
    #[error("Root node cannot be deleted.")]
    IsRoot,
    #[error(transparent)]
    #[serde(skip)]
    Other(#[from] anyhow::Error),
}

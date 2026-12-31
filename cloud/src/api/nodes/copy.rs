use crate::{
    api::{Node, nodes::NODES_BATCH},
    bounded_vec::BoundedVec,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CopyNode {
    pub source_id: Uuid,
    pub node: Node,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CopyNodeRequest {
    pub source: Uuid,
    pub destination: Uuid,
    pub nodes: BoundedVec<CopyNode, NODES_BATCH, 1>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CopyNodeResponse {
    pub nodes: BoundedVec<Node, NODES_BATCH, 1>,
}

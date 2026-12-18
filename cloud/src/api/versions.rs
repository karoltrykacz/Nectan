use crate::crypto::SealedHash;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeVersion {
    pub version_id: Uuid,
    pub node_id: Uuid,
    pub sealed_hash: SealedHash,
    pub size: i64,
    pub created_at: DateTime<Utc>,
}

/// # Response
/// `NodeVersion`
#[derive(Debug, Clone, Serialize)]
pub struct FetchLatestVersionRequest {
    pub node: Uuid,
}

/// # Response
/// `Vec<NodeVersion>`
#[derive(Debug, Clone, Serialize)]
pub struct FetchAllVersionsRequest {
    pub node: Uuid,
}

/// # Deletes
/// Prunes all previous versions, leaving current version intact.
#[derive(Debug, Clone, Serialize)]
pub struct PruneVersionsRequest {
    pub node: Uuid,
}

/// # Deletes
/// Deletes provided version.
#[derive(Debug, Clone, Serialize)]
pub struct DeleteVersionRequest {
    pub node: Uuid,
    pub version: Uuid,
}

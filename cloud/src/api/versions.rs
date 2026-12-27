use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeVersion {
    pub version_id: Uuid,
    pub node_id: Uuid,
    /// Keyed hash of plaintext data.
    pub hash: blake3::Hash,
    pub size: i64,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct FetchLatestVersionRequest {
    pub node: Uuid,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct FetchAllVersionsRequest {
    pub node: Uuid,
}

/// Prunes all previous versions, leaving current version intact.
#[derive(Debug, Deserialize, Serialize)]
pub struct PruneVersionsRequest {
    pub node: Uuid,
}

/// Deletes provided version.
#[derive(Debug, Deserialize, Serialize)]
pub struct DeleteVersionRequest {
    pub node: Uuid,
    pub version: Uuid,
}

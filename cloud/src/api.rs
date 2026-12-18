pub mod activity_log;
pub mod authentication;
pub mod common;
pub mod events;
pub mod frecent;
pub mod links;
pub mod node_operations;
pub mod stars;
pub mod user;
pub mod versions;

use crate::bounded_vec::{BoundedVec, ExceededMaxCapacity};
use crate::crypto::{Key, SealedKey};
use crate::filename::{FileName, SealedName};
use anyhow::Context;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, Utc};
use ed25519_dalek::VerifyingKey;
use serde::{Deserialize, Serialize};
use serde_with::serde_as;
use std::fmt;
use std::time::Duration;
use uuid::Uuid;

pub const NECTAN_URL: &'static str = "http://localhost:3333";

/// Auth token parameters.
pub const AUTH_TTL: Duration = Duration::from_hours(4);
pub const EARLY_AUTH_TTL: Duration = Duration::from_hours(3);

/// Upload parameters.
/// Miniumum size of part in multi part upload.
pub const MIN_PART_SIZE: u64 = 32 * 1024 * 1024;
/// Maximum size of part in multi part upload.
pub const MAX_PART_SIZE: u64 = 1024 * 1024 * 1024;
/// Targeted amount of parts.
pub const TARGET_PARTS: u64 = 32;

/// Calculates upload part size.
pub fn part_size(len: impl Into<u64>) -> u64 {
    let len: u64 = len.into();
    len.div_ceil(TARGET_PARTS)
        .clamp(MIN_PART_SIZE, MAX_PART_SIZE)
}

/// Calculates number of parts for a given size.
pub fn part_count(len: impl Into<u64>) -> u64 {
    let len: u64 = len.into();
    len.div_ceil(part_size(len)).max(1)
}

#[derive(Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "sqlx", derive(sqlx::FromRow))]
pub struct Node {
    pub id: Uuid,
    pub parent_id: Option<Uuid>,
    pub node_type: NodeType,
    pub sealed_key: Key<SealedKey>,
    pub sealed_name: FileName<SealedName>,
    pub size: u64,
    pub owner: VerifyingKey,
    pub epoch: i16,
    pub deleted_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct AckUploadRequest {
    pub node: Node,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PresignPartRequest {
    pub node: Uuid,
    pub upload_id: String,
    pub part_number: u32,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct CompleteMultipartUploadRequest {
    pub node: Node,
    pub upload_id: String,
    pub etags: BoundedVec<String, 5_000>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PutFileRequest {
    pub content_length: u64,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PutFileResponse<K> {
    pub file_id: Uuid,
    pub kind: K,
}

/// Single part upload.
#[derive(Debug, Serialize, Deserialize)]
pub struct SinglePart {
    pub url: String,
}

/// Multipart upload.
#[derive(Debug, Serialize, Deserialize)]
pub struct Multipart {
    pub upload_id: String,
}

/// What the endpoint actually returns.
#[derive(Debug, Serialize, Deserialize)]
pub enum PutResponse {
    Single(PutFileResponse<SinglePart>),
    Multipart(PutFileResponse<Multipart>),
}

impl fmt::Debug for Node {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Node")
            .field("id", &self.id)
            .field("parent_id", &self.parent_id)
            .field("node_type", &self.node_type)
            .field("sealed_key", &"<sealed-key>")
            .field("sealed_name", &self.sealed_name)
            .field(
                "owner",
                &URL_SAFE_NO_PAD.encode(self.owner.as_bytes()),
            )
            .finish()
    }
}

#[cfg_attr(feature = "sqlx", derive(sqlx::Type))]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize,
)]
#[repr(i16)]
pub enum NodeType {
    Directory = 0,
    File = 1,
}

/// Get file
#[derive(Debug, Serialize, Deserialize)]
pub struct GetFileRequest {
    pub node: Uuid,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct GetFileResponse {
    pub url: String,
    pub node: Node,
}

#[serde_as]
#[derive(Debug, Serialize, Deserialize)]
pub struct CreateDirectoryRequest {
    pub node: Node,
    /// Authorization hash.
    pub auth_hash: blake3::Hash,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ListDirRequest {
    pub root: Uuid,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct EpochsModel {
    pub inner: BoundedVec<(Uuid, i16), 500_000>,
}

impl EpochsModel {
    pub fn empty() -> Self {
        Self {
            inner: BoundedVec::new(),
        }
    }

    pub fn from_nodes<'a>(
        nodes: impl IntoIterator<Item = &'a Node>,
    ) -> Result<Self, ExceededMaxCapacity> {
        let vec: Vec<(Uuid, i16)> =
            nodes.into_iter().map(|n| (n.id, 0)).collect();

        Ok(Self {
            inner: BoundedVec::try_from_vec(vec)?,
        })
    }

    pub fn from_dirs<'a>(
        dirs: impl IntoIterator<Item = (&'a Node, i16)>,
    ) -> Result<Self, ExceededMaxCapacity> {
        let vec: Vec<(Uuid, i16)> = dirs
            .into_iter()
            .filter(|(n, _)| n.node_type == NodeType::Directory)
            .map(|(n, epoch)| (n.id, epoch))
            .collect();

        Ok(Self {
            inner: BoundedVec::try_from_vec(vec)?,
        })
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ListDirResponse {
    pub root: Node,
    pub children: Vec<Node>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct DeleteNodeRequest {
    pub root: Uuid,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PrepareIdResponse {
    pub id: Uuid,
    /// Keyed hash of id.
    pub hash: blake3::Hash,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct SyncDirRequest {
    pub epoch: i16,
    pub dir_id: Uuid,
}

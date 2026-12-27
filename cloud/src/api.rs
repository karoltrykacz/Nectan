pub mod activity_log;
pub mod authentication;
pub mod common;
pub mod events;
pub mod frecent;
pub mod links;
pub mod nodes;
pub mod stars;
pub mod uploads;
pub mod user;
pub mod versions;

use crate::bounded_vec::{BoundedVec, ExceededMaxCapacity};
use crate::crypto::{Key, SealedKey};
use crate::filename::{FileName, SealedName};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, Utc};
use ed25519_dalek::VerifyingKey;
use serde::{Deserialize, Serialize};
use serde_with::serde_as;
use std::fmt;
use uuid::Uuid;

pub const NECTAN_URL: &'static str = "http://localhost:3333";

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
    pub epoch: i32,
    /// Keyed hash of filename.
    pub name_hash: blake3::Hash,
    pub deleted_at: Option<DateTime<Utc>>,
}

impl fmt::Debug for Node {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Node")
            .field("id", &self.id)
            .field("parent_id", &self.parent_id)
            .field("node_type", &self.node_type)
            .field(
                "sealed_key",
                &URL_SAFE_NO_PAD.encode(self.sealed_key.as_bytes()),
            )
            .field("sealed_name", &self.sealed_name)
            .field("name_hash", &self.name_hash)
            .field("deleted_at", &self.deleted_at)
            .field("epoch", &self.epoch)
            .field("size", &self.size)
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
    pub inner: BoundedVec<(Uuid, i32), 500_000>,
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
        let vec: Vec<(Uuid, i32)> =
            nodes.into_iter().map(|n| (n.id, 0)).collect();

        Ok(Self {
            inner: BoundedVec::try_from_vec(vec)?,
        })
    }

    pub fn from_dirs<'a>(
        dirs: impl IntoIterator<Item = (&'a Node, i32)>,
    ) -> Result<Self, ExceededMaxCapacity> {
        let vec: Vec<(Uuid, i32)> = dirs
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

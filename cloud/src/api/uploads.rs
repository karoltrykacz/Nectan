use std::time::Duration;

use crate::{
    api::{Node, versions::NodeVersion},
    bounded_vec::BoundedVec,
    crypto::{CHUNK_LEN, Key, SealedKey},
    filename::{FileName, SealedName},
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Upload parameters.
/// Miniumum size of part in multi part upload.
pub const MIN_PART_SIZE: u64 = 8 * 1024 * 1024;
/// Maximum size of part in multi part upload.
pub const MAX_PART_SIZE: u64 = 1024 * 1024 * 1024;
/// Targeted amount of parts.
pub const TARGET_PARTS: u64 = 32;

/// Calculates upload part size.
pub fn part_size(len: impl Into<u64>) -> u64 {
    let len: u64 = len.into();
    len.div_ceil(TARGET_PARTS)
        .clamp(MIN_PART_SIZE, MAX_PART_SIZE)
        .div_ceil(CHUNK_LEN)
        * CHUNK_LEN
}

/// Calculates number of parts for a given size.
pub fn part_count(len: impl Into<u64>) -> u64 {
    let len: u64 = len.into();
    len.div_ceil(part_size(len)).max(1)
}

/// Start uploading file.
#[derive(Debug, Serialize, Deserialize)]
pub struct StartUploadRequest {
    pub content_length: u64,
    pub parent_id: Uuid,
    pub node_id: Option<Uuid>,
}

/// Start uploading file response.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum UploadInfo {
    SinglePart {
        node_id: Uuid,
        version_id: Uuid,
        url: String,
    },
    Multipart {
        node_id: Uuid,
        version_id: Uuid,
        upload_id: String,
    },
}

impl UploadInfo {
    pub fn node_id(&self) -> Uuid {
        match self {
            UploadInfo::SinglePart { node_id, .. } => *node_id,
            UploadInfo::Multipart { node_id, .. } => *node_id,
        }
    }
    pub fn version_id(&self) -> Uuid {
        match self {
            UploadInfo::SinglePart { version_id, .. } => *version_id,
            UploadInfo::Multipart { version_id, .. } => *version_id,
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PresignPartRequest {
    pub node: Uuid,
    pub version_id: Uuid,
    pub upload_id: String,
    pub part_number: u32,
}

/// Completes uploading.
#[derive(Debug, Serialize, Deserialize)]
pub struct CompleteUploadRequest {
    pub node_id: Uuid,
    pub version_id: Uuid,
    pub kind: CompleteUploadKind,
    pub upload_as: UploadAs,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct CompletedUploadResponse {
    node: Node,
    version: NodeVersion,
}

#[derive(Debug, Serialize, Deserialize)]
pub enum UploadAs {
    NewVersion,
    NewNode {
        parent_id: Uuid,
        name_hash: blake3::Hash,
        sealed_key: Key<SealedKey>,
        sealed_name: FileName<SealedName>,
    },
}

#[derive(Debug, Serialize, Deserialize)]
pub enum CompleteUploadKind {
    SinglePart,
    Multipart {
        upload_id: String,
        etags: BoundedVec<String, 5_000>,
    },
}

/// Download.
#[derive(Debug, Serialize, Deserialize)]
pub struct DownloadRequest {
    pub node: Uuid,
    /// If `None`, downloads latest version.
    /// Otherwise downloads specific version.
    pub version_id: Option<Uuid>,
}

/// Download response.
#[derive(Debug, Serialize, Deserialize)]
pub struct DownloadResponse {
    pub url: String,
    pub node: Node,
    pub version: NodeVersion,
    pub link_ttl: Duration,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn part_offsets_are_chunk_aligned() {
        for len in [
            MIN_PART_SIZE,
            MIN_PART_SIZE + 1,
            300_000_001,
            MAX_PART_SIZE * 3 + 17,
        ] {
            let size = part_size(len);
            assert_eq!(size % CHUNK_LEN, 0);

            for nth in 1..part_count(len) {
                assert_eq!((nth * size) % CHUNK_LEN, 0);
            }
        }
    }
}

use std::time::Duration;

use crate::{
    api::{Node, versions::NodeVersion},
    bounded_vec::BoundedVec,
    crypto::SealedHash,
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
    pub last_known_parent_epoch: i16,
}

/// Start uploading file response.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum StartUploadResponse {
    SinglePart { node_id: Uuid, url: String },
    Multipart { node_id: Uuid, upload_id: String },
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PresignPartRequest {
    pub node: Uuid,
    pub upload_id: String,
    pub part_number: u32,
}

// Upload completion.
#[derive(Debug, Serialize, Deserialize)]
pub struct CompleteUploadRequest {
    pub node: Node,
    /// Last known parent epoch is used to ensure,
    /// uniquness of the filename.
    pub last_known_parent_epoch: i16,
    pub as_new_version: bool,
    pub kind: CompleteUploadKind,
}

#[derive(Debug, Serialize, Deserialize)]
pub enum CompleteUploadKind {
    SinglePart {
        /// Keyed hash of plaintext data.
        hash: blake3::Hash,
    },
    Multipart {
        /// Keyed hash of plaintext data.
        hash: blake3::Hash,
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

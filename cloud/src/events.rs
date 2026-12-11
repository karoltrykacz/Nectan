use crate::api::Node;
use anyhow::Result;
use bytes::Bytes;
use serde::{Deserialize, Serialize, de::DeserializeOwned};

pub const LIVE_EVENTS_AUTH_TAG: &[u8] =
    b"nectan-cloud-live-events-auth-v1";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum LiveEvent {
    /// Nodes
    NodeDeleted,
    NodeCreated,
    NodeRenamed,
    NodeMoved,
    /// Links
    LinkCreated,
    LinkDeleted,
    AllLinksDeleted,
    /// Live uploading progress
    NewUpload(Node),
    Uploading(u64),
    UploadingFinished(Node),
    /// Control messages
    Ok,
}

pub trait PostcardBytes: Sized {
    fn from_bytes(bytes: &[u8]) -> Result<Self>;
    fn to_bytes(&self) -> Result<Bytes>;
}

impl<M: Serialize + DeserializeOwned> PostcardBytes for M {
    fn from_bytes(bytes: &[u8]) -> Result<Self> {
        Ok(postcard::from_bytes(bytes)?)
    }

    fn to_bytes(&self) -> Result<Bytes> {
        Ok(Bytes::from(postcard::to_allocvec(self)?))
    }
}

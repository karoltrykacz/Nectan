use crate::api::Node;
use serde::{Deserialize, Serialize};

pub const LIVE_EVENTS_AUTH_TAG: &[u8] =
    b"nectan-cloud-live-events-auth-v1";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum LiveEvent {
    Connected,
    /// Node operations.
    NodeDeleted,
    NodeCreated,
    NodeRenamed,
    NodeMoved,
    /// Links.
    LinkCreated,
    LinkDeleted,
    AllLinksDeleted,
    /// Live uploading progress.
    NewUpload(Node),
    Uploading(u64),
    UploadingFinished(Node),
    /// Control messages, context dependent.
    Ok,
}

use crate::{
    api::Node,
    client::kms::KmsError,
    crypto::{Key, SealedKey},
};
use chrono::{DateTime, Utc};
use email_address::EmailAddress;
use serde::{Deserialize, Serialize};
use serde_with::{Bytes, serde_as};
use uuid::Uuid;

/// Ciphertext lenght.
pub const ML_KEM_1024_CT_LEN: usize =
    size_of::<ml_kem::ml_kem_1024::Ciphertext>();

#[serde_as]
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SharedNode {
    pub node: Node,
    pub sent_from: EmailAddress,
    pub sent_to: EmailAddress,
    pub sent_at: DateTime<Utc>,
    #[serde_as(as = "Bytes")]
    pub ct: [u8; ML_KEM_1024_CT_LEN],
    pub sealed_node_key: Key<SealedKey>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct SharedPathRequest {
    pub root: Uuid,
    pub node: Uuid,
}

#[serde_as]
#[derive(Debug, Serialize, Deserialize)]
pub struct ShareNodePayload {
    pub node_id: Uuid,
    pub share_to: EmailAddress,
    #[serde_as(as = "Bytes")]
    pub ct: [u8; ML_KEM_1024_CT_LEN],
    pub sealed_node_key: Key<SealedKey>,
}

#[derive(Debug, Serialize, Deserialize, thiserror::Error)]
pub enum ShareNodeError {
    #[error("Node not found.")]
    NodeNotFound,
    #[error("Root node cannot be shared.")]
    IsRoot,
    #[error(
        "Recipent is not registered in Nectan or has private inbox."
    )]
    RecipentNotFound,
    #[error("Recipient inbox is full.")]
    InboxFull,
    #[error("Cannot share a node to yourself.")]
    CannotShareToSelf,
    #[error(transparent)]
    #[serde(skip)]
    Other(#[from] anyhow::Error),
}

impl From<KmsError> for ShareNodeError {
    fn from(err: KmsError) -> Self {
        match err {
            KmsError::NotFound => Self::NodeNotFound,
            e => Self::Other(e.into()),
        }
    }
}

use crate::{
    comment::Comment,
    crypto::{Key, SALT_LEN, SealedKey},
    link_uuid::LinkUuid,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, Utc};
use ed25519_dalek::VerifyingKey;
use serde::{Deserialize, Serialize};
use serde_with::serde_as;
use std::fmt;
use uuid::Uuid;

#[serde_as]
#[derive(Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "sqlx", derive(sqlx::FromRow))]
pub struct PasswordProtection {
    pub auth_key: [u8; 32],
    pub salt: [u8; SALT_LEN],
    pub sealed_key: Key<SealedKey>,
}

#[serde_as]
#[derive(Clone, Serialize, Deserialize)]
pub struct NodeLink {
    pub link_id: LinkUuid,
    pub owner: VerifyingKey,
    pub node_id: Uuid,
    pub created_at: DateTime<Utc>,
    pub expires_at: Option<DateTime<Utc>>,
    pub password_protection: Option<PasswordProtection>,
    pub comment: Option<Comment>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateLinkRequest {
    /// Node id
    pub root: Uuid,
    /// If it's None, link will be alive until the node is deleted or trashed.
    pub expire_at: Option<DateTime<Utc>>,
    pub password_protection: Option<PasswordProtection>,
    pub comment: Option<Comment>,
}

impl fmt::Debug for PasswordProtection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PasswordProtection")
            .field("auth_key", &"<redacted>")
            .field("salt", &URL_SAFE_NO_PAD.encode(self.salt))
            .field(
                "sealed_key",
                &URL_SAFE_NO_PAD.encode(self.sealed_key.as_bytes()),
            )
            .finish()
    }
}

impl fmt::Debug for NodeLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NodeLink")
            .field("link_id", &self.link_id.uuid())
            .field("<derived region>", &self.link_id.region())
            .field(
                "owner",
                &URL_SAFE_NO_PAD.encode(self.owner.as_bytes()),
            )
            .field("node_id", &self.node_id)
            .field("created_at", &self.created_at)
            .field("expires_at", &self.expires_at)
            .field("comment", &self.comment)
            .field("password_protection", &self.password_protection)
            .finish()
    }
}

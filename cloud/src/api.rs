use crate::crypto::SEALED_KEY_LEN;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use ed25519_dalek::VerifyingKey;
use serde::{Deserialize, Serialize};
use serde_with::serde_as;
use std::fmt;
use std::time::Duration;
use uuid::Uuid;

pub const NECTAN_URL: &'static str = "http://localhost:3333";
pub const AUTH_TTL: Duration = Duration::from_hours(8);
pub const EARLY_AUTH_TTL: Duration = Duration::from_hours(7);

pub mod user {
    use ed25519_dalek::{
        Signature, Signer, SigningKey, VerifyingKey,
    };
    use email_address::EmailAddress;
    use serde::{Deserialize, Serialize};
    use serde_with::serde_as;

    use crate::{
        crypto::{SALT_LEN, SEALED_KEY_LEN},
        region::Region,
    };
    #[serde_as]
    #[derive(Debug, Serialize, Deserialize)]
    pub struct RegisterUserPayload {
        pub user_id: VerifyingKey,
        pub email: EmailAddress,
        #[serde_as(as = "serde_with::Bytes")]
        pub sealed_master_key: [u8; SEALED_KEY_LEN],
        pub salt: [u8; SALT_LEN],
        /// Preffered region of client
        pub region: Region,
    }

    #[derive(Debug, Serialize, Deserialize)]
    pub struct RegisterUserRequest {
        pub payload: RegisterUserPayload,
        pub signature: Signature,
    }

    impl RegisterUserRequest {
        pub fn new(
            key: &SigningKey,
            payload: RegisterUserPayload,
        ) -> Self {
            let bytes = postcard::to_allocvec(&payload).unwrap();
            let signature = key.sign(&bytes);
            RegisterUserRequest { payload, signature }
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct AckUploadRequest {
    pub node: Node,
}

#[serde_as]
#[derive(Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "sqlx", derive(sqlx::FromRow))]
pub struct Node {
    pub id: Uuid,
    pub parent_id: Option<Uuid>,
    pub node_type: NodeType,
    #[serde_as(as = "serde_with::Bytes")]
    pub sealed_key: [u8; SEALED_KEY_LEN],
    /// TODO replace with typed
    pub sealed_name: Vec<u8>,
    #[serde_as(as = "serde_with::Bytes")]
    /// blake3 hash of name
    pub name_hash: [u8; 32],
    pub owner: VerifyingKey,
    pub epoch: i16,
}

impl fmt::Debug for Node {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Node")
            .field("id", &self.id)
            .field("parent_id", &self.parent_id)
            .field("node_type", &self.node_type)
            .field(
                "sealed_key",
                &URL_SAFE_NO_PAD.encode(self.sealed_key),
            )
            .field(
                "sealed_name",
                &URL_SAFE_NO_PAD.encode(&self.sealed_name),
            )
            .field(
                "name_hash",
                &URL_SAFE_NO_PAD.encode(self.name_hash),
            )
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

/// Put file
#[derive(Debug, Serialize, Deserialize)]
pub struct PutFileRequest {
    pub content_length: i64,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PutFileResponse {
    pub url: String,
    pub file_id: Uuid,
}

/// Get file
#[derive(Debug, Serialize, Deserialize)]
pub struct GetFileRequest {
    pub root: Uuid,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct GetFileResponse {
    pub url: String,
    pub node: Node,
}

#[serde_as]
#[derive(Debug, Serialize, Deserialize)]
/// Create directory
pub struct CreateDirectoryRequest {
    pub node: Node,
    #[serde_as(as = "serde_with::Bytes")]
    pub hash: [u8; 32],
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ListDirRequest {
    pub root: Uuid,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct EpochsModel {
    pub inner: Vec<(Uuid, i16)>,
}
impl EpochsModel {
    pub fn empty() -> Self {
        EpochsModel { inner: vec![] }
    }

    pub fn from_nodes<'a>(
        nodes: impl IntoIterator<Item = &'a Node>,
    ) -> Self {
        EpochsModel {
            inner: nodes.into_iter().map(|n| (n.id, 0)).collect(),
        }
    }

    pub fn from_dirs<'a>(
        dirs: impl IntoIterator<Item = (&'a Node, i16)>,
    ) -> Self {
        EpochsModel {
            inner: dirs
                .into_iter()
                .filter(|(n, _)| n.node_type == NodeType::Directory)
                .map(|(n, epoch)| (n.id, epoch))
                .collect(),
        }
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

#[serde_as]
#[derive(Debug, Serialize, Deserialize)]
pub struct PrepareIdResponse {
    pub id: Uuid,
    #[serde_as(as = "serde_with::Bytes")]
    pub hash: [u8; 32],
}

#[derive(Debug, Serialize, Deserialize)]
pub struct DeleteNodeResponse {
    pub deleted: Vec<Node>,
    pub root: Uuid,
}

#[derive(Debug, thiserror::Error)]
pub enum DeleteError {
    #[error("Node not found")]
    NotFound,
    #[error("Root node cannot be deleted")]
    IsRoot,
    #[error("Node changed during delete, retry")]
    Conflict,
}

#[serde_as]
#[derive(Debug, Serialize, Deserialize)]
pub struct GetNodeMetadataRequest {
    pub root: Uuid,
    pub new_name: Vec<u8>,
    #[serde_as(as = "serde_with::Bytes")]
    pub new_name_hash: [u8; 32],
}

pub mod authentication {
    use ed25519_dalek::{Signature, VerifyingKey};
    use serde::{Deserialize, Serialize};
    use uuid::Uuid;

    #[derive(Debug, Serialize, Deserialize)]
    pub struct AuthRequest {
        pub user_id: VerifyingKey,
        pub nonce: ServerNonce,
        pub sig: Signature,
    }

    #[derive(Debug, Serialize, Deserialize)]
    pub struct AuthResponse {
        pub bearer: Uuid,
    }

    #[derive(Debug, Serialize, Deserialize)]
    pub struct ServerNonce {
        /// Server side generated nonce.
        pub nonce: Uuid,
        /// Keyed hash.
        pub hash: blake3::Hash,
    }
}

pub mod stars {
    use serde::{Deserialize, Deserializer, Serialize};
    use std::fmt::Display;
    use uuid::Uuid;

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
    #[serde(transparent)]
    pub struct Stars(u8);

    impl Stars {
        pub fn new(v: u8) -> Option<Self> {
            (1..=5).contains(&v).then_some(Self(v))
        }
        pub fn get(self) -> u8 {
            self.0
        }
    }

    impl Display for Stars {
        fn fmt(
            &self,
            f: &mut std::fmt::Formatter<'_>,
        ) -> std::fmt::Result {
            let amt = self.0;
            f.write_str(&format!("{amt} STARS"))
        }
    }

    impl<'de> Deserialize<'de> for Stars {
        fn deserialize<D: Deserializer<'de>>(
            d: D,
        ) -> Result<Self, D::Error> {
            let v = u8::deserialize(d)?;
            Stars::new(v).ok_or_else(|| {
                serde::de::Error::custom("stars must be 1-5")
            })
        }
    }

    #[derive(Debug, Serialize, Deserialize)]
    pub struct StarNodeRequest {
        pub node: Uuid,
        /// None - the node will be de-starred (all stars will be removed).
        pub stars: Option<Stars>,
    }
}

/// Interacting with nodes
pub mod node_operations {
    use crate::{api::Node, crypto::SEALED_KEY_LEN};
    use serde::{Deserialize, Serialize};
    use serde_with::serde_as;
    use uuid::Uuid;

    #[serde_as]
    #[derive(Debug, Serialize, Deserialize)]
    pub struct RenameNodeRequest {
        pub root: Uuid,
        pub new_name: Vec<u8>,
        #[serde_as(as = "serde_with::Bytes")]
        pub new_name_hash: [u8; 32],
    }

    #[derive(Debug, Serialize, Deserialize)]
    pub struct RenameNodeResponse {
        pub old_node: Node,
    }

    #[serde_as]
    #[derive(Debug, Serialize, Deserialize)]
    pub struct MoveNodeRequest {
        pub node_id: Uuid,
        /// New parent of moved node
        pub new_parent: Uuid,
        /// Moving node will require rewrapping its key and name.
        pub new_encrypted_name: Vec<u8>,
        #[serde_as(as = "serde_with::Bytes")]
        pub new_encrypted_key: [u8; SEALED_KEY_LEN],
    }

    #[derive(Debug, Serialize, Deserialize)]
    pub struct ListRecursiveRequest {
        pub node_id: Uuid,
    }

    #[derive(Debug, Serialize, Deserialize)]
    pub struct ListRecursiveResponse {
        pub node: Node,
        /// The hierarchy of children is flattened.
        /// Tree must be rebuilt on client side.
        pub children: Vec<Node>,
    }

    #[derive(Debug, thiserror::Error)]
    pub enum MoveError {
        #[error("Node not found.")]
        NotFound,
        #[error("Target parent not found.")]
        ParentNotFound,
        #[error("Target parent is not a folder.")]
        ParentNotFolder,
        #[error("Cannot move the root node.")]
        IsRoot,
        #[error(
            "Cannot move a folder into itself or its own subtree."
        )]
        Cycle,
        #[error(
            "A node with this name already exists in the target."
        )]
        NameExists,
        #[cfg(feature = "sqlx")]
        #[error(transparent)]
        Db(#[from] sqlx::Error),
    }

    #[derive(Debug, thiserror::Error)]
    pub enum InsertError {
        #[error("Parent node not found.")]
        ParentNotFound,
        #[error("Parent node belongs to a different owner.")]
        NotOwner,
        #[error("Parent node is not a folder.")]
        ParentNotFolder,
        #[error("A node with this id already exists.")]
        IdExists,
        #[error(
            "A node with this name already exists in the parent."
        )]
        NameExists,
        #[error("Only user creation can insert a root node.")]
        RootNotAllowed,
        #[error("Not a directory.")]
        /// User tries to insert file node as directory node
        NotADirectory,
        #[error("Not a file.")]
        /// User tries to insert file node as directory node
        NotAFile,
        #[error("Failed to decode node: {0}")]
        Decode(#[from] anyhow::Error),
        #[cfg(feature = "sqlx")]
        #[error(transparent)]
        Db(#[from] sqlx::Error),
    }
}

pub mod links {
    use crate::{
        crypto::{SALT_LEN, SEALED_KEY_LEN},
        link_uuid::LinkUuid,
    };
    use argon2::Argon2;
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
        #[serde_as(as = "serde_with::Bytes")]
        pub sealed_key: [u8; SEALED_KEY_LEN],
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
    }

    impl fmt::Debug for PasswordProtection {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.debug_struct("PasswordProtection")
                .field("auth_key", &"<redacted>")
                .field("salt", &URL_SAFE_NO_PAD.encode(self.salt))
                .field(
                    "sealed_key",
                    &URL_SAFE_NO_PAD.encode(self.sealed_key),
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
                .field(
                    "password_protection",
                    &self.password_protection,
                )
                .finish()
        }
    }

    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub struct CreateLinkRequest {
        /// Node id
        pub root: Uuid,
        /// If it's None, link will be alive until the node is deleted or trashed.
        pub expire_at: Option<DateTime<Utc>>,
        pub password_protected: Option<PasswordProtection>,
    }

    /// Argon2 params for links.
    pub fn links_argon2_params() -> Argon2<'static> {
        let params =
            argon2::Params::new(64 * 1024, 3, 1, Some(32)).unwrap();
        argon2::Argon2::new(
            argon2::Algorithm::Argon2id,
            argon2::Version::V0x13,
            params,
        )
    }

    /// Argon2 params for master key.
    pub fn account_argon2_params() -> Argon2<'static> {
        let params =
            argon2::Params::new(256 * 1024, 3, 1, Some(32)).unwrap();
        argon2::Argon2::new(
            argon2::Algorithm::Argon2id,
            argon2::Version::V0x13,
            params,
        )
    }
}

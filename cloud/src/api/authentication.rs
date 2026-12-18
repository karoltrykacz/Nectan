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

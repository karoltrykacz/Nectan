use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use std::time::Duration;
use uuid::Uuid;

/// Auth token parameters.
pub const AUTH_TTL: Duration = Duration::from_hours(4);
pub const EARLY_AUTH_TTL: Duration = Duration::from_hours(3);

/// Authorization request sent to obtain auth bearer.
#[derive(Debug, Serialize, Deserialize)]
pub struct AuthRequest {
    pub user_id: VerifyingKey,
    pub nonce: ServerNonce,
    pub sig: Signature,
}

/// Response to the AuthRequest.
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

use crate::crypto::ml_sig_serde;
use email_address::EmailAddress;
use ml_dsa::Signature;
use serde::{Deserialize, Serialize};
use serde_with::serde_as;
use std::time::Duration;
use uuid::Uuid;

/// Auth token parameters.
pub const AUTH_TTL: Duration = Duration::from_hours(4);
pub const EARLY_AUTH_TTL: Duration = Duration::from_hours(3);

/// Authorization request sent to obtain auth bearer.
#[serde_as]
#[derive(Debug, Serialize, Deserialize)]
pub struct AuthRequest {
    pub email: EmailAddress,
    pub nonce: ServerNonce,
    #[serde(with = "ml_sig_serde")]
    pub sig: Signature<ml_dsa::MlDsa65>,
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

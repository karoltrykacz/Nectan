//! User operations.

use crate::{
    api::authentication::ServerNonce,
    crypto::{Key, SALT_LEN, SEALED_KEY_LEN, SealedKey},
    filename::{FileName, SealedName},
    region::Region,
};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use email_address::EmailAddress;
use serde::{Deserialize, Serialize};
use serde_with::serde_as;

#[serde_as]
#[derive(Debug, Serialize, Deserialize)]
pub struct RegisterUserPayload {
    pub user_id: VerifyingKey,
    pub email: EmailAddress,
    #[serde_as(as = "serde_with::Bytes")]
    pub sealed_master_key: [u8; SEALED_KEY_LEN],
    pub salt: [u8; SALT_LEN],
    /// Preffered region of client.
    pub region: Region,
    pub server_nonce: ServerNonce,
    pub root_node_key: Key<SealedKey>,
    pub root_name: FileName<SealedName>,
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

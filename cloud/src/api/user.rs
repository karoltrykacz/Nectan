//! User operations.

use crate::{
    api::authentication::ServerNonce,
    crypto::{
        CHACHA20_NONCE_LEN, CHACHA20_TAG_LEN, Key, SALT_LEN,
        SealedKey, ml_dsa_vk_65_serde, ml_e_key_serde, ml_sig_serde,
    },
    filename::{FileName, SealedName},
    region::Region,
};
use email_address::EmailAddress;
use ml_dsa::{MlDsa65, Signer, VerifyingKey};
use ml_kem::{MlKem1024, kem::EncapsulationKey};
use serde::{Deserialize, Serialize};
use serde_with::{Bytes, serde_as};

pub const SEED_LEN: usize = 32;
pub const SEALED_ACCOUNT_SEED_LEN: usize =
    CHACHA20_NONCE_LEN + 32 + CHACHA20_TAG_LEN;

#[serde_as]
#[derive(Debug, Serialize, Deserialize)]
pub struct RegisterUserPayload {
    #[serde(with = "ml_dsa_vk_65_serde")]
    pub dsa_verifying_key: VerifyingKey<MlDsa65>,
    #[serde(with = "ml_e_key_serde")]
    pub e_key: EncapsulationKey<MlKem1024>,
    #[serde_as(as = "Bytes")]
    pub sealed_account_seed: [u8; SEALED_ACCOUNT_SEED_LEN],
    pub email: EmailAddress,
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
    #[serde(with = "ml_sig_serde")]
    pub signature: ml_dsa::Signature<MlDsa65>,
}

impl RegisterUserRequest {
    pub fn new(
        key: &ml_dsa::SigningKey<MlDsa65>,
        payload: RegisterUserPayload,
    ) -> Self {
        let bytes = postcard::to_allocvec(&payload).unwrap();
        let signature = key.sign(&bytes);
        RegisterUserRequest { payload, signature }
    }
}

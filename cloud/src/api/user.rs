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
use uuid::Uuid;

pub const SEED_LEN: usize = 32;
pub const SEALED_ACCOUNT_SEED_LEN: usize =
    CHACHA20_NONCE_LEN + 32 + CHACHA20_TAG_LEN;

/// Stable public identifier derived from the registered ML-DSA identity key.
pub fn user_id(verifying_key: &VerifyingKey<MlDsa65>) -> Uuid {
    let hash = blake3::derive_key(
        "nectan-user-id-v1",
        &verifying_key.encode(),
    );
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&hash[..16]);
    bytes[6] = (bytes[6] & 0x0f) | 0x80;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Uuid::from_bytes(bytes)
}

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

#[cfg(test)]
mod tests {
    use super::*;
    use ml_dsa::{Keypair, SigningKey};

    #[test]
    fn user_id_is_stable_and_identity_specific() {
        let first = SigningKey::<MlDsa65>::from_seed(&[1; 32].into());
        let same = SigningKey::<MlDsa65>::from_seed(&[1; 32].into());
        let second =
            SigningKey::<MlDsa65>::from_seed(&[2; 32].into());

        let id = user_id(&first.verifying_key());
        assert_eq!(id, user_id(&same.verifying_key()));
        assert_ne!(id, user_id(&second.verifying_key()));
        assert_eq!(id.get_version_num(), 8);
    }
}

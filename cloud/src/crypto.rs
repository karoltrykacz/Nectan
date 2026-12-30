use chacha20poly1305::{
    ChaCha20Poly1305, KeyInit, Nonce,
    aead::{Aead, Generate, Payload},
};
use rusqlite::Result as SqlResult;
use rusqlite::{
    Result, ToSql,
    types::{
        FromSql, FromSqlError, FromSqlResult, ToSqlOutput, ValueRef,
    },
};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::marker::PhantomData;
use uuid::Uuid;

pub const CHACHA20_NONCE_LEN: usize = 12;
pub const CHACHA20_TAG_LEN: usize = 16;
pub const CHACHA20_KEY_LEN: usize = 32;

pub const SALT_LEN: usize = 16;
pub const CHALLENGE_LEN: usize = 32;

pub const SEALED_KEY_LEN: usize =
    CHACHA20_NONCE_LEN + CHACHA20_KEY_LEN + CHACHA20_TAG_LEN;

pub const BLAKE3_LEN: usize = 32;

pub const CHUNK_LEN: u64 = 64 * 1024;
pub const ENCRYPTED_CHUNK_LEN: u64 = CHUNK_LEN + 16;

/// Seal data with random nonce.
pub fn seal(
    cipher: &ChaCha20Poly1305,
    aad: &[u8],
    msg: &[u8],
) -> Vec<u8> {
    let nonce = Nonce::generate();
    let mut out = nonce.to_vec();
    out.extend(cipher.encrypt(&nonce, Payload { msg, aad }).unwrap());
    out
}

/// Open sealed data.
pub fn open(
    cipher: &ChaCha20Poly1305,
    aad: &[u8],
    blob: &[u8],
) -> Option<Vec<u8>> {
    let (nonce, ct) = blob.split_at_checked(CHACHA20_NONCE_LEN)?;
    let nonce = Nonce::try_from(nonce).ok()?;
    cipher.decrypt(&nonce, Payload { msg: ct, aad }).ok()
}

/// Builds a 12-byte nonce from a monotonic counter `n`.
///
/// Callers MUST ensure `counter` NEVER repeats under the same encryption key.
pub fn nonce_from_counter(counter: u64) -> Nonce {
    let mut b = [0u8; 12];
    b[..8].copy_from_slice(&counter.to_le_bytes());
    Nonce::from(b)
}

#[derive(Debug, thiserror::Error)]
pub enum KeyError {
    #[error(
        "Sealed key has wrong length [{len} bytes, expected {SEALED_KEY_LEN}]."
    )]
    BadSealedLen { len: usize },
    #[error(
        "Key has wrong length [{len} bytes, expected {CHACHA20_KEY_LEN}]."
    )]
    BadLen { len: usize },
    #[error("Decryption failed.")]
    Decryption,
}

pub struct SealedKey;
pub struct PlainKey;

pub trait KeyState {
    type Inner;
}
impl KeyState for SealedKey {
    type Inner = [u8; SEALED_KEY_LEN];
}

impl KeyState for PlainKey {
    type Inner = [u8; CHACHA20_KEY_LEN];
}

pub struct Key<S: KeyState>(S::Inner, PhantomData<S>);

impl<S: KeyState> Clone for Key<S>
where
    S::Inner: Clone,
{
    fn clone(&self) -> Self {
        Self(self.0.clone(), PhantomData)
    }
}

impl std::fmt::Debug for Key<PlainKey> {
    fn fmt(
        &self,
        f: &mut std::fmt::Formatter<'_>,
    ) -> std::fmt::Result {
        f.write_str("<redacted-key>")
    }
}
impl std::fmt::Debug for Key<SealedKey> {
    fn fmt(
        &self,
        f: &mut std::fmt::Formatter<'_>,
    ) -> std::fmt::Result {
        write!(f, "<sealed-key>")
    }
}

impl Key<PlainKey> {
    pub fn generate() -> Self {
        let key = chacha20poly1305::Key::generate();
        Self(key.into(), PhantomData)
    }

    pub fn from_bytes(b: &[u8]) -> Result<Self, KeyError> {
        let arr: [u8; CHACHA20_KEY_LEN] = b
            .try_into()
            .map_err(|_| KeyError::BadLen { len: b.len() })?;
        Ok(Self(arr, PhantomData))
    }

    pub fn from_array(arr: [u8; CHACHA20_KEY_LEN]) -> Self {
        Self(arr, PhantomData)
    }

    pub fn cipher(&self) -> ChaCha20Poly1305 {
        chacha20poly1305::ChaCha20Poly1305::new(&self.0.into())
    }

    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// Seal key
    pub fn seal(
        &self,
        id: Uuid,
        wrapping: &ChaCha20Poly1305,
    ) -> Key<SealedKey> {
        let bytes = seal(wrapping, id.as_bytes(), &self.0);
        let arr: [u8; SEALED_KEY_LEN] = bytes.try_into().unwrap();
        Key(arr, PhantomData)
    }
}

impl AsRef<[u8]> for Key<PlainKey> {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

impl Key<SealedKey> {
    pub fn from_bytes(b: &[u8]) -> Result<Self, KeyError> {
        let arr: [u8; SEALED_KEY_LEN] = b
            .try_into()
            .map_err(|_| KeyError::BadSealedLen { len: b.len() })?;
        Ok(Self(arr, PhantomData))
    }

    pub fn from_array(b: &[u8; SEALED_KEY_LEN]) -> Self {
        Self(*b, PhantomData)
    }

    pub fn as_bytes(&self) -> &[u8; 60] {
        &self.0
    }

    pub fn open(
        &self,
        id: Uuid,
        wrapping: &ChaCha20Poly1305,
    ) -> Result<Key<PlainKey>, KeyError> {
        let Some(bytes) = open(wrapping, id.as_bytes(), &self.0)
        else {
            return Err(KeyError::Decryption);
        };
        Key::<PlainKey>::from_bytes(&bytes)
    }
}

impl PartialEq for Key<SealedKey> {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}
impl Eq for Key<SealedKey> {}

impl AsRef<[u8]> for Key<SealedKey> {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

impl Serialize for Key<SealedKey> {
    fn serialize<Ser: Serializer>(
        &self,
        s: Ser,
    ) -> Result<Ser::Ok, Ser::Error> {
        s.serialize_bytes(&self.0)
    }
}

impl<'de> Deserialize<'de> for Key<SealedKey> {
    fn deserialize<D: Deserializer<'de>>(
        d: D,
    ) -> Result<Self, D::Error> {
        let b = Vec::<u8>::deserialize(d)?;
        Self::from_bytes(&b).map_err(serde::de::Error::custom)
    }
}

impl ToSql for Key<SealedKey> {
    fn to_sql(&self) -> SqlResult<ToSqlOutput<'_>> {
        self.0.as_slice().to_sql()
    }
}

impl FromSql for Key<SealedKey> {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        Self::from_bytes(value.as_blob()?)
            .map_err(|e| FromSqlError::Other(Box::new(e)))
    }
}

impl FromSql for Key<PlainKey> {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        let b = value.as_blob()?;
        Self::from_bytes(b)
            .map_err(|e| FromSqlError::Other(Box::new(e)))
    }
}

// pub fn parse_ed_key(bytes: &[u8]) -> anyhow::Result<VerifyingKey> {
//     let arr: [u8; 32] =
//         bytes.try_into().context("Invalid length.")?;
//     Ok(VerifyingKey::from_bytes(&arr)?)
// }
//
// pub fn ed_key_to_b64(key: &VerifyingKey) -> String {
//     URL_SAFE_NO_PAD.encode(key.as_bytes())
// }
//
// pub fn key_from_b64(s: &str) -> anyhow::Result<VerifyingKey> {
//     let bytes =
//         URL_SAFE_NO_PAD.decode(s).context("Invalid base64")?;
//     parse_ed_key(&bytes)
// }

/// Returns length of data after encryption.
pub fn encrypted_length(s: u64) -> u64 {
    let chunks = s.div_ceil(CHUNK_LEN as u64);
    let enc_len = s + chunks * CHACHA20_TAG_LEN as u64;
    enc_len
}

/// Returns length of data after decryption.
pub fn decrypted_length(s: u64) -> u64 {
    let chunks =
        s.div_ceil(CHUNK_LEN as u64 + CHACHA20_TAG_LEN as u64);
    let total = s.saturating_sub(chunks * CHACHA20_TAG_LEN as u64);
    total
}

pub mod ml_e_key_serde {
    use super::*;
    use ml_kem::{
        EncapsulationKey, KeyExport, MlKem1024, TryKeyInit,
    };
    use serde::Deserialize;
    use serde::{Deserializer, Serializer, de::Error};

    pub fn serialize<S>(
        key: &EncapsulationKey<MlKem1024>,
        serializer: S,
    ) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_bytes(&key.to_bytes())
    }

    pub fn deserialize<'de, D>(
        deserializer: D,
    ) -> Result<EncapsulationKey<MlKem1024>, D::Error>
    where
        D: Deserializer<'de>,
    {
        let bytes: Vec<u8> = Deserialize::deserialize(deserializer)?;
        EncapsulationKey::<MlKem1024>::new_from_slice(&bytes).map_err(
            |_| {
                D::Error::custom(
                    "invalid ML-KEM-1024 encapsulation key",
                )
            },
        )
    }
}

pub mod ml_d_key_serde {
    use ml_kem::{DecapsulationKey, MlKem1024, Seed};
    use serde::{Deserialize, Deserializer, Serializer, de, ser};

    pub fn serialize<S: Serializer>(
        key: &DecapsulationKey<MlKem1024>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let seed = key.to_seed().ok_or_else(|| {
            <S::Error as ser::Error>::custom("key has no seed")
        })?;
        serializer.serialize_bytes(&seed)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<DecapsulationKey<MlKem1024>, D::Error> {
        let bytes: Vec<u8> = Deserialize::deserialize(deserializer)?;
        let seed =
            Seed::try_from(bytes.as_slice()).map_err(|_| {
                <D::Error as de::Error>::custom(
                    "bad ML-KEM seed length",
                )
            })?;
        Ok(DecapsulationKey::<MlKem1024>::from_seed(seed))
    }
}

pub mod ml_sig_serde {
    use ml_dsa::{EncodedSignature, MlDsa65, Signature};
    use serde::{Deserializer, Serializer, de::Error};

    pub fn serialize<S: Serializer>(
        sig: &Signature<MlDsa65>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.serialize_bytes(&sig.encode())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Signature<MlDsa65>, D::Error> {
        let bytes: &[u8] =
            serde::Deserialize::deserialize(deserializer)?;
        let encoded = EncodedSignature::<MlDsa65>::try_from(bytes)
            .map_err(|_| {
                D::Error::custom("invalid ML-DSA-65 signature length")
            })?;
        Signature::<MlDsa65>::decode(&encoded).ok_or_else(|| {
            D::Error::custom("malformed ML-DSA-65 signature")
        })
    }
}

pub mod ml_dsa_vk_65_serde {
    use ml_dsa::{EncodedVerifyingKey, MlDsa65, VerifyingKey};
    use serde::{Deserializer, Serializer, de::Error};

    pub fn serialize<S: Serializer>(
        key: &VerifyingKey<MlDsa65>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.serialize_bytes(&key.encode())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<VerifyingKey<MlDsa65>, D::Error> {
        let bytes: &[u8] =
            serde::Deserialize::deserialize(deserializer)?;
        let encoded = EncodedVerifyingKey::<MlDsa65>::try_from(bytes)
            .map_err(|_| {
                D::Error::custom("Bad MlDsa65 verifying key length.")
            })?;
        Ok(VerifyingKey::<MlDsa65>::decode(&encoded))
    }
}

pub mod ml_dsa_sk_65_serde {
    use ml_dsa::{MlDsa65, Seed, SigningKey};
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    pub fn serialize<S: Serializer>(
        key: &SigningKey<MlDsa65>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.serialize_bytes(&key.to_seed())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<SigningKey<MlDsa65>, D::Error> {
        let bytes = <&[u8]>::deserialize(deserializer)?;
        let seed = Seed::try_from(bytes).map_err(|_| {
            D::Error::custom("Bad MlDsa65 seed length.")
        })?;
        Ok(SigningKey::<MlDsa65>::from_seed(&seed))
    }
}

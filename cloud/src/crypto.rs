use anyhow::Context;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chacha20poly1305::{
    ChaCha20Poly1305, KeyInit, Nonce,
    aead::{Aead, Generate, Payload},
};
use ed25519_dalek::VerifyingKey;
use rusqlite::Result as SqlResult;
use rusqlite::{
    Result, ToSql,
    types::{
        FromSql, FromSqlError, FromSqlResult, ToSqlOutput, ValueRef,
    },
};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_with::{Bytes, serde_as};
use std::marker::PhantomData;
use uuid::Uuid;

pub const CHACHA20_NONCE_LEN: usize = 12;
pub const CHACHA20_TAG_LEN: usize = 16;
pub const CHACHA20_KEY_LEN: usize = 32;

pub const SALT_LEN: usize = 16;
pub const CHALLENGE_LEN: usize = 32;

pub const SEALED_KEY_LEN: usize =
    CHACHA20_NONCE_LEN + CHACHA20_KEY_LEN + CHACHA20_TAG_LEN;

const BLAKE3_LEN: usize = 32;
pub const SEALED_BLAKE3_LEN: usize =
    CHACHA20_NONCE_LEN + BLAKE3_LEN + CHACHA20_TAG_LEN;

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

#[serde_as]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SealedHash(
    #[serde_as(as = "Bytes")] pub [u8; SEALED_BLAKE3_LEN],
);

impl SealedHash {
    pub fn open(
        &self,
        node_id: Uuid,
        cipher: &ChaCha20Poly1305,
    ) -> anyhow::Result<blake3::Hash> {
        let pt = open(cipher, node_id.as_bytes(), &self.0)
            .ok_or_else(|| {
                anyhow::anyhow!("Failed to open sealed hash.")
            })?;
        let bytes: [u8; 32] = pt
            .try_into()
            .map_err(|_| anyhow::anyhow!("Bad hash length."))?;
        Ok(blake3::Hash::from_bytes(bytes))
    }
}

pub fn seal_blake3(
    hash: blake3::Hash,
    node_id: Uuid,
    cipher: &ChaCha20Poly1305,
) -> SealedHash {
    let blob = seal(cipher, node_id.as_bytes(), hash.as_bytes());
    SealedHash(blob.try_into().unwrap())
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

impl Key<SealedKey> {
    pub fn from_bytes(b: &[u8]) -> Result<Self, KeyError> {
        let arr: [u8; SEALED_KEY_LEN] = b
            .try_into()
            .map_err(|_| KeyError::BadSealedLen { len: b.len() })?;
        Ok(Self(arr, PhantomData))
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

pub fn parse_ed_key(bytes: &[u8]) -> anyhow::Result<VerifyingKey> {
    let arr: [u8; 32] =
        bytes.try_into().context("Invalid length.")?;
    Ok(VerifyingKey::from_bytes(&arr)?)
}

pub fn ed_key_to_b64(key: &VerifyingKey) -> String {
    URL_SAFE_NO_PAD.encode(key.as_bytes())
}

pub fn key_from_b64(s: &str) -> anyhow::Result<VerifyingKey> {
    let bytes =
        URL_SAFE_NO_PAD.decode(s).context("Invalid base64")?;
    parse_ed_key(&bytes)
}

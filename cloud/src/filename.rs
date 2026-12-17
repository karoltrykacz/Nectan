use crate::crypto::{
    CHACHA20_NONCE_LEN, CHACHA20_TAG_LEN, open, seal,
};
use chacha20poly1305::ChaCha20Poly1305;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::{marker::PhantomData, path::Path};
use thiserror::Error;
use tracing::error;
use uuid::Uuid;

pub const MAX_FILENAME_LEN: usize = 255;

pub const MAX_SEALED_LEN: usize =
    MAX_FILENAME_LEN + CHACHA20_NONCE_LEN + CHACHA20_TAG_LEN;

/// Filename should have at least one character.
pub const MIN_SEALED_LEN: usize =
    CHACHA20_NONCE_LEN + CHACHA20_TAG_LEN + 1;

#[derive(Debug, Error)]
pub enum NameError {
    #[error("Name cannot be empty.")]
    Empty,
    #[error("Name is too long. [{len} bytes, limit is {max}].")]
    TooLong { len: usize, max: usize },
    #[error("Sealed name is too shor. [{len} bytes, min is {min}].")]
    TooShort { len: usize, min: usize },
    #[error("Name is not valid UTF-8")]
    InvalidUtf8(#[from] std::string::FromUtf8Error),
    #[error("Decryption failed.")]
    Decryption,
}

pub struct Sealed;
pub struct PlainText;

pub trait State {
    type Inner;
}

impl State for Sealed {
    type Inner = Vec<u8>;
}

impl State for PlainText {
    type Inner = String;
}

pub struct FileName<S: State>(S::Inner, PhantomData<S>);

impl<S: State> Clone for FileName<S>
where
    S::Inner: Clone,
{
    fn clone(&self) -> Self {
        Self(self.0.clone(), PhantomData)
    }
}

impl<S: State> PartialEq for FileName<S>
where
    S::Inner: PartialEq,
{
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl<S: State> Eq for FileName<S> where S::Inner: Eq {}

impl std::fmt::Debug for FileName<PlainText> {
    fn fmt(
        &self,
        f: &mut std::fmt::Formatter<'_>,
    ) -> std::fmt::Result {
        write!(f, "FileName<PlainText>[{}]", &self.0)
    }
}

impl std::fmt::Debug for FileName<Sealed> {
    fn fmt(
        &self,
        f: &mut std::fmt::Formatter<'_>,
    ) -> std::fmt::Result {
        write!(f, "<sealed-filename>[{} bytes]", self.0.len())
    }
}

impl FileName<PlainText> {
    pub fn new(s: impl Into<String>) -> Result<Self, NameError> {
        let s = s.into();
        if s.is_empty() {
            return Err(NameError::Empty);
        }
        if s.len() > MAX_FILENAME_LEN {
            return Err(NameError::TooLong {
                len: s.len(),
                max: MAX_FILENAME_LEN,
            });
        }
        Ok(Self(s, PhantomData))
    }

    /// Constructs filename from path.
    /// Filename MUST NOT contain invalid UTF-8 bytes.
    pub fn from_path(
        path: impl AsRef<Path>,
    ) -> Result<Self, NameError> {
        let Some(os_name) = path.as_ref().file_name() else {
            return Err(NameError::Empty);
        };
        let name = match os_name.to_str() {
            Some(s) => s,
            None => {
                return Err(
                    non_utf8_err(os_name.as_encoded_bytes()).into()
                );
            }
        };
        Self::new(name)
    }

    pub fn from_bytes(b: Vec<u8>) -> Result<Self, NameError> {
        if b.len() > MAX_FILENAME_LEN {
            return Err(NameError::TooLong {
                len: b.len(),
                max: MAX_FILENAME_LEN,
            });
        }
        Self::new(String::from_utf8(b)?)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn seal(
        &self,
        parent_id: Uuid,
        cipher: &ChaCha20Poly1305,
    ) -> FileName<Sealed> {
        let bytes =
            seal(cipher, parent_id.as_bytes(), self.0.as_bytes());
        FileName::<Sealed>::new(bytes).unwrap()
    }
}

impl Serialize for FileName<PlainText> {
    fn serialize<Ser: Serializer>(
        &self,
        s: Ser,
    ) -> Result<Ser::Ok, Ser::Error> {
        s.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for FileName<PlainText> {
    fn deserialize<D: Deserializer<'de>>(
        d: D,
    ) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Self::new(s).map_err(serde::de::Error::custom)
    }
}

impl FileName<Sealed> {
    pub fn new(b: Vec<u8>) -> Result<Self, NameError> {
        if b.len() < MIN_SEALED_LEN {
            return Err(NameError::TooShort {
                len: b.len(),
                min: MIN_SEALED_LEN,
            });
        }
        if b.len() > MAX_SEALED_LEN {
            return Err(NameError::TooLong {
                len: b.len(),
                max: MAX_SEALED_LEN,
            });
        }
        Ok(Self(b, PhantomData))
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    pub fn open(
        &self,
        parent_id: Uuid,
        cipher: &ChaCha20Poly1305,
    ) -> Result<FileName<PlainText>, NameError> {
        let Some(bytes) = open(cipher, parent_id.as_bytes(), &self.0)
        else {
            error!("Failed to decrypt filename!");
            return Err(NameError::Decryption);
        };
        FileName::<PlainText>::from_bytes(bytes)
    }
}

impl std::fmt::Display for FileName<PlainText> {
    fn fmt(
        &self,
        f: &mut std::fmt::Formatter<'_>,
    ) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::fmt::Display for FileName<Sealed> {
    fn fmt(
        &self,
        f: &mut std::fmt::Formatter<'_>,
    ) -> std::fmt::Result {
        f.write_str("<sealed-filename>")
    }
}

impl Serialize for FileName<Sealed> {
    fn serialize<Ser: Serializer>(
        &self,
        s: Ser,
    ) -> Result<Ser::Ok, Ser::Error> {
        self.0.serialize(s)
    }
}

impl<'de> Deserialize<'de> for FileName<Sealed> {
    fn deserialize<D: Deserializer<'de>>(
        d: D,
    ) -> Result<Self, D::Error> {
        let b = Vec::<u8>::deserialize(d)?;
        Self::new(b).map_err(serde::de::Error::custom)
    }
}

impl Default for FileName<PlainText> {
    fn default() -> Self {
        FileName::<PlainText>::new("default-filename").unwrap()
    }
}

fn non_utf8_err(bytes: &[u8]) -> std::string::FromUtf8Error {
    String::from_utf8(bytes.to_vec())
        .expect_err("Expected invalid UTF-8 bytes")
}

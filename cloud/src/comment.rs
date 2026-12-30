use crate::crypto::{
    CHACHA20_NONCE_LEN, CHACHA20_TAG_LEN, open, seal,
};
use chacha20poly1305::ChaCha20Poly1305;
use serde::{Deserialize, Deserializer, Serialize};
use serde_with::{Bytes, serde_as};
use thiserror::Error;
use uuid::Uuid;

pub const MAX_COMMENT_CHARS: usize = 8_000;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(transparent)]
pub struct Comment(String);

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error(
    "Comment exceeds maximum length of {max_chars} characters (got {actual_chars})"
)]
#[cfg_attr(feature = "sqlx", derive(sqlx::FromRow))]
pub struct CommentTooLongError {
    pub actual_chars: usize,
    pub max_chars: usize,
}

impl Comment {
    /// Converts a string into a `Comment`, returning error if length > `MAX_COMMENT_CHARS`.
    pub fn new(
        value: impl Into<String>,
    ) -> Result<Self, CommentTooLongError> {
        let s = value.into();
        let char_count = s.chars().count();
        if char_count > MAX_COMMENT_CHARS {
            return Err(CommentTooLongError {
                actual_chars: char_count,
                max_chars: MAX_COMMENT_CHARS,
            });
        }
        Ok(Self(s))
    }

    /// Converts a string into a `Comment`, silently truncating at `MAX_COMMENT_CHARS` characters.
    pub fn from_lossy(value: impl Into<String>) -> Self {
        let mut s = value.into();
        if let Some((byte_idx, _)) =
            s.char_indices().nth(MAX_COMMENT_CHARS)
        {
            s.truncate(byte_idx);
        }
        Self(s)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_inner(self) -> String {
        self.0
    }
}

impl AsRef<str> for Comment {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for Comment {
    type Error = CommentTooLongError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl TryFrom<&str> for Comment {
    type Error = CommentTooLongError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl<'de> Deserialize<'de> for Comment {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let mut s = String::deserialize(deserializer)?;
        if let Some((byte_idx, _)) =
            s.char_indices().nth(MAX_COMMENT_CHARS)
        {
            s.truncate(byte_idx);
        }
        Ok(Self(s))
    }
}

#[cfg(feature = "sqlx")]
use sqlx::{
    Decode, Encode, Postgres, Type,
    encode::IsNull,
    error::BoxDynError,
    postgres::{PgArgumentBuffer, PgTypeInfo, PgValueRef},
};

#[cfg(feature = "sqlx")]
impl sqlx::Type<sqlx::Postgres> for Comment {
    fn type_info() -> PgTypeInfo {
        <String as Type<Postgres>>::type_info()
    }

    fn compatible(ty: &PgTypeInfo) -> bool {
        <String as Type<Postgres>>::compatible(ty)
    }
}
#[cfg(feature = "sqlx")]
impl<'r> Decode<'r, Postgres> for Comment {
    fn decode(value: PgValueRef<'r>) -> Result<Self, BoxDynError> {
        let s = <String as Decode<'r, Postgres>>::decode(value)?;
        Ok(Self::from_lossy(s))
    }
}

#[cfg(feature = "sqlx")]
impl<'q> Encode<'q, Postgres> for Comment {
    fn encode_by_ref(
        &self,
        buf: &mut PgArgumentBuffer,
    ) -> Result<IsNull, BoxDynError> {
        <String as Encode<'q, Postgres>>::encode_by_ref(&self.0, buf)
    }
}

pub const MIN_SEALED_COMMENT_LEN: usize =
    CHACHA20_NONCE_LEN + CHACHA20_TAG_LEN;
pub const MAX_SEALED_COMMENT_LEN: usize =
    MIN_SEALED_COMMENT_LEN + MAX_COMMENT_CHARS * 4;
const COMMENT_AAD_DOMAIN: &[u8] = b"nectan-link-comment/v1";

#[derive(Debug, Error)]
pub enum SealedCommentError {
    #[error(
        "sealed comment length {actual} is outside {min}..={max} bytes"
    )]
    InvalidLength {
        actual: usize,
        min: usize,
        max: usize,
    },
    #[error("failed to decrypt comment")]
    Decryption,
    #[error(transparent)]
    InvalidUtf8(#[from] std::string::FromUtf8Error),
    #[error(transparent)]
    TooLong(#[from] CommentTooLongError),
}

#[serde_as]
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SealedComment(#[serde_as(as = "Bytes")] Vec<u8>);

impl SealedComment {
    pub fn new(
        comment: &Comment,
        node: Uuid,
        cipher: &ChaCha20Poly1305,
    ) -> Self {
        Self(seal(
            cipher,
            &comment_aad(node),
            comment.as_str().as_bytes(),
        ))
    }

    pub fn from_bytes(
        bytes: &[u8],
    ) -> Result<Self, SealedCommentError> {
        if !(MIN_SEALED_COMMENT_LEN..=MAX_SEALED_COMMENT_LEN)
            .contains(&bytes.len())
        {
            return Err(SealedCommentError::InvalidLength {
                actual: bytes.len(),
                min: MIN_SEALED_COMMENT_LEN,
                max: MAX_SEALED_COMMENT_LEN,
            });
        }
        Ok(Self(bytes.to_vec()))
    }

    pub fn open(
        &self,
        node: Uuid,
        cipher: &ChaCha20Poly1305,
    ) -> Result<Comment, SealedCommentError> {
        let bytes = open(cipher, &comment_aad(node), &self.0)
            .ok_or(SealedCommentError::Decryption)?;
        Comment::new(String::from_utf8(bytes)?).map_err(Into::into)
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

impl std::fmt::Debug for SealedComment {
    fn fmt(
        &self,
        f: &mut std::fmt::Formatter<'_>,
    ) -> std::fmt::Result {
        f.write_str("<sealed-comment>")
    }
}

fn comment_aad(node: Uuid) -> Vec<u8> {
    let mut aad = Vec::with_capacity(COMMENT_AAD_DOMAIN.len() + 16);
    aad.extend_from_slice(COMMENT_AAD_DOMAIN);
    aad.extend_from_slice(node.as_bytes());
    aad
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::{Key, PlainKey};

    #[test]
    fn sealed_comment_round_trip() {
        let node = Uuid::new_v4();
        let key = Key::<PlainKey>::generate();
        let comment =
            Comment::new("Only the owner can read this").unwrap();
        let sealed =
            SealedComment::new(&comment, node, &key.cipher());

        assert_eq!(
            sealed.open(node, &key.cipher()).unwrap(),
            comment
        );
        assert!(matches!(
            sealed.open(Uuid::new_v4(), &key.cipher()),
            Err(SealedCommentError::Decryption)
        ));
    }
}

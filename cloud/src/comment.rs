use crate::crypto::{
    CHACHA20_NONCE_LEN, CHACHA20_TAG_LEN, open, seal,
};
use chacha20poly1305::ChaCha20Poly1305;
use serde::{Deserialize, Serialize};
use serde_with::{Bytes, serde_as};
use thiserror::Error;
use uuid::Uuid;

pub const MAX_COMMENT_CHARS: usize = 8_000;

pub type Comment =
    crate::bounded_string::BoundedString<MAX_COMMENT_CHARS, 1>;
pub type CommentTooLongError =
    crate::bounded_string::StringLengthError;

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

    #[test]
    fn comments_require_non_empty_bounded_text() {
        assert!(Comment::new("").is_err());
        assert!(Comment::new("x".repeat(MAX_COMMENT_CHARS)).is_ok());
        assert!(
            Comment::new("x".repeat(MAX_COMMENT_CHARS + 1)).is_err()
        );
    }
}

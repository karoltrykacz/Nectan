use serde::{Deserialize, Deserializer, Serialize};
use thiserror::Error;

pub const MAX_COMMENT_CHARS: usize = 500;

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

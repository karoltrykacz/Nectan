use serde::{Deserialize, Deserializer, Serialize};
use std::{fmt, ops::Deref};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "string length {actual_chars} is outside {min_chars}..={max_chars} characters"
)]
pub struct StringLengthError {
    pub actual_chars: usize,
    pub min_chars: usize,
    pub max_chars: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(transparent)]
pub struct BoundedString<const UPPER: usize, const LOWER: usize = 0>(
    String,
);

impl<const UPPER: usize, const LOWER: usize>
    BoundedString<UPPER, LOWER>
{
    pub fn new(
        value: impl Into<String>,
    ) -> Result<Self, StringLengthError> {
        const {
            assert!(LOWER <= UPPER, "lower bound exceeds upper bound")
        };
        let value = value.into();
        let actual_chars = value.chars().count();
        if !(LOWER..=UPPER).contains(&actual_chars) {
            return Err(StringLengthError {
                actual_chars,
                min_chars: LOWER,
                max_chars: UPPER,
            });
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_inner(self) -> String {
        self.0
    }

    pub fn char_count(&self) -> usize {
        self.0.chars().count()
    }
}

impl<const UPPER: usize> Default for BoundedString<UPPER, 0> {
    fn default() -> Self {
        Self(String::new())
    }
}

impl<const UPPER: usize, const LOWER: usize> Deref
    for BoundedString<UPPER, LOWER>
{
    type Target = str;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<const UPPER: usize, const LOWER: usize> AsRef<str>
    for BoundedString<UPPER, LOWER>
{
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl<const UPPER: usize, const LOWER: usize> fmt::Display
    for BoundedString<UPPER, LOWER>
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl<const UPPER: usize, const LOWER: usize>
    From<BoundedString<UPPER, LOWER>> for String
{
    fn from(value: BoundedString<UPPER, LOWER>) -> Self {
        value.0
    }
}

impl<const UPPER: usize, const LOWER: usize> TryFrom<String>
    for BoundedString<UPPER, LOWER>
{
    type Error = StringLengthError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl<const UPPER: usize, const LOWER: usize> TryFrom<&str>
    for BoundedString<UPPER, LOWER>
{
    type Error = StringLengthError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl<'de, const UPPER: usize, const LOWER: usize> Deserialize<'de>
    for BoundedString<UPPER, LOWER>
{
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        Self::new(String::deserialize(deserializer)?)
            .map_err(serde::de::Error::custom)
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
impl<const UPPER: usize, const LOWER: usize> Type<Postgres>
    for BoundedString<UPPER, LOWER>
{
    fn type_info() -> PgTypeInfo {
        <String as Type<Postgres>>::type_info()
    }

    fn compatible(ty: &PgTypeInfo) -> bool {
        <String as Type<Postgres>>::compatible(ty)
    }
}

#[cfg(feature = "sqlx")]
impl<'r, const UPPER: usize, const LOWER: usize> Decode<'r, Postgres>
    for BoundedString<UPPER, LOWER>
{
    fn decode(value: PgValueRef<'r>) -> Result<Self, BoxDynError> {
        Self::new(<String as Decode<'r, Postgres>>::decode(value)?)
            .map_err(Into::into)
    }
}

#[cfg(feature = "sqlx")]
impl<'q, const UPPER: usize, const LOWER: usize> Encode<'q, Postgres>
    for BoundedString<UPPER, LOWER>
{
    fn encode_by_ref(
        &self,
        buf: &mut PgArgumentBuffer,
    ) -> Result<IsNull, BoxDynError> {
        <String as Encode<'q, Postgres>>::encode_by_ref(&self.0, buf)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_character_bounds() {
        assert!(BoundedString::<4, 1>::new("abcd").is_ok());
        assert!(BoundedString::<4, 1>::new("").is_err());
        assert!(BoundedString::<4, 1>::new("abcde").is_err());
        assert!(BoundedString::<4, 4>::new("😀😀😀😀").is_ok());
        assert!(BoundedString::<4, 4>::new("😀😀😀😀😀").is_err());
    }

    #[test]
    fn deserialization_rejects_out_of_bounds_strings() {
        let encoded = postcard::to_allocvec(&"").unwrap();
        assert!(
            postcard::from_bytes::<BoundedString<4, 1>>(&encoded)
                .is_err()
        );
        let encoded = postcard::to_allocvec(&"abcde").unwrap();
        assert!(
            postcard::from_bytes::<BoundedString<4, 1>>(&encoded)
                .is_err()
        );
    }
}

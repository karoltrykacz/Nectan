use serde::{Deserialize, Deserializer, Serialize};
use std::fmt::Display;
use uuid::Uuid;

#[cfg_attr(feature = "sqlx", derive(sqlx::FromRow))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct Stars(u8);

impl Stars {
    pub fn new(v: u8) -> Option<Self> {
        (1..=5).contains(&v).then_some(Self(v))
    }
    pub fn get(self) -> u8 {
        self.0
    }
}

impl TryFrom<i16> for Stars {
    type Error = ();
    fn try_from(v: i16) -> Result<Self, ()> {
        u8::try_from(v).ok().and_then(Stars::new).ok_or(())
    }
}

impl Display for Stars {
    fn fmt(
        &self,
        f: &mut std::fmt::Formatter<'_>,
    ) -> std::fmt::Result {
        let amt = self.0;
        f.write_str(&format!("{amt} STARS"))
    }
}

impl<'de> Deserialize<'de> for Stars {
    fn deserialize<D: Deserializer<'de>>(
        d: D,
    ) -> Result<Self, D::Error> {
        let v = u8::deserialize(d)?;
        Stars::new(v).ok_or_else(|| {
            serde::de::Error::custom("Stars must be in range 1 - 5.")
        })
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ListStarredResponse {
    pub starred: Vec<(Uuid, Stars)>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct StarNodeRequest {
    pub node: Uuid,
    /// If the stars are None, node will be de-starred (all stars will be removed).
    pub stars: Option<Stars>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct BatchStarNodeRequest {
    pub starred: Vec<StarNodeRequest>,
}

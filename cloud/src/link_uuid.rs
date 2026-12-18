//! Custom constructed link_id that point to specific Nectan Cloud region.
//! First two bytes of random uuidv4 point to origin server.

use crate::region::Region;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use rand::RngExt;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::{fmt, str::FromStr};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "sqlx", derive(sqlx::Type))]
#[cfg_attr(feature = "sqlx", sqlx(transparent))]
pub struct LinkUuid(Uuid);

impl LinkUuid {
    pub fn new(region: Region) -> Self {
        let mut b = [0u8; 16];
        rand::rng().fill(&mut b);
        b[..2].copy_from_slice(&region.index().to_be_bytes());
        LinkUuid(Uuid::from_bytes(b))
    }

    pub fn uuid(&self) -> Uuid {
        self.0
    }

    /// #Returns
    /// Returns None if the region is unknown.
    pub fn from_uuid(u: Uuid) -> Option<Self> {
        let b = u.as_bytes();
        Region::from_index(u16::from_be_bytes([b[0], b[1]]))?;
        Some(LinkUuid(u))
    }

    pub fn region(&self) -> Region {
        let b = self.0.as_bytes();
        Region::from_index(u16::from_be_bytes([b[0], b[1]]))
            .expect("Validated on construction.")
    }
}

impl FromStr for LinkUuid {
    type Err = ();
    fn from_str(s: &str) -> Result<Self, ()> {
        let b: [u8; 16] = URL_SAFE_NO_PAD
            .decode(s)
            .map_err(|_| ())?
            .try_into()
            .map_err(|_| ())?;
        Self::from_uuid(Uuid::from_bytes(b)).ok_or(())
    }
}

impl fmt::Display for LinkUuid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&URL_SAFE_NO_PAD.encode(self.0.as_bytes()))
    }
}

impl Serialize for LinkUuid {
    fn serialize<S: Serializer>(
        &self,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for LinkUuid {
    fn deserialize<D: Deserializer<'de>>(
        d: D,
    ) -> Result<Self, D::Error> {
        let s = <&str>::deserialize(d)?;
        s.parse()
            .map_err(|_| serde::de::Error::custom("Invalid id"))
    }
}

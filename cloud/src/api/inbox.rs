//! Inbox for [`crate::api::share::SharedNode`]s.

use serde::{Deserialize, Serialize};
use std::fmt;

/// Absolute limit of items in inbox.
pub const ABSOLUTE_MAX_INBOX_ITEMS: u32 = 10_000;

/// One may make inbox private or turn it competely off.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
#[repr(i16)]
pub enum InboxAccessPolicy {
    /// Anyone with Nectan account may share files to you.
    Public,
    /// Only contacts may send files.
    Private,
    /// Dont't accept any files.
    Off,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct InboxConfiguration {
    pub inbox_access_policy: InboxAccessPolicy,
    pub inbox_limit: MaxInboxItems,
}

impl Default for InboxAccessPolicy {
    fn default() -> Self {
        Self::Private
    }
}

impl Default for InboxConfiguration {
    fn default() -> Self {
        Self {
            inbox_access_policy: InboxAccessPolicy::default(),
            inbox_limit: MaxInboxItems::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(try_from = "u32")]
pub struct MaxInboxItems(u32);

impl MaxInboxItems {
    pub fn new(items: u32) -> Result<Self, InvalidInboxLimit> {
        if (1..=ABSOLUTE_MAX_INBOX_ITEMS).contains(&items) {
            Ok(Self(items))
        } else {
            Err(InvalidInboxLimit(items))
        }
    }

    pub fn get(self) -> u32 {
        self.0
    }
}

impl Default for MaxInboxItems {
    fn default() -> Self {
        Self(ABSOLUTE_MAX_INBOX_ITEMS)
    }
}

impl TryFrom<u32> for MaxInboxItems {
    type Error = InvalidInboxLimit;

    fn try_from(items: u32) -> Result<Self, Self::Error> {
        Self::new(items)
    }
}

#[derive(Debug)]
pub struct InvalidInboxLimit(u32);

impl fmt::Display for InvalidInboxLimit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "inbox limit must be 1..={ABSOLUTE_MAX_INBOX_ITEMS}, got {}",
            self.0
        )
    }
}

impl std::error::Error for InvalidInboxLimit {}

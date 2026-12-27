//! Each download requires obtaining presigned url.

use chrono::Utc;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};
use uuid::Uuid;

/// Treats URLs as expired a bit early, so they wont't die in flight.
const MARGIN_NS: i64 = 30 * 1_000_000_000;

fn now_ns() -> i64 {
    Utc::now().timestamp_nanos_opt().unwrap()
}

struct CachedUrl {
    url: String,
    /// Unix time in nanoseconds.
    expires_at: i64,
}

#[derive(Clone, Default)]
pub struct CachedUrls {
    inner: Arc<Mutex<HashMap<Uuid, CachedUrl>>>,
}

impl CachedUrls {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add(
        &self,
        key: impl Into<Uuid>,
        url: impl Into<String>,
        ttl: Duration,
    ) {
        let ttl_ns =
            i64::try_from(ttl.as_nanos()).unwrap_or(i64::MAX);
        let entry = CachedUrl {
            url: url.into(),
            expires_at: now_ns().saturating_add(ttl_ns),
        };
        self.inner.lock().unwrap().insert(key.into(), entry);
    }

    /// Returns `None` if missing or expired.
    pub fn get(&self, key: &Uuid) -> Option<String> {
        let mut map = self.inner.lock().unwrap();
        let entry = map.get(key)?;

        if entry.expires_at.saturating_sub(MARGIN_NS) <= now_ns() {
            map.remove(key);
            return None;
        }
        Some(entry.url.clone())
    }
}

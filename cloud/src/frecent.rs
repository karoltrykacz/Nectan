use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Serialize, Deserialize)]
pub struct FrecentItem {
    pub id: Uuid,
    pub last_accessed: DateTime<Utc>,
    pub score: f32,
}

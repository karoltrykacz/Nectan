
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[repr(i16)]
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum MutatingOperation {
    Delete = 0,
    Upload = 1,
    Star = 2,
    Rename = 3,
    Copy = 4,
    CreateDir = 5,
    Move = 6,
    DeleteLink = 7,
    CreateLink = 8,
}

impl MutatingOperation {
    pub const fn code(self) -> i16 {
        self as i16
    }
}

impl TryFrom<i16> for MutatingOperation {
    type Error = i16;
    fn try_from(v: i16) -> Result<Self, i16> {
        Ok(match v {
            0 => Self::Delete,
            1 => Self::Upload,
            2 => Self::Star,
            3 => Self::Rename,
            4 => Self::Copy,
            5 => Self::CreateDir,
            6 => Self::Move,
            7 => Self::DeleteLink,
            8 => Self::CreateLink,
            other => return Err(other),
        })
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "sqlx", derive(sqlx::FromRow))]
pub struct ActivityLog {
    pub operation: MutatingOperation,
    pub timestamp: DateTime<Utc>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ListActivityLogRequest {
    pub offset: u32,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ListActivityLogResponse {
    pub inner: Vec<ActivityLog>,
    pub offset: u32,
}

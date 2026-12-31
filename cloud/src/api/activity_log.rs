use crate::bounded_vec::BoundedVec;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const ACTIVITY_PAGE_SIZE: usize = 400;

#[repr(i16)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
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
    Trash = 9,
    Unstar = 10,
    DeleteVersion = 11,
    PruneVersions = 12,
    AddMember = 13,
    RemoveMember = 14,
    ChangeMemberRole = 15,
    CreateDrive = 16,
}

impl MutatingOperation {
    pub const fn code(self) -> i16 {
        self as i16
    }
}

impl TryFrom<i16> for MutatingOperation {
    type Error = i16;

    fn try_from(value: i16) -> Result<Self, Self::Error> {
        Ok(match value {
            0 => Self::Delete,
            1 => Self::Upload,
            2 => Self::Star,
            3 => Self::Rename,
            4 => Self::Copy,
            5 => Self::CreateDir,
            6 => Self::Move,
            7 => Self::DeleteLink,
            8 => Self::CreateLink,
            9 => Self::Trash,
            10 => Self::Unstar,
            11 => Self::DeleteVersion,
            12 => Self::PruneVersions,
            13 => Self::AddMember,
            14 => Self::RemoveMember,
            15 => Self::ChangeMemberRole,
            16 => Self::CreateDrive,
            other => return Err(other),
        })
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivityTarget {
    pub node_id: Option<Uuid>,
    pub version_id: Option<Uuid>,
    pub link_id: Option<Uuid>,
    pub member_user_id: Option<Uuid>,
}

impl ActivityTarget {
    pub const fn node(node_id: Uuid) -> Self {
        Self {
            node_id: Some(node_id),
            version_id: None,
            link_id: None,
            member_user_id: None,
        }
    }

    pub const fn version(node_id: Uuid, version_id: Uuid) -> Self {
        Self {
            node_id: Some(node_id),
            version_id: Some(version_id),
            link_id: None,
            member_user_id: None,
        }
    }

    pub const fn link(node_id: Uuid, link_id: Uuid) -> Self {
        Self {
            node_id: Some(node_id),
            version_id: None,
            link_id: Some(link_id),
            member_user_id: None,
        }
    }

    pub const fn member(member_user_id: Uuid) -> Self {
        Self {
            node_id: None,
            version_id: None,
            link_id: None,
            member_user_id: Some(member_user_id),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivityLog {
    pub id: Uuid,
    pub drive_id: Uuid,
    pub actor_user_id: Option<Uuid>,
    pub operation: MutatingOperation,
    pub timestamp: DateTime<Utc>,
    pub revision: u64,
    pub target: ActivityTarget,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivityCursor {
    pub timestamp: DateTime<Utc>,
    pub id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ListActivityLogRequest {
    pub drive_id: Uuid,
    pub cursor: Option<ActivityCursor>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ListActivityLogResponse {
    pub inner: BoundedVec<ActivityLog, ACTIVITY_PAGE_SIZE>,
    pub next_cursor: Option<ActivityCursor>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operation_codes_round_trip() {
        for code in 0..=16 {
            let operation = MutatingOperation::try_from(code).unwrap();
            assert_eq!(operation.code(), code);
        }
        assert_eq!(MutatingOperation::try_from(17), Err(17));
    }
}

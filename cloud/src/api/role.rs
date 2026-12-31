use std::{fmt, str::FromStr};

use serde::{Deserialize, Serialize};

/// Shared drive access specifier.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    PartialOrd,
    Ord,
    Hash,
)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// **Viewer**
    ///
    /// Can open, view or download files.
    Viewer = 0,

    /// **Commenter**
    ///
    /// Can open, view, download and leave comments on files.
    Commenter = 1,

    /// **Editor**
    ///
    /// Can edit, create and upload files. Cannot move or trash any files.
    Editor = 2,

    /// **Content manager**
    ///
    /// Can move and trash content.
    ContentManager = 3,

    /// **Manager**
    ///
    /// Can manage members, modify drive settings, and permanently delete content.
    Manager = 4,

    /// **Owner**
    ///
    /// Posseses full control over the drive, including
    /// sharing, permanent drive deletion and ownership transfer.
    Owner = 5,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Permission {
    View = 0,
    Download = 1,
    Comment = 2,
    Edit = 3,
    Create = 4,
    Upload = 5,
    Move = 6,
    Trash = 7,
    Restore = 8,
    ManageMembers = 9,
    ModifySettings = 10,
    DeletePermanently = 11,
    TransferOwnership = 12,
    RenameDrive = 13,
    DeleteDrive = 14,
}

impl Permission {
    pub const fn min_role(self) -> Role {
        use Permission::*;

        match self {
            View | Download => Role::Viewer,
            Comment => Role::Commenter,
            Edit | Create | Upload => Role::Editor,
            Move | Trash | Restore => Role::ContentManager,
            ManageMembers | ModifySettings | DeletePermanently => {
                Role::Manager
            }
            RenameDrive | DeleteDrive | TransferOwnership => {
                Role::Owner
            }
        }
    }
}

impl Role {
    pub const ALL: [Role; 6] = [
        Role::Viewer,
        Role::Commenter,
        Role::Editor,
        Role::ContentManager,
        Role::Manager,
        Role::Owner,
    ];

    pub const fn can(self, permission: Permission) -> bool {
        self as u8 >= permission.min_role() as u8
    }

    /// Add (`from = None`), change, or remove (`to = None`) a member.
    /// Nobody can touch or grant a role above their own.
    pub fn can_change_member(
        self,
        from: Option<Role>,
        to: Option<Role>,
    ) -> bool {
        self.can(Permission::ManageMembers)
            && from.max(to) <= Some(self)
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Role::Viewer => "viewer",
            Role::Commenter => "commenter",
            Role::Editor => "editor",
            Role::ContentManager => "content_manager",
            Role::Manager => "manager",
            Role::Owner => "owner",
        }
    }
}

impl fmt::Display for Role {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidRole;

impl fmt::Display for InvalidRole {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("invalid role")
    }
}

impl std::error::Error for InvalidRole {}

impl FromStr for Role {
    type Err = InvalidRole;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Role::ALL
            .into_iter()
            .find(|r| r.as_str() == s)
            .ok_or(InvalidRole)
    }
}

impl TryFrom<u8> for Role {
    type Error = InvalidRole;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        Role::ALL.get(value as usize).copied().ok_or(InvalidRole)
    }
}

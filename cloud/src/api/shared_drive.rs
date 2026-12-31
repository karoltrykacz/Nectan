use crate::{
    api::share::ML_KEM_1024_CT_LEN,
    api::{Node, NodeType, role::Role},
    bounded_vec::BoundedVec,
    crypto::{Key, SealedKey},
};
use email_address::EmailAddress;
use serde::{Deserialize, Serialize};
use serde_with::{Bytes, serde_as};
use std::{collections::HashSet, fmt};
use uuid::Uuid;

pub const INITIAL_DRIVE_KEY_VERSION: u64 = 1;
pub const MAX_SHARED_DRIVE_MEMBERS: usize = 100;
pub const MAX_SHARED_DRIVES: usize = 100;

#[serde_as]
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DriveKeyEnvelope {
    pub drive_id: Uuid,
    pub recipient_user_id: Uuid,
    pub key_version: u64,
    #[serde_as(as = "Bytes")]
    pub ct: [u8; ML_KEM_1024_CT_LEN],
    pub sealed_drive_key: Key<SealedKey>,
}

impl DriveKeyEnvelope {
    pub fn validate(&self) -> Result<(), SharedDriveError> {
        if self.key_version == 0
            || self.drive_id.is_nil()
            || self.recipient_user_id.is_nil()
        {
            return Err(SharedDriveError::InvalidEnvelope);
        }
        Ok(())
    }
}

impl fmt::Debug for DriveKeyEnvelope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DriveKeyEnvelope")
            .field("drive_id", &self.drive_id)
            .field("recipient_user_id", &self.recipient_user_id)
            .field("key_version", &self.key_version)
            .field("ct", &"<redacted-ml-kem-ciphertext>")
            .field("sealed_drive_key", &"<redacted-sealed-key>")
            .finish()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct DriveMember {
    pub user_id: Uuid,
    pub email: EmailAddress,
    pub role: Role,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct DriveMemberRequest {
    pub email: EmailAddress,
    pub role: Role,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DriveSummary {
    pub root: Node,
    pub key_version: u64,
    pub members: BoundedVec<DriveMember, MAX_SHARED_DRIVE_MEMBERS, 2>,
    /// Envelope addressed to the user receiving this summary.
    pub key_envelope: DriveKeyEnvelope,
}

impl DriveSummary {
    pub fn drive_id(&self) -> Uuid {
        self.root.id
    }

    pub fn role_for(&self, user_id: Uuid) -> Option<Role> {
        self.members
            .iter()
            .find(|member| member.user_id == user_id)
            .map(|member| member.role)
    }

    pub fn validate(&self) -> Result<(), SharedDriveError> {
        validate_root(&self.root, self.key_version)?;
        self.key_envelope.validate()?;
        if self.key_envelope.drive_id != self.drive_id()
            || self.key_envelope.key_version != self.key_version
            || self
                .role_for(self.key_envelope.recipient_user_id)
                .is_none()
        {
            return Err(SharedDriveError::InvalidEnvelope);
        }
        if self
            .members
            .iter()
            .filter(|member| member.role == Role::Owner)
            .count()
            != 1
        {
            return Err(SharedDriveError::InvalidMembership);
        }
        validate_unique_members(
            self.members
                .iter()
                .map(|member| (member.user_id, member.email.clone())),
        )
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CreateDriveMember {
    pub member: DriveMember,
    pub key_envelope: DriveKeyEnvelope,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CreateSharedDriveRequest {
    pub root: Node,
    pub key_version: u64,
    pub members:
        BoundedVec<CreateDriveMember, MAX_SHARED_DRIVE_MEMBERS, 2>,
    pub auth_hash: blake3::Hash,
}

impl CreateSharedDriveRequest {
    pub fn validate(&self) -> Result<(), SharedDriveError> {
        validate_root(&self.root, self.key_version)?;
        if self.members.is_empty()
            || self
                .members
                .iter()
                .filter(|member| member.member.role == Role::Owner)
                .count()
                != 1
        {
            return Err(SharedDriveError::InvalidMembership);
        }
        validate_unique_members(self.members.iter().map(|member| {
            (member.member.user_id, member.member.email.clone())
        }))?;
        for member in self.members.iter() {
            member.key_envelope.validate()?;
            if member.key_envelope.drive_id != self.root.id
                || member.key_envelope.recipient_user_id
                    != member.member.user_id
                || member.key_envelope.key_version != self.key_version
            {
                return Err(SharedDriveError::InvalidEnvelope);
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SharedDriveListResponse {
    pub drives: BoundedVec<DriveSummary, MAX_SHARED_DRIVES>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DriveKeyRequest {
    pub drive_id: Uuid,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AddDriveMemberRequest {
    pub drive_id: Uuid,
    pub key_version: u64,
    pub member: DriveMember,
    pub key_envelope: DriveKeyEnvelope,
}

impl AddDriveMemberRequest {
    pub fn validate(&self) -> Result<(), SharedDriveError> {
        self.key_envelope.validate()?;
        if self.drive_id != self.key_envelope.drive_id
            || self.key_version != self.key_envelope.key_version
            || self.member.user_id
                != self.key_envelope.recipient_user_id
            || self.member.role == Role::Owner
        {
            return Err(SharedDriveError::InvalidEnvelope);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RemoveDriveMemberRequest {
    pub drive_id: Uuid,
    pub user_id: Uuid,
    pub key_version: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ChangeDriveMemberRoleRequest {
    pub drive_id: Uuid,
    pub user_id: Uuid,
    pub role: Role,
    pub key_version: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DriveMembershipResponse {
    pub drive: DriveSummary,
}

#[derive(Debug, Serialize, Deserialize, thiserror::Error)]
pub enum SharedDriveError {
    #[error("Shared drive not found.")]
    DriveNotFound,
    #[error("Recipient is not registered in Nectan.")]
    RecipientNotFound,
    #[error("User is already a member of this drive.")]
    AlreadyMember,
    #[error("User is not a member of this drive.")]
    NotMember,
    #[error("Insufficient permissions for this drive operation.")]
    PermissionDenied,
    #[error(
        "The drive key version changed; refresh the drive and retry."
    )]
    KeyVersionMismatch,
    #[error("Invalid drive membership.")]
    InvalidMembership,
    #[error("Invalid drive key envelope.")]
    InvalidEnvelope,
    #[error("Failed to decrypt the shared drive key.")]
    KeyDecryption,
    #[error("The drive owner cannot be removed or demoted.")]
    OwnerRequired,
    #[error(
        "The account already belongs to the maximum number of shared drives."
    )]
    SharedDriveLimitReached,
    #[error(
        "A shared drive must contain at least one member other than its owner."
    )]
    MemberRequired,
    #[error(transparent)]
    #[serde(skip)]
    Other(#[from] anyhow::Error),
}

fn validate_root(
    root: &Node,
    key_version: u64,
) -> Result<(), SharedDriveError> {
    if root.id.is_nil()
        || root.parent_id.is_some()
        || root.node_type != NodeType::Directory
        || key_version == 0
    {
        return Err(SharedDriveError::InvalidMembership);
    }
    Ok(())
}

fn validate_unique_members(
    members: impl IntoIterator<Item = (Uuid, EmailAddress)>,
) -> Result<(), SharedDriveError> {
    let mut user_ids = HashSet::new();
    let mut emails = HashSet::new();
    for (user_id, email) in members {
        if user_id.is_nil()
            || !user_ids.insert(user_id)
            || !emails.insert(email)
        {
            return Err(SharedDriveError::InvalidMembership);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        crypto::{Key, PlainKey},
        filename::{FileName, PlainText},
    };

    fn envelope(
        drive_id: Uuid,
        recipient_user_id: Uuid,
    ) -> DriveKeyEnvelope {
        DriveKeyEnvelope {
            drive_id,
            recipient_user_id,
            key_version: INITIAL_DRIVE_KEY_VERSION,
            ct: [7; ML_KEM_1024_CT_LEN],
            sealed_drive_key: Key::<PlainKey>::generate().seal(
                drive_id,
                &Key::<PlainKey>::generate().cipher(),
            ),
        }
    }

    fn root(drive_id: Uuid) -> Node {
        let key = Key::<PlainKey>::generate();
        let wrapping = Key::<PlainKey>::generate();
        Node {
            id: drive_id,
            parent_id: None,
            node_type: NodeType::Directory,
            sealed_key: key.seal(drive_id, &wrapping.cipher()),
            sealed_name: FileName::<PlainText>::new("drive")
                .unwrap()
                .seal(drive_id, &key.cipher()),
            size: 0,
            epoch: 0,
            name_hash: blake3::hash(b"drive"),
            deleted_at: None,
        }
    }

    #[test]
    fn create_request_validates_member_and_envelope_bindings() {
        let drive_id = Uuid::new_v4();
        let user_id = Uuid::new_v4();
        let email = "owner@example.com".parse().unwrap();
        let other_id = Uuid::new_v4();
        let mut request = CreateSharedDriveRequest {
            root: root(drive_id),
            key_version: INITIAL_DRIVE_KEY_VERSION,
            members: BoundedVec::from_array([
                CreateDriveMember {
                    member: DriveMember {
                        user_id,
                        email,
                        role: Role::Owner,
                    },
                    key_envelope: envelope(drive_id, user_id),
                },
                CreateDriveMember {
                    member: DriveMember {
                        user_id: other_id,
                        email: "member@example.com".parse().unwrap(),
                        role: Role::Viewer,
                    },
                    key_envelope: envelope(drive_id, other_id),
                },
            ]),
            auth_hash: blake3::hash(b"nonce"),
        };
        request.validate().unwrap();

        request
            .members
            .get_mut(0)
            .unwrap()
            .key_envelope
            .recipient_user_id = Uuid::new_v4();
        assert!(matches!(
            request.validate(),
            Err(SharedDriveError::InvalidEnvelope)
        ));
    }

    #[test]
    fn member_collections_are_bounded_during_deserialization() {
        let members = vec![
            DriveMember {
                user_id: Uuid::new_v4(),
                email: "member@example.com".parse().unwrap(),
                role: Role::Viewer,
            };
            MAX_SHARED_DRIVE_MEMBERS + 1
        ];
        let encoded = postcard::to_allocvec(&members).unwrap();
        let decoded: Result<
            BoundedVec<DriveMember, MAX_SHARED_DRIVE_MEMBERS>,
            _,
        > = postcard::from_bytes(&encoded);
        assert!(decoded.is_err());
    }

    #[test]
    fn envelope_debug_redacts_secret_material() {
        let value = envelope(Uuid::new_v4(), Uuid::new_v4());
        let debug = format!("{value:?}");
        assert!(debug.contains("redacted-ml-kem-ciphertext"));
        assert!(debug.contains("redacted-sealed-key"));
        assert!(!debug.contains("sealed_drive_key: Key"));
    }
}

use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize)]
pub struct CloudDriveStats {
    pub files: u32,
    pub directories: u32,
    /// In bytes.
    pub total_space: u64,
    /// In bytes.
    pub avaliable_space: u64,
}

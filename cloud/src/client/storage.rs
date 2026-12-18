//! Flexible Content Adressed Storage.

use crate::client::CloudClient;
use std::{any, path::PathBuf};
use tokio::fs::{self, File, OpenOptions};
use uuid::Uuid;

pub struct StorageConfig {
    /// Maximum size of files cached on local filesystem.
    max_size: u64,
    /// If enabled client will search local network.
    pull_from_nearby: bool,
}

impl CloudClient {
    /// # Opens
    /// Opens an existing file for reading.
    pub async fn read_file(
        hash: blake3::Hash,
    ) -> std::io::Result<File> {
        // Seach

        File::open(Self::file_path(hash)).await
    }

    /// Create (or truncate) a file and return a handle for writing.
    pub async fn write_file(
        hash: blake3::Hash,
    ) -> std::io::Result<File> {
        OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(Self::file_path(hash))
            .await
    }

    /// Creates local directory in which the files will be stored.
    pub fn ensure_storage_exists() {
        std::fs::create_dir_all(Self::storage_dir());
    }

    pub fn set_storage_config(
        config: StorageConfig,
    ) -> anyhow::Result<()> {
        Ok(())
    }

    pub fn storage_dir() -> PathBuf {
        dirs::data_dir()
            .expect("no data dir")
            .join("Nectan/internal_storage")
    }

    fn file_path(hash: blake3::Hash) -> PathBuf {
        Self::storage_dir().join(hash.to_string())
    }
}

use std::{fs::Metadata, path::Path, time::UNIX_EPOCH};

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub struct FileSnapshot {
    mtime_ns: u64,
    size: u64,
}

impl FileSnapshot {
    pub async fn take(
        file: &tokio::fs::File,
    ) -> std::io::Result<Self> {
        let meta = file.metadata().await?;
        let mtime_ns = meta
            .modified()?
            .duration_since(UNIX_EPOCH)
            .map_err(std::io::Error::other)?
            .as_nanos() as u64;
        let size = meta.len();
        Ok(FileSnapshot { mtime_ns, size })
    }

    pub fn new(meta: &Metadata) -> std::io::Result<Self> {
        let mtime_ns = meta
            .modified()?
            .duration_since(UNIX_EPOCH)
            .map_err(std::io::Error::other)?
            .as_nanos() as u64;
        let size = meta.len();
        Ok(FileSnapshot { mtime_ns, size })
    }

    pub async fn ensure_unchanged(
        &self,
        path: impl AsRef<Path>,
    ) -> std::io::Result<()> {
        let meta = tokio::fs::metadata(path).await?;
        if Self::new(&meta)? == *self {
            Ok(())
        } else {
            Err(std::io::Error::other("File changed."))
        }
    }

    pub fn size(&self) -> u64 {
        self.size
    }

    pub fn mtime_ns(&self) -> u64 {
        self.mtime_ns
    }
}

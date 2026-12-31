#![cfg(target_os = "linux")]

use cloud_client::{client::CloudClient, mount::fuse::Filesystem};
use fuser::BackgroundSession;
use std::sync::Arc;
use tempfile::TempDir;
use uuid::Uuid;

struct Mounted {
    session: BackgroundSession,
    directory: TempDir,
}

impl Mounted {
    fn path(&self) -> &std::path::Path {
        self.directory.path()
    }
}

async fn mount_client() -> anyhow::Result<Mounted> {
    let client = Arc::new(CloudClient::new()?);
    CloudClient::authorize(client.clone()).await?;
    client.clone().sync().await?;
    let directory = tempfile::tempdir()?;
    let session = Filesystem::new(client).mount(directory.path())?;
    Ok(Mounted { session, directory })
}

fn unique_name(operation: &str) -> String {
    format!("{operation}-{}", Uuid::new_v4())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn creates_a_directory() -> anyhow::Result<()> {
    let mounted = mount_client().await?;
    let path = mounted.path().join(unique_name("create"));

    std::fs::create_dir(&path)?;

    assert!(path.is_dir());
    std::fs::remove_dir(path)?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn renames_a_directory() -> anyhow::Result<()> {
    let mounted = mount_client().await?;
    let old_path = mounted.path().join(unique_name("before-rename"));
    let new_path = mounted.path().join(unique_name("after-rename"));
    std::fs::create_dir(&old_path)?;

    std::fs::rename(&old_path, &new_path)?;

    assert!(!old_path.try_exists()?);
    assert!(new_path.is_dir());
    std::fs::remove_dir(new_path)?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn moves_a_directory() -> anyhow::Result<()> {
    let mounted = mount_client().await?;
    let source = mounted.path().join(unique_name("move-source"));
    let destination =
        mounted.path().join(unique_name("move-destination"));
    let child = source.join(unique_name("move-child"));
    let moved = destination.join(child.file_name().unwrap());
    std::fs::create_dir(&source)?;
    std::fs::create_dir(&destination)?;
    std::fs::create_dir(&child)?;

    std::fs::rename(&child, &moved)?;

    assert!(!child.try_exists()?);
    assert!(moved.is_dir());
    std::fs::remove_dir(moved)?;
    std::fs::remove_dir(source)?;
    std::fs::remove_dir(destination)?;
    Ok(())
}

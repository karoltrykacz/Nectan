use std::{
    collections::HashSet, path::Path, sync::Arc, time::Duration,
};

use anyhow::Context;
use cloud_client::{
    api::{Node, uploads::MIN_PART_SIZE, versions::NodeVersion},
    client::CloudClient,
    crypto::CHUNK_LEN,
};
use uuid::Uuid;

static TEST_LOCK: tokio::sync::Mutex<()> =
    tokio::sync::Mutex::const_new(());

struct WorkerGuard(tokio::task::JoinHandle<anyhow::Result<()>>);

impl Drop for WorkerGuard {
    fn drop(&mut self) {
        self.0.abort();
    }
}

async fn client() -> anyhow::Result<Arc<CloudClient>> {
    let client = Arc::new(CloudClient::new()?);
    CloudClient::authorize(client.clone()).await?;
    client.clone().sync().await?;
    client.sync_node(client.root_node_id()).await?;
    Ok(client)
}

fn contents(len: usize) -> Vec<u8> {
    (0..len).map(|index| (index % 251) as u8).collect()
}

async fn upload_file(
    client: &Arc<CloudClient>,
    path: &Path,
) -> anyhow::Result<(Node, NodeVersion)> {
    let root = client.root_node_id();
    let existing: HashSet<Uuid> = client
        .fetch_dir(root)
        .await?
        .children
        .into_iter()
        .map(|node| node.id)
        .collect();

    let worker =
        WorkerGuard(tokio::spawn(client.clone().run_upload_worker()));
    tokio::task::yield_now().await;
    client.shedule_upload(root, path).await?;

    let node =
        tokio::time::timeout(Duration::from_secs(120), async {
            loop {
                let response = client.fetch_dir(root).await?;
                if let Some(node) = response
                    .children
                    .into_iter()
                    .find(|node| !existing.contains(&node.id))
                {
                    return Ok::<Node, anyhow::Error>(node);
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await
        .context("Timed out waiting for upload completion")??;
    drop(worker);

    client.sync_node(node.id).await?;
    let version =
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if let Ok(version) =
                    client.fetch_latest_version(node.id).await
                {
                    return version;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .context("Timed out waiting for uploaded version")?;
    Ok((node, version))
}

async fn assert_round_trip(
    file_name: &str,
    len: usize,
) -> anyhow::Result<()> {
    let client = client().await?;
    let directory = tempfile::tempdir()?;
    let path = directory.path().join(file_name);
    let expected = contents(len);
    tokio::fs::write(&path, &expected).await?;

    let (node, version) = upload_file(&client, &path).await?;
    let downloaded = client
        .read(node.id, version.version_id, 0, expected.len() as u64)
        .await?;

    assert_eq!(version.size, expected.len() as i64);
    assert_eq!(downloaded.as_ref(), expected.as_slice());
    client.delete_node(node.id).await?;
    Ok(())
}

#[tokio::test]
async fn small_file_upload_download_round_trip() -> anyhow::Result<()>
{
    let _guard = TEST_LOCK.lock().await;
    assert_round_trip("small.bin", CHUNK_LEN as usize + 123).await
}

#[tokio::test]
async fn multipart_file_upload_download_round_trip()
-> anyhow::Result<()> {
    let _guard = TEST_LOCK.lock().await;
    assert_round_trip(
        "multipart.bin",
        MIN_PART_SIZE as usize + CHUNK_LEN as usize + 123,
    )
    .await
}

#[tokio::test]
async fn read_returns_requested_range_and_stops_at_eof()
-> anyhow::Result<()> {
    let _guard = TEST_LOCK.lock().await;
    let client = client().await?;
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("read.bin");
    let expected = contents(
        MIN_PART_SIZE as usize + CHUNK_LEN as usize * 2 + 257,
    );
    tokio::fs::write(&path, &expected).await?;
    let (node, version) = upload_file(&client, &path).await?;

    let offset = CHUNK_LEN - 19;
    let size = CHUNK_LEN + 87;
    let read = client
        .read(node.id, version.version_id, offset, size)
        .await?;
    assert_eq!(
        read.as_ref(),
        &expected[offset as usize..(offset + size) as usize]
    );

    let eof_offset = expected.len() as u64 - 11;
    let tail = client
        .read(node.id, version.version_id, eof_offset, 100)
        .await?;
    assert_eq!(tail.as_ref(), &expected[expected.len() - 11..]);

    let empty = client
        .read(node.id, version.version_id, expected.len() as u64, 100)
        .await?;
    assert!(empty.is_empty());

    client.delete_node(node.id).await?;
    Ok(())
}

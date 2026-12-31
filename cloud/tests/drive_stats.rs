use anyhow::bail;
use cloud_client::{
    api::{Node, NodeType, stats::CloudDriveStats},
    client::CloudClient,
};
use std::{
    collections::HashSet,
    sync::Arc,
    time::{Duration, Instant},
};
use uuid::Uuid;

async fn client() -> anyhow::Result<Arc<CloudClient>> {
    let client = Arc::new(CloudClient::new()?);
    CloudClient::authorize(client.clone()).await?;
    client.clone().sync().await?;
    client.sync_node(client.root_node_id()).await?;
    Ok(client)
}

async fn wait_for_stats(
    client: &CloudClient,
    description: &str,
    predicate: impl Fn(&CloudDriveStats) -> bool,
) -> anyhow::Result<CloudDriveStats> {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let stats = client.fetch_stats().await?;
        if predicate(&stats) {
            return Ok(stats);
        }
        if Instant::now() >= deadline {
            bail!(
                "timed out waiting for stats: {description}; latest: {stats:?}"
            );
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn wait_for_new_node(
    client: &CloudClient,
    parent: Uuid,
    existing: HashSet<Uuid>,
) -> anyhow::Result<Node> {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(node) = client
            .fetch_dir(parent)
            .await?
            .children
            .into_iter()
            .find(|node| !existing.contains(&node.id))
        {
            return Ok(node);
        }
        if Instant::now() >= deadline {
            bail!("timed out waiting for uploaded node");
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test]
async fn drive_stats_follow_node_lifecycle() -> anyhow::Result<()> {
    let client = client().await?;
    let root = client.root_node_id();
    let initial = client.fetch_stats().await?;

    let directory = client
        .create_dir(root, format!("stats-{}", Uuid::new_v4()))
        .await?;
    let after_directory =
        wait_for_stats(&client, "directory increment", |stats| {
            stats.directories == initial.directories + 1
        })
        .await?;
    assert_eq!(after_directory.files, initial.files);

    client.delete_node(directory.id).await?;
    wait_for_stats(&client, "directory hard deletion", |stats| {
        stats.directories == initial.directories
    })
    .await?;

    let existing: HashSet<Uuid> = client
        .fetch_dir(root)
        .await?
        .children
        .into_iter()
        .map(|node| node.id)
        .collect();
    let before_file = client.fetch_stats().await?;
    let contents = vec![42; 128 * 1024];
    let directory = tempfile::tempdir()?;
    let path =
        directory.path().join(format!("stats-{}", Uuid::new_v4()));
    std::fs::write(&path, &contents)?;
    client.shedule_upload(root, &path).await?;
    let worker = tokio::spawn(client.clone().run_upload_worker());

    let uploaded = wait_for_new_node(&client, root, existing).await?;
    assert_eq!(uploaded.node_type, NodeType::File);
    let after_upload = wait_for_stats(
        &client,
        "file increment and size update",
        |stats| {
            stats.files == before_file.files + 1
                && before_file.total_space - stats.avaliable_space
                    >= before_file.total_space
                        - before_file.avaliable_space
                        + contents.len() as u64
        },
    )
    .await?;
    assert_eq!(
        before_file.total_space - before_file.avaliable_space
            + contents.len() as u64,
        after_upload.total_space - after_upload.avaliable_space
    );

    client.delete_node(uploaded.id).await?;
    wait_for_stats(&client, "file hard deletion", |stats| {
        stats.files == before_file.files
            && stats.avaliable_space == before_file.avaliable_space
    })
    .await?;

    worker.abort();
    Ok(())
}

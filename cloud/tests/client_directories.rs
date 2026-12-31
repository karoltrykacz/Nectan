use anyhow::Context;
use cloud_client::{
    api::Node,
    client::CloudClient,
    filename::{FileName, PlainText},
};
use std::sync::Arc;
use uuid::Uuid;

async fn client() -> anyhow::Result<Arc<CloudClient>> {
    let client = Arc::new(CloudClient::new()?);
    CloudClient::authorize(client.clone()).await?;
    client.clone().sync().await?;
    client.sync_node(client.root_node_id()).await?;
    Ok(client)
}

fn unique_name(operation: &str) -> String {
    format!("{operation}-{}", Uuid::new_v4())
}

async fn remote_child(
    client: &CloudClient,
    parent: Uuid,
    child: Uuid,
) -> anyhow::Result<Node> {
    client
        .fetch_dir(parent)
        .await?
        .children
        .into_iter()
        .find(|node| node.id == child)
        .with_context(|| {
            format!("Remote node {child} not found in {parent}")
        })
}

async fn assert_local_matches_remote(
    client: &CloudClient,
    parent: Uuid,
    child: Uuid,
) -> anyhow::Result<()> {
    let remote = remote_child(client, parent, child).await?;
    let local = client
        .get_node(child)
        .await?
        .with_context(|| format!("Local node {child} not found"))?;
    assert_eq!(local, remote);
    Ok(())
}

async fn assert_created_locally(
    client: &CloudClient,
    created: &Node,
) -> anyhow::Result<()> {
    let local =
        client.get_node(created.id).await?.with_context(|| {
            format!("Local node {} not found", created.id)
        })?;
    assert_eq!(local, *created);
    assert_local_matches_remote(
        client,
        created.parent_id.unwrap(),
        created.id,
    )
    .await
}

#[tokio::test]
async fn creates_a_directory_and_updates_local_database()
-> anyhow::Result<()> {
    let client = client().await?;
    let root = client.root_node_id();

    let created =
        client.create_dir(root, unique_name("create")).await?;

    assert_created_locally(&client, &created).await?;
    client.delete_node(created.id).await?;
    Ok(())
}

#[tokio::test]
async fn renames_a_directory_and_updates_local_database()
-> anyhow::Result<()> {
    let client = client().await?;
    let root = client.root_node_id();
    let created = client
        .create_dir(root, unique_name("before-rename"))
        .await?;
    assert_created_locally(&client, &created).await?;

    client
        .rename_node(
            &created,
            FileName::<PlainText>::new(unique_name("after-rename"))?,
        )
        .await?;

    let remote = remote_child(&client, root, created.id).await?;
    assert_ne!(remote.sealed_name, created.sealed_name);
    let local = client.get_node(created.id).await?.unwrap();
    assert_eq!(local, remote);
    client.delete_node(created.id).await?;
    Ok(())
}

#[tokio::test]
async fn moves_a_directory_and_updates_local_database()
-> anyhow::Result<()> {
    let client = client().await?;
    let root = client.root_node_id();
    let source =
        client.create_dir(root, unique_name("move-source")).await?;
    assert_created_locally(&client, &source).await?;
    let destination = client
        .create_dir(root, unique_name("move-destination"))
        .await?;
    assert_created_locally(&client, &destination).await?;
    let child = client
        .create_dir(source.id, unique_name("move-child"))
        .await?;
    assert_created_locally(&client, &child).await?;

    client.move_node(child.id, destination.id).await?;

    assert_eq!(
        remote_child(&client, destination.id, child.id)
            .await?
            .parent_id,
        Some(destination.id)
    );
    assert_local_matches_remote(&client, destination.id, child.id)
        .await?;
    client.delete_node(child.id).await?;
    client.delete_node(source.id).await?;
    client.delete_node(destination.id).await?;
    Ok(())
}

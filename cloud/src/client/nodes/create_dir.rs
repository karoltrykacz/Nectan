use crate::{
    api::{CreateDirectoryRequest, Node, NodeType},
    client::CloudClient,
    crypto::{Key, PlainKey},
    filename::{FileName, PlainText},
};
use tracing::{debug, info, warn};
use uuid::Uuid;

impl CloudClient {
    /// Create new directory.
    pub async fn create_dir(
        &self,
        parent_id: Uuid,
        name: impl Into<String>,
    ) -> anyhow::Result<Node> {
        debug!("Creating directory.");
        let name = FileName::<PlainText>::new(name)?;

        // Create new random key.
        // Data encryption key is used to encrypt directory name and wrap direct children keys.
        let key = Key::<PlainKey>::generate();

        let r = self.obtain_nonce().await?;
        let node_id = r.nonce;
        let parent_key = self.get_key(parent_id).await?;
        let parent_cipher = parent_key.cipher();

        // Create keyed hash using derived secret from parent dir stable data encryption key.
        let name_hash_key =
            blake3::derive_key("name-hash", parent_key.as_bytes());
        let name_hash = name.hash(&name_hash_key);

        if let Some(already_existing) =
            self.database.check_if_taken(parent_id, name_hash).await?
        {
            warn!("Directory already exists.");
            return Ok(already_existing);
        }

        // Seal directory name with DEK.
        let sealed_name = name.seal(node_id, &key.cipher());

        // Seal directory DEK with parent directory DEK.
        let sealed_key = key.seal(node_id, &parent_cipher);

        let node = Node {
            id: node_id,
            name_hash,
            parent_id: Some(parent_id),
            node_type: NodeType::Directory,
            sealed_name,
            sealed_key,
            owner: self.user_id,
            epoch: 0,
            size: 0,
            deleted_at: None,
        };

        let r = CreateDirectoryRequest {
            node,
            auth_hash: r.hash,
        };
        // Finally send prepared folder to the server.
        self.post::<_, Node>("nodes/create_dir", &r).await?;
        self.or_sync(node_id, self.database.insert_node(&r.node))
            .await;
        info!("Created directory [{name}]");

        Ok(r.node)
    }
}

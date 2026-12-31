//! Key Management Service

use crate::api::Node;
use crate::api::nodes::FetchPathRequest;
use crate::client::CloudClient;
use crate::crypto::{Key, PlainKey};
use chacha20poly1305::{ChaCha20Poly1305, KeyInit};
use tracing::{debug, error, trace, warn};
use uuid::Uuid;

#[derive(Debug, thiserror::Error)]
pub enum KmsError {
    #[error("Node not found.")]
    NotFound,
    #[error("Failed to decrypt data encryption keys.")]
    KeyCorrupted,
    #[error("Internal failure, please try again.")]
    Internal(#[source] anyhow::Error),
}

impl CloudClient {
    /// Returns data encryption key of node.
    pub(crate) async fn get_cipher(
        &self,
        node: Uuid,
    ) -> Result<ChaCha20Poly1305, KmsError> {
        if let Some(path) =
            self.database.get_path(node).await.ok().flatten()
            && let Some(cipher) = self.drill_path(path).await
        {
            debug!("[KMS] Database path hit.");
            return Ok(cipher);
        }

        // If for whatever reason local key decryption failed fetch data from server.
        // This should not happen under normal circumstances.
        warn!("Failed to resolve cipher [{}]. Fetching path.", node);

        let path = self
            .fetch_path(node)
            .await
            .map_err(KmsError::Internal)?
            .ok_or(KmsError::NotFound)?;

        // If path was found, but decrypting failed,
        // something must gone terribly wrong.
        self.drill_path(path).await.ok_or(KmsError::KeyCorrupted)
    }

    pub(crate) fn get_version_key(
        &self,
        node_key: &Key<PlainKey>,
        node_id: Uuid,
        version_id: Uuid,
    ) -> [u8; 32] {
        let mut hasher = blake3::Hasher::new_derive_key(
            "nectan-version-encryption-v1",
        );
        hasher.update(node_key.as_bytes());
        hasher.update(node_id.as_bytes());
        hasher.update(version_id.as_bytes());
        *hasher.finalize().as_bytes()
    }

    pub(crate) fn get_version_cipher(
        &self,
        node_key: &Key<PlainKey>,
        node_id: Uuid,
        version_id: Uuid,
    ) -> ChaCha20Poly1305 {
        let version_key =
            self.get_version_key(node_key, node_id, version_id);
        ChaCha20Poly1305::new((&version_key).into())
    }

    /// Returns the plain data encryption key of the node.
    pub(crate) async fn get_key(
        &self,
        node: Uuid,
    ) -> Result<Key<PlainKey>, KmsError> {
        if let Some(path) =
            self.database.get_path(node).await.ok().flatten()
            && let Some(key) = self.drill_key(path).await
        {
            debug!("[KMS] Database path hit.");
            return Ok(key);
        }

        warn!("Failed to resolve key [{}]", node);
        let path = self
            .fetch_path(node)
            .await
            .map_err(KmsError::Internal)?
            .ok_or(KmsError::NotFound)?;

        self.drill_key(path).await.ok_or(KmsError::KeyCorrupted)
    }

    async fn drill_key(
        &self,
        path: Vec<Node>,
    ) -> Option<Key<PlainKey>> {
        let root_cipher = self.path_root_cipher(&path).await.ok()?;
        Self::drill_key_from(&path, &root_cipher)
    }

    fn drill_key_from(
        path: &[Node],
        root_cipher: &ChaCha20Poly1305,
    ) -> Option<Key<PlainKey>> {
        let mut cipher = root_cipher.clone();
        let mut last = None;
        for node in path {
            let key = node.sealed_key.open(node.id, &cipher).ok()?;
            cipher = key.cipher();
            last = Some(key);
        }
        last
    }

    /// Same as get_cipher but returns the target parent data encryption key.
    pub(crate) async fn get_wrapping_cipher(
        &self,
        node: Uuid,
    ) -> Result<ChaCha20Poly1305, KmsError> {
        if let Some(path) =
            self.database.get_path(node).await.ok().flatten()
            && let Some(cipher) = self.drill_path(path).await
        {
            debug!("[KMS] Database path hit.");
            return Ok(cipher);
        }

        // If for whatever reason local key decryption failed fetch data from server.
        let path = self
            .fetch_path(node)
            .await
            .map_err(KmsError::Internal)?
            .ok_or(KmsError::NotFound)?;

        // If path was found, but decrypting failed,
        // something must gone terribly wrong.
        self.drill_path(path).await.ok_or(KmsError::KeyCorrupted)
    }

    async fn drill_path(
        &self,
        path: Vec<Node>,
    ) -> Option<ChaCha20Poly1305> {
        let root_cipher = self.path_root_cipher(&path).await.ok()?;
        Self::drill_path_from(&path, &root_cipher)
    }

    fn drill_path_from(
        path: &[Node],
        root_cipher: &ChaCha20Poly1305,
    ) -> Option<ChaCha20Poly1305> {
        let mut cipher = root_cipher.clone();
        for node in path {
            let Ok(key) = node.sealed_key.open(node.id, &cipher)
            else {
                error!("Failed to drill path.");
                return None;
            };
            cipher = key.cipher();
        }
        trace!("Drilled path.");
        Some(cipher)
    }

    async fn path_root_cipher(
        &self,
        path: &[Node],
    ) -> Result<ChaCha20Poly1305, KmsError> {
        if let Some(root) = path.first()
            && root.parent_id.is_none()
            && root.id != self.root_node_id
        {
            return self
                .resolve_shared_drive_key(root.id)
                .await
                .map(|key| key.cipher())
                .map_err(|error| KmsError::Internal(error.into()));
        }
        Ok(self.root_cipher().clone())
    }

    /// Fetch path to node.
    pub async fn fetch_path(
        &self,
        node: Uuid,
    ) -> anyhow::Result<Option<Vec<Node>>> {
        let path = match self
            .api
            .post::<_, Vec<Node>>(
                "nodes/fetch_path",
                &FetchPathRequest { node },
            )
            .await
        {
            Ok(path) => path,
            Err(error)
                if error.status()
                    == Some(reqwest::StatusCode::NOT_FOUND) =>
            {
                error!("Path to node not found.");
                return Ok(None);
            }
            Err(error) => return Err(error.into()),
        };

        let _ = self.database.insert_nodes(path.clone()).await;

        Ok(Some(path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        api::NodeType,
        filename::{FileName, PlainText},
    };

    fn node(
        id: Uuid,
        parent_id: Option<Uuid>,
        key: &Key<PlainKey>,
        wrapping: &Key<PlainKey>,
    ) -> Node {
        Node {
            id,
            parent_id,
            node_type: NodeType::Directory,
            sealed_key: key.seal(id, &wrapping.cipher()),
            sealed_name: FileName::<PlainText>::new("directory")
                .unwrap()
                .seal(id, &key.cipher()),
            size: 0,
            epoch: 0,
            name_hash: blake3::hash(id.as_bytes()),
            deleted_at: None,
        }
    }

    #[test]
    fn shared_root_drills_with_drive_kek() {
        let drive_key = Key::<PlainKey>::generate();
        let root_key = Key::<PlainKey>::generate();
        let child_key = Key::<PlainKey>::generate();
        let root_id = Uuid::new_v4();
        let child_id = Uuid::new_v4();
        let root = node(root_id, None, &root_key, &drive_key);
        let child =
            node(child_id, Some(root_id), &child_key, &root_key);
        let path = [root, child];

        let opened_root = CloudClient::drill_key_from(
            &path[..1],
            &drive_key.cipher(),
        )
        .unwrap();
        assert_eq!(opened_root.as_bytes(), root_key.as_bytes());

        let opened_child =
            CloudClient::drill_key_from(&path, &drive_key.cipher())
                .unwrap();
        assert_eq!(opened_child.as_bytes(), child_key.as_bytes());
        assert!(
            CloudClient::drill_path_from(&path, &drive_key.cipher())
                .is_some()
        );
        assert!(
            CloudClient::drill_path_from(
                &path,
                &Key::<PlainKey>::generate().cipher(),
            )
            .is_none()
        );
    }

    #[test]
    fn private_path_still_drills_from_account_root_cipher() {
        let account_key = Key::<PlainKey>::generate();
        let root_key = Key::<PlainKey>::generate();
        let child_key = Key::<PlainKey>::generate();
        let root_id = Uuid::new_v4();
        let child_id = Uuid::new_v4();
        let path = [
            node(root_id, None, &root_key, &account_key),
            node(child_id, Some(root_id), &child_key, &root_key),
        ];

        let opened =
            CloudClient::drill_key_from(&path, &account_key.cipher())
                .unwrap();
        assert_eq!(opened.as_bytes(), child_key.as_bytes());
    }
}

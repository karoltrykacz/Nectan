//! Key Management Service

use crate::api::Node;
use crate::crypto::{Key, PlainKey};
use crate::{
    api::node_operations::FetchPathRequest,
    client::{CloudClient, NECTAN_URL},
};
use chacha20poly1305::ChaCha20Poly1305;
use tracing::{error, warn};
use uuid::Uuid;

#[derive(Debug, thiserror::Error)]
pub enum KmsError {
    #[error("Node not found.")]
    NotFound,
    #[error("Failed to decrypt data encryption keys.")]
    KeyCorrupted,
    #[error("Internal failure, please try again.")]
    Internal,
}

impl CloudClient {
    /// # Returns
    /// Returns data encryption key of node.
    pub(crate) async fn get_cipher(
        &self,
        node: Uuid,
    ) -> Result<ChaCha20Poly1305, KmsError> {
        // Found path - try it...
        if let Some(path) =
            self.database.get_path(node).await.ok().flatten()
            && let Some(cipher) = self.drill_path(path)
        {
            return Ok(cipher);
        }

        // If for whatever reason local key decryption failed fetch data from server.
        // This should not happen under normal circumstances.
        warn!("Failed to resolve cipher [{}]. Fetching path.", node);

        let path = self
            .fetch_path(node)
            .await
            .map_err(|_| KmsError::Internal)?
            .ok_or(KmsError::NotFound)?;

        // If path was found, but decrypting failed,
        // something must gone terribly wrong.
        self.drill_path(path).ok_or(KmsError::KeyCorrupted)
    }

    /// Returns the plain data encryption key of the node.
    pub(crate) async fn get_key(
        &self,
        node: Uuid,
    ) -> Result<Key<PlainKey>, KmsError> {
        if let Some(path) =
            self.database.get_path(node).await.ok().flatten()
            && let Some(key) = self.drill_key(path)
        {
            return Ok(key);
        }

        warn!("Failed to resolve key [{}]", node);
        let path = self
            .fetch_path(node)
            .await
            .map_err(|_| KmsError::Internal)?
            .ok_or(KmsError::NotFound)?;

        self.drill_key(path).ok_or(KmsError::KeyCorrupted)
    }

    /// Returns the last node's plain key.
    /// An empty path yields `None`, since the root has no `Key<PlainKey>`.
    fn drill_key(&self, path: Vec<Node>) -> Option<Key<PlainKey>> {
        let mut cipher = self.root_cipher().clone();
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
            && let Some(cipher) = self.drill_path(path)
        {
            return Ok(cipher);
        }

        // If for whatever reason local key decryption failed fetch data from server.
        let path = self
            .fetch_path(node)
            .await
            .map_err(|_| KmsError::Internal)?
            .ok_or(KmsError::NotFound)?;

        // If path was found, but decrypting failed,
        // something must gone terribly wrong.
        self.drill_path(path).ok_or(KmsError::KeyCorrupted)
    }

    /// Returns last node data encryption key.
    fn drill_path(
        &self,
        path: Vec<Node>,
    ) -> Option<ChaCha20Poly1305> {
        let mut cipher = self.root_cipher().clone();
        for node in path {
            let key = node.sealed_key.open(node.id, &cipher).ok()?;
            cipher = key.cipher();
        }
        Some(cipher)
    }

    pub async fn fetch_path(
        &self,
        node: Uuid,
    ) -> anyhow::Result<Option<Vec<Node>>> {
        let bearer = self.bearer().await?;
        let body = postcard::to_allocvec(&FetchPathRequest { node })?;
        let resp = self
            .client
            .post(format!("{NECTAN_URL}/nodes/fetch_path"))
            .bearer_auth(bearer)
            .body(body)
            .send()
            .await?;

        if resp.status() == reqwest::StatusCode::NOT_FOUND {
            error!("Path to node not found.");
            return Ok(None);
        }

        let bytes = resp.error_for_status()?.bytes().await?;
        let path: Vec<Node> = postcard::from_bytes(&bytes)?;
        Ok(Some(path))
    }
}

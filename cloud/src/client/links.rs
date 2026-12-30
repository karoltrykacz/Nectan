use crate::api::links::PasswordProtection;
use crate::api::links::{CreateLinkRequest, NodeLink};
use crate::client::CloudClient;
use crate::comment::{Comment, SealedComment};
use crate::link_uuid::LinkUuid;
use anyhow::Context;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::DateTime;
use chrono::Utc;
use tracing::{info, trace};
use uuid::Uuid;

impl CloudClient {
    async fn seal_link_comment(
        &self,
        root: Uuid,
        comment: Option<Comment>,
    ) -> anyhow::Result<Option<SealedComment>> {
        let Some(comment) = comment else {
            return Ok(None);
        };
        let key = self.get_key(root).await?;
        Ok(Some(SealedComment::new(&comment, root, &key.cipher())))
    }

    pub async fn read_link_comment(
        &self,
        link: &NodeLink,
    ) -> anyhow::Result<Option<Comment>> {
        let Some(comment) = &link.comment else {
            return Ok(None);
        };
        let key = self.get_key(link.node_id).await?;
        Ok(Some(comment.open(link.node_id, &key.cipher())?))
    }

    pub async fn create_link_to_node(
        &self,
        r: CreateLinkRequest,
    ) -> anyhow::Result<NodeLink> {
        trace!("Creating link. [{}]", r.root);
        let r: NodeLink = self
            .post("links/create", &r)
            .await
            .context("Failed to create node link.")?;
        trace!("Link created. [{}]", r.link_id);
        Ok(r)
    }

    pub async fn get_all_links(
        &self,
    ) -> anyhow::Result<Vec<NodeLink>> {
        trace!("Listing all links.");
        let r = self
            .post("links", &())
            .await
            .context("Failed to list links.")?;
        trace!("Links listed.");
        Ok(r)
    }

    pub async fn delete_link(
        &self,
        id: LinkUuid,
    ) -> anyhow::Result<NodeLink> {
        trace!("Deleting link.");
        let r = self
            .post("links/delete", &id)
            .await
            .context("Failed to list links.")?;
        Ok(r)
    }

    pub async fn delete_all_links(
        &self,
        id: LinkUuid,
    ) -> anyhow::Result<Vec<NodeLink>> {
        trace!("Deleting link.");
        let r: Vec<NodeLink> = self
            .post("links/delete", &id)
            .await
            .context("Failed to list links.")?;
        trace!("Deleted all links.");
        Ok(r)
    }

    /// Helper function to create public link.
    pub async fn create_link(
        &self,
        root: Uuid,
        comment: Option<Comment>,
        password_protection: Option<PasswordProtection>,
    ) -> anyhow::Result<String> {
        let comment = self.seal_link_comment(root, comment).await?;
        let with_password = password_protection.is_some();
        let r = CreateLinkRequest {
            root,
            expire_at: None,
            password_protection,
            comment,
        };

        let link = self.create_link_to_node(r).await?;
        let link = if with_password {
            let key = self.get_key(root).await?;
            let key = URL_SAFE_NO_PAD.encode(key.as_bytes());
            format!(
                "http://localhost:5173/share/{}#k={key}",
                link.link_id
            )
        } else {
            format!("http://localhost:5173/share/{}", link.link_id)
        };
        info!("[CREATED LINK] {link}");
        Ok(link)
    }

    /// Helper function to create public link.
    pub async fn create_public_link(
        &self,
        root: Uuid,
        expire_at: Option<DateTime<Utc>>,
        comment: Option<Comment>,
        password_protection: Option<PasswordProtection>,
    ) -> anyhow::Result<String> {
        let comment = self.seal_link_comment(root, comment).await?;
        let r = CreateLinkRequest {
            root,
            expire_at,
            password_protection,
            comment,
        };

        let link = self.create_link_to_node(r).await?;
        let key = self.get_key(root).await?;
        let key = URL_SAFE_NO_PAD.encode(key.as_bytes());
        let link = format!(
            "http://localhost:5173/share/{}#k={key}",
            link.link_id
        );
        info!("[CREATED LINK] {link}");
        Ok(link)
    }
}

// pub fn share_node(node: Node, node_encryption_key: &[u8; 32]) -> anyhow::Result<()> {
//     let password = "123123123";
//
//     let mut salt = [0u8; SALT_LEN];
//     rand::rng().fill_bytes(&mut salt);
//
//     // Key used to encrypt the key that decrypts the node data
//     let mut root = [0u8; 32];
//     links_argon2_params().hash_password_into(password.as_bytes(), &salt, &mut root)?;
//
//     // Seals the node key.
//     let kek = blake3::derive_key("nectan-share-link-kek-v1", &root);
//
//     // Sent to the server at creation.
//     let auth_key = blake3::derive_key("nectan-share-link-auth-v1", &root);
//
//     // Seal node_encryption_key using node_key_encryption_key
//     let sealed_node_key: [u8; SEALED_KEY_LEN] = {
//         let cipher = chacha20poly1305::ChaCha20Poly1305::new(&kek.into());
//         let aad = b"nectan-link-node-key/v1";
//         seal(&cipher, aad, node_encryption_key).try_into().unwrap()
//     };
//     Ok(())
// }

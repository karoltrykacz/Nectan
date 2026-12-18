use crate::api::NECTAN_URL;
use crate::api::Node;
use crate::api::links::PasswordProtection;
use crate::api::links::{CreateLinkRequest, NodeLink};
use crate::client::CloudClient;
use crate::comment::Comment;
use crate::link_uuid::LinkUuid;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::DateTime;
use chrono::Utc;
use tracing::{info, trace};
use uuid::Uuid;

// pub fn share_node(node: Node, node_encryption_key: &[u8; 32]) -> anyhow::Result<()> {
//     // For testing purposes the password is hardcoded...
//     let password = "hujaszek";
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

impl CloudClient {
    pub async fn create_link_to_node(
        &self,
        r: CreateLinkRequest,
    ) -> anyhow::Result<NodeLink> {
        trace!("Creating link. [{}]", r.root);
        let bearer = self.bearer().await?;
        let body = postcard::to_allocvec(&r).unwrap();
        let r = self
            .client
            .post(format!("{NECTAN_URL}/create_link"))
            .body(body)
            .bearer_auth(bearer)
            .send()
            .await?
            .error_for_status()?
            .bytes()
            .await?;
        let r: NodeLink = postcard::from_bytes(&r)?;
        trace!("Link created. [{}]", r.link_id);
        Ok(r)
    }

    pub async fn get_all_links(
        &self,
    ) -> anyhow::Result<Vec<NodeLink>> {
        trace!("Listing all links");
        let bearer = self.bearer().await?;
        let r = self
            .client
            .get(format!("{NECTAN_URL}/links"))
            .bearer_auth(bearer)
            .send()
            .await?
            .error_for_status()?
            .bytes()
            .await?;
        let r: Vec<NodeLink> = postcard::from_bytes(&r)?;
        trace!("Links listed.");
        Ok(r)
    }

    pub async fn delete_link(
        &self,
        id: LinkUuid,
    ) -> anyhow::Result<NodeLink> {
        trace!("Deleting link.");
        let bearer = self.bearer().await?;
        let r = self
            .client
            .delete(format!("{NECTAN_URL}/link"))
            .body(postcard::to_allocvec(&id).unwrap())
            .bearer_auth(bearer)
            .send()
            .await?
            .error_for_status()?
            .bytes()
            .await?;
        let r = postcard::from_bytes(&r)?;
        Ok(r)
    }

    pub async fn delete_all_links(
        &self,
    ) -> anyhow::Result<Vec<NodeLink>> {
        trace!("Deleting link.");
        let bearer = self.bearer().await?;
        let r = self
            .client
            .delete(format!("{NECTAN_URL}/links"))
            .bearer_auth(bearer)
            .send()
            .await?
            .error_for_status()?
            .bytes()
            .await?;
        let r = postcard::from_bytes(&r)?;
        Ok(r)
    }

    /// Helper function to create public link.
    pub async fn create_link(
        &self,
        root: Uuid,
        comment: Option<Comment>,
        password_protection: Option<PasswordProtection>,
    ) -> anyhow::Result<String> {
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

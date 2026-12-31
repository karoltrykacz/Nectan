use crate::{
    api::{
        ListDirResponse, Node,
        inbox::InboxConfiguration,
        share::{
            ML_KEM_1024_CT_LEN, ShareNodeError, ShareNodePayload,
            SharedNode, SharedPathRequest,
        },
    },
    client::{CloudClient, contacts::Contact},
    crypto::{Key, PlainKey, SealedKey, seal},
};
use chacha20poly1305::{ChaCha20Poly1305, aead::KeyInit};
use email_address::EmailAddress;
use ml_kem::{
    Decapsulate, Encapsulate, MlKem1024,
    kem::{DecapsulationKey, EncapsulationKey},
};
use uuid::Uuid;

/// Key derivation context.
const SHARE_NODE_CONTEXT: &str = "share-node";

pub(crate) fn seal_kem_key(
    context: &'static str,
    aad: &[u8],
    plain_key: &Key<PlainKey>,
    recipient: &EncapsulationKey<MlKem1024>,
) -> ([u8; ML_KEM_1024_CT_LEN], Key<SealedKey>) {
    let (ct, shared) = recipient.encapsulate();
    let key = blake3::derive_key(context, &shared);
    let cipher = ChaCha20Poly1305::new(&key.into());
    let sealed = Key::<SealedKey>::from_bytes(&seal(
        &cipher,
        aad,
        plain_key.as_bytes(),
    ))
    .expect("ChaCha20Poly1305 seals a 32-byte key to a fixed length");
    (ct.into(), sealed)
}

pub(crate) fn open_kem_key(
    context: &'static str,
    aad: &[u8],
    ct: [u8; ML_KEM_1024_CT_LEN],
    sealed: &Key<SealedKey>,
    recipient: &DecapsulationKey<MlKem1024>,
) -> anyhow::Result<Key<PlainKey>> {
    let ct = ml_kem::Ciphertext::<MlKem1024>::from(ct);
    let secret = recipient.decapsulate(&ct);
    let key = blake3::derive_key(context, &secret);
    let cipher = ChaCha20Poly1305::new(&key.into());
    let bytes = crate::crypto::open(&cipher, aad, sealed.as_bytes())
        .ok_or_else(|| anyhow::anyhow!("decryption failed"))?;
    Key::<PlainKey>::from_bytes(&bytes)
        .map_err(|e| anyhow::anyhow!(e))
}

fn seal_shared_node_key(
    node: Uuid,
    node_key: &Key<PlainKey>,
    recipient: &EncapsulationKey<MlKem1024>,
) -> Result<([u8; ML_KEM_1024_CT_LEN], Key<SealedKey>), ShareNodeError>
{
    Ok(seal_kem_key(
        SHARE_NODE_CONTEXT,
        node.as_bytes(),
        node_key,
        recipient,
    ))
}

fn open_shared_node_key(
    node: Uuid,
    ct: [u8; ML_KEM_1024_CT_LEN],
    sealed: &Key<SealedKey>,
    recipient: &DecapsulationKey<MlKem1024>,
) -> anyhow::Result<Key<PlainKey>> {
    open_kem_key(
        SHARE_NODE_CONTEXT,
        node.as_bytes(),
        ct,
        sealed,
        recipient,
    )
}

impl CloudClient {
    /// Sharing requires the recipient to be registered and accept shares from this account.
    pub async fn share_node(
        &self,
        node_id: Uuid,
        share_to: EmailAddress,
    ) -> Result<SharedNode, ShareNodeError> {
        let node_key = self.get_key(node_id).await?;
        let contact = self.resolve_contact(&share_to).await?;
        let (ct, sealed_node_key) = seal_shared_node_key(
            node_id,
            &node_key,
            contact.encapsulation_key(),
        )?;

        let payload = ShareNodePayload {
            node_id,
            share_to,
            ct: ct.into(),
            sealed_node_key,
        };

        self.post_with_error::<ShareNodePayload, SharedNode, ShareNodeError>(
            "nodes/share",
            &payload,
        )
        .await
    }

    pub fn open_shared_node_key(
        &self,
        shared: &SharedNode,
    ) -> anyhow::Result<Key<PlainKey>> {
        open_shared_node_key(
            shared.node.id,
            shared.ct,
            &shared.sealed_node_key,
            &self.d_key,
        )
    }

    pub async fn get_shared_node_key(
        &self,
        shared: &SharedNode,
        node: Uuid,
    ) -> anyhow::Result<Key<PlainKey>> {
        let mut key = self.open_shared_node_key(shared)?;
        if node == shared.node.id {
            return Ok(key);
        }

        let path: Vec<Node> = self
            .post(
                "nodes/shared/fetch_path",
                &SharedPathRequest {
                    root: shared.node.id,
                    node,
                },
            )
            .await?;
        if path.first().map(|n| n.id) != Some(shared.node.id)
            || path.last().map(|n| n.id) != Some(node)
        {
            anyhow::bail!(
                "Shared path does not start at the granted root"
            );
        }

        for node in path.into_iter().skip(1) {
            key = node
                .sealed_key
                .open(node.id, &key.cipher())
                .map_err(|e| anyhow::anyhow!(e))?;
        }
        Ok(key)
    }

    /// Cached contact, or fetch it from the server.
    pub(crate) async fn resolve_contact(
        &self,
        email: &EmailAddress,
    ) -> anyhow::Result<Contact> {
        match self.contacts.get_contact(email).await {
            Some(c) => Ok(c),
            None => self.find_contact(email).await,
        }
    }

    /// Fetch contact.
    pub async fn find_contact(
        &self,
        email: &EmailAddress,
    ) -> anyhow::Result<Contact> {
        let contact: Contact =
            self.post("inbox/contacts/find", email).await?;
        self.contacts.insert_contact(contact.clone()).await;
        Ok(contact)
    }

    /// Fetch my saved contacts.
    pub async fn fetch_my_contacts(
        &self,
    ) -> anyhow::Result<Vec<Contact>> {
        let contacts: Vec<Contact> =
            self.get("inbox/contacts").await?;
        for contact in &contacts {
            self.contacts.insert_contact(contact.clone()).await;
        }
        Ok(contacts)
    }

    /// Add new contact to inbox.
    pub async fn add_contact(
        &self,
        email: EmailAddress,
    ) -> anyhow::Result<()> {
        self.post("inbox/contacts/add", &email).await
    }

    /// Delete contact from user contact list.
    pub async fn delete_contact(
        &self,
        email: EmailAddress,
    ) -> anyhow::Result<()> {
        self.post("inbox/contacts/delete", &email).await
    }

    /// Refresh cached inbox.
    pub async fn refresh_inbox(
        &self,
    ) -> anyhow::Result<Vec<SharedNode>> {
        self.get("inbox").await
    }

    /// Delete node from my inbox.
    pub async fn delete_node_from_inbox(
        &self,
        node_id: Uuid,
    ) -> anyhow::Result<()> {
        self.post("inbox/delete", &node_id).await
    }

    /// Clear inbox and return the number of removed items.
    pub async fn clear_inbox(&self) -> anyhow::Result<u64> {
        self.post("inbox/clear", &()).await
    }

    /// Fetch current inbox configuration.
    pub async fn fetch_inbox_config(
        &self,
    ) -> anyhow::Result<InboxConfiguration> {
        self.get("inbox/config").await
    }

    /// Update current inbox configuration.
    pub async fn configure_inbox(
        &self,
        c: InboxConfiguration,
    ) -> anyhow::Result<()> {
        self.post("inbox/config", &c).await
    }

    pub async fn list_shared_dir(
        &self,
        node: Uuid,
    ) -> anyhow::Result<ListDirResponse> {
        self.post("nodes/shared/list", &node).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_node_key_round_trip() {
        let recipient =
            DecapsulationKey::<MlKem1024>::from_seed([42; 64].into());
        let node = Uuid::new_v4();
        let node_key = Key::<PlainKey>::generate();

        let (ct, sealed) = seal_shared_node_key(
            node,
            &node_key,
            &recipient.encapsulation_key(),
        )
        .unwrap();
        let opened =
            open_shared_node_key(node, ct, &sealed, &recipient)
                .unwrap();

        assert_eq!(opened.as_bytes(), node_key.as_bytes());
    }
}

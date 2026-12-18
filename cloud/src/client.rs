mod auth;
mod config;
mod events;
mod frecent;
mod kms;
mod links;
mod nodes;
mod stars;
mod storage;
mod sync;
mod transfers;
mod versions;

use crate::api::node_operations::{
    ListRecursiveRequest, ListRecursiveResponse,
};
use crate::api::{
    EARLY_AUTH_TTL, EpochsModel, GetFileRequest, ListDirRequest,
    ListDirResponse, Node, NodeType, PrepareIdResponse,
    PutFileRequest, PutFileResponse, SyncDirRequest,
};
use crate::api::{GetFileResponse, NECTAN_URL};
use crate::client::auth::Auth;
use crate::database::Database;
use crate::events::LiveEvents;
use crate::region::Region;
use chacha20poly1305::ChaChaPoly1305;
use chacha20poly1305::{ChaCha20Poly1305, KeyInit, Nonce};
use ed25519_dalek::{Signer, SigningKey, VerifyingKey};
use reqwest::{Body, Url};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use std::{path::Path, sync::Arc};
use tracing::{error, info, trace, warn};
use uuid::Uuid;

const CHUNK: u64 = 64 * 1024;
const ENCRYPTED_CHUNK: usize = CHUNK as usize + 16;

#[derive(Clone)]
pub struct CloudClient {
    master_key: SigningKey,
    /// Master data encryption key.
    encryption_key: ChaCha20Poly1305,
    database: Database,
    events: LiveEvents,
    encryption_key_bytes: [u8; 32],
    user_id: VerifyingKey,
    client: reqwest::Client,
    pub root_node_id: Uuid,
    auth: Auth,
    /// Operator server url
    url: Url,
}

/// Persistent client data.
#[derive(Debug, Serialize, Deserialize)]
pub struct CloudClientData {
    master_key: SigningKey,
    encryption_key: [u8; 32],
    root_node_id: Uuid,
    region: Region,
}

impl CloudClient {
    pub fn root_cipher(&self) -> &ChaCha20Poly1305 {
        &self.encryption_key
    }

    pub fn root_key_bytes(&self) -> &[u8; 32] {
        &self.encryption_key_bytes
    }

    pub fn new() -> Option<Self> {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(30))
            .build()
            .unwrap();
        let cfg = CloudClient::load_data().ok()?;
        let user_id = cfg.master_key.verifying_key();
        let database = Database::open_mem().ok()?;

        let encryption_key =
            ChaChaPoly1305::new(&cfg.encryption_key.into());

        let url = cfg.region.operator_url();
        let (events, rx) = LiveEvents::new(&url);

        let c = CloudClient {
            client,
            user_id,
            events,
            master_key: cfg.master_key,
            url,
            auth: Auth::default(),
            encryption_key,
            database,
            encryption_key_bytes: cfg.encryption_key,
            root_node_id: cfg.root_node_id,
        };

        CloudClient::ensure_storage_exists();

        Some(c)
    }

    pub fn purge_db(&self) -> anyhow::Result<()> {
        self.database.purge_tables()
    }

    pub async fn list_root_dir(
        &self,
    ) -> anyhow::Result<ListDirResponse> {
        let bearer = self.bearer().await?;
        let r = self
            .client
            .get(format!("{NECTAN_URL}/list_root_dir"))
            .bearer_auth(bearer)
            .send()
            .await?
            .error_for_status()?;
        Ok(postcard::from_bytes::<ListDirResponse>(
            &r.bytes().await?,
        )?)
    }

    pub async fn list_all(&self) -> anyhow::Result<Vec<Node>> {
        let bearer = self.bearer().await?;
        let url = self.url.join("nodes/all").unwrap();
        let r = self
            .client
            .post(url)
            .bearer_auth(bearer)
            .send()
            .await?
            .error_for_status()?;
        trace!("Deserializing nodes.");
        let s = Instant::now();
        let nodes =
            postcard::from_bytes::<Vec<Node>>(&r.bytes().await?)?;
        let e = s.elapsed();
        info!("Deserialized {} nodes in {e:?}.", nodes.len());
        Ok(nodes)
    }

    /// List only changed nodes.
    /// Nodes are compared by epoch.
    pub async fn list_changed(
        &self,
        model: &EpochsModel,
    ) -> anyhow::Result<Vec<Node>> {
        let bearer = self.bearer().await?;

        let url = self.url.join("nodes/changed").unwrap();
        let body = postcard::to_allocvec(&model).unwrap();

        let r = self
            .client
            .post(url)
            .body(body)
            .bearer_auth(bearer)
            .send()
            .await?
            .error_for_status()?;
        trace!("Deserializing [CHANGED] nodes.");
        let s = Instant::now();

        let nodes =
            postcard::from_bytes::<Vec<Node>>(&r.bytes().await?)?;

        let e = s.elapsed();
        info!(
            "Deserialized {} [CHANGED] nodes in {e:?}.",
            nodes.len()
        );
        // TODO Dump it straight into the database!
        Ok(nodes)
    }

    /// This alone won't send newly created directories.
    /// However we will see that some directories are changed and will fetch them one by one.
    ///
    /// Changed dirs are synced one by one in custom tokio job.
    pub async fn sync(self: Arc<Self>) -> anyhow::Result<()> {
        let dirs = self.database.list_dirs().await?;
        let model = EpochsModel::from_nodes(&dirs).unwrap();
        let changed = self.list_changed(&model).await?;

        info!("{} dirs changed.", changed.len());

        tokio::spawn(async move {
            for node in changed {
                let Ok(dir) = self.list_dir(node.id).await else {
                    continue;
                };
            }
        });

        Ok(())
    }

    pub async fn list_recursive(
        &self,
        node_id: Uuid,
    ) -> anyhow::Result<ListRecursiveResponse> {
        let bearer = self.bearer().await?;
        let r = ListRecursiveRequest { node_id };
        let body = postcard::to_allocvec(&r).unwrap();
        let url = self.url.join("tree").unwrap();
        let r = self
            .client
            .post(url)
            .body(body)
            .bearer_auth(bearer)
            .send()
            .await?
            .error_for_status()?;

        Ok(postcard::from_bytes::<ListRecursiveResponse>(
            &r.bytes().await?,
        )?)
    }

    pub async fn sync_node(&self, node: &Node) -> anyhow::Result<()> {
        // let bearer = self.bearer().await?;
        // let r = ListDirRequest { root };
        // let body = postcard::to_allocvec(&r).unwrap();
        // let r = self
        //     .client
        //     .get(format!("{NECTAN_URL}/list_dir"))
        //     .body(body)
        //     .bearer_auth(bearer)
        //     .send()
        //     .await?
        //     .error_for_status()?;
        // Ok(postcard::from_bytes::<ListDirResponse>(
        //     &r.bytes().await?,
        // )?)
        Ok(())
    }

    pub async fn list_dir(
        &self,
        root: Uuid,
    ) -> anyhow::Result<ListDirResponse> {
        let bearer = self.bearer().await?;
        let r = ListDirRequest { root };
        let body = postcard::to_allocvec(&r).unwrap();
        let r = self
            .client
            .get(format!("{NECTAN_URL}/list_dir"))
            .body(body)
            .bearer_auth(bearer)
            .send()
            .await?
            .error_for_status()?;
        Ok(postcard::from_bytes::<ListDirResponse>(
            &r.bytes().await?,
        )?)
    }

    // pub async fn list_dir_readable(
    //     &self,
    //     root: Uuid,
    // ) -> anyhow::Result<Vec<Entry>> {
    //     let resp = self.list_dir(root).await?;
    //     let mut out = Vec::with_capacity(resp.children.len());
    //
    //     for n in resp.children {
    //         // First unseal the node key
    //         let aad = n.id.as_bytes();
    //         let node_key =
    //             open(&self.encryption_key, aad, &n.sealed_key)
    //                 .expect("Failed to unseal node key.");
    //         let key =
    //             chacha20poly1305::ChaChaPoly1305::new_from_slice(
    //                 node_key.as_slice(),
    //             )
    //             .unwrap();
    //
    //         // And then use unsealed node key to open sealed name
    //         let name = open(&key, n.id.as_bytes(), &n.sealed_name)
    //             .map(|b| String::from_utf8_lossy(&b).into_owned())
    //             .unwrap_or_else(|| "<decrypting failed!>".into());
    //
    //         out.push(Entry {
    //             id: n.id,
    //             name,
    //             is_dir: matches!(n.node_type, NodeType::Directory),
    //         });
    //     }
    //
    //     out.sort_by(|a, b| {
    //         b.is_dir.cmp(&a.is_dir).then_with(|| {
    //             a.name.to_lowercase().cmp(&b.name.to_lowercase())
    //         })
    //     });
    //     Ok(out)
    // }

    async fn prepare_id(&self) -> anyhow::Result<PrepareIdResponse> {
        // debug!("Preparing id");
        let bearer = self.bearer().await?;
        let r = self
            .client
            .post(format!("{NECTAN_URL}/prepare_id"))
            .bearer_auth(bearer)
            .send()
            .await?
            .error_for_status()?
            .bytes()
            .await?;
        let r = postcard::from_bytes::<PrepareIdResponse>(&r)?;
        // debug!("Id prepared");
        Ok(r)
    }

    // pub async fn get_meta(
    //     &self,
    //     root: Uuid,
    // ) -> anyhow::Result<DeleteNodeResponse> {
    //     info!("Deleting [{root}]");
    //     let bearer = self.bearer().await?;
    //     let r = DeleteNodeRequest { root };
    //     let body = postcard::to_allocvec(&r).unwrap();
    //     let r = self
    //         .client
    //         .delete(format!("{NECTAN_URL}/delete"))
    //         .body(body)
    //         .bearer_auth(bearer)
    //         .send()
    //         .await?
    //         .error_for_status()?;
    //     let r = postcard::from_bytes::<DeleteNodeResponse>(
    //         &r.bytes().await?,
    //     )?;
    //     info!("Deleted [{root}]");
    //     Ok(r)
    // }
    //
}

pub fn unique_path(dir: &Path, name: impl AsRef<Path>) -> PathBuf {
    let name = name.as_ref();
    let candidate = dir.join(name);
    if !candidate.exists() {
        return candidate;
    }
    let p = Path::new(name);
    let stem = p
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("file");
    let ext = p.extension().and_then(|e| e.to_str());
    let mut n: usize = 1;
    loop {
        let file_name = match ext {
            Some(ext) if !ext.is_empty() => {
                format!("{stem} ({n}).{ext}")
            }
            _ => format!("{stem} ({n})"),
        };
        let candidate = dir.join(file_name);
        if !candidate.exists() {
            return candidate;
        }
        n += 1;
    }
}

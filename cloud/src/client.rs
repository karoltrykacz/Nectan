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
pub(crate) mod transfers;
mod versions;

use crate::api::NECTAN_URL;
use crate::api::versions::NodeVersion;
use crate::client::auth::Auth;
use crate::database::Database;
use crate::events::LiveEvents;
use crate::region::Region;
use blake3::hazmat::Mode::Hash;
use chacha20poly1305::ChaChaPoly1305;
use chacha20poly1305::{ChaCha20Poly1305, KeyInit, Nonce};
use ed25519_dalek::{Signer, SigningKey, VerifyingKey};
use reqwest::{Body, Url};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use std::{path::Path, sync::Arc};
use tokio::sync::watch::{self, Ref};
use tokio::sync::{Mutex, Notify, Semaphore};
use tracing::{debug, error, info};
use uuid::Uuid;

const TRANSFER_WORKERS: usize = 5;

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
    config: watch::Sender<ClientConfig>,
    upload_notify: Arc<tokio::sync::Notify>,
    sem: Arc<tokio::sync::Semaphore>,
    cached_versions: Arc<Mutex<HashMap<Uuid, NodeVersion>>>,
    cached_urls: Arc<Mutex<HashMap<String, String>>>,
}

#[derive(Default, Clone, Copy, PartialEq, Serialize, Deserialize)]
enum NameConflictBehaviour {
    #[default]
    Rename,
    NewVersion,
}

#[derive(Serialize, Deserialize)]
pub struct ClientConfig {
    name_conflict_behaviour: NameConflictBehaviour,
}

impl Default for ClientConfig {
    fn default() -> Self {
        Self {
            name_conflict_behaviour: NameConflictBehaviour::default(),
        }
    }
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
        let data = CloudClient::load_data().ok()?;
        let user_id = data.master_key.verifying_key();
        let database = Database::open_mem().ok()?;

        let encryption_key =
            ChaChaPoly1305::new(&data.encryption_key.into());

        let url = data.region.operator_url();
        let (events, rx) = LiveEvents::new(&url);
        let config = watch::Sender::new(CloudClient::load_config());

        let upload_notify = Arc::new(Notify::new());

        let c = CloudClient {
            client,
            user_id,
            events,
            master_key: data.master_key,
            url,
            auth: Auth::default(),
            encryption_key,
            database,
            encryption_key_bytes: data.encryption_key,
            root_node_id: data.root_node_id,
            config,
            upload_notify,
            sem: Arc::new(Semaphore::new(TRANSFER_WORKERS)),
            cached_versions: Arc::new(Mutex::new(HashMap::new())),
            cached_urls: Arc::new(Mutex::new(HashMap::new())),
        };

        CloudClient::ensure_storage_exists();

        Some(c)
    }

    pub fn purge_db(&self) -> anyhow::Result<()> {
        self.database.purge_tables()
    }

    pub fn data_dir() -> PathBuf {
        dirs::data_dir().unwrap().join("Nectan/cloud_data.bin")
    }

    pub fn config_dir() -> PathBuf {
        dirs::data_dir().unwrap().join("Nectan/cloud_config.bin")
    }

    pub fn config(&self) -> Ref<'_, ClientConfig> {
        self.config.borrow()
    }

    pub fn update_config(
        &self,
        config: ClientConfig,
    ) -> anyhow::Result<()> {
        let bytes = postcard::to_allocvec(&config).unwrap();
        let _ = std::fs::create_dir_all(
            CloudClient::config_dir().parent().unwrap(),
        );
        std::fs::write(CloudClient::config_dir(), bytes)?;
        self.config.send_replace(config);
        Ok(())
    }

    pub fn purge_data_and_config() {
        match std::fs::remove_file(CloudClient::data_dir()) {
            Ok(()) => {
                info!("Purged client data.");
            }
            Err(_) => {
                info!("Client data not found.");
            }
        }

        match std::fs::remove_file(CloudClient::config_dir()) {
            Ok(()) => {
                info!("Purged client config.");
            }
            Err(_) => {
                info!("Client config not found.");
            }
        }
    }

    pub fn persist_data(
        master_key: &SigningKey,
        encryption_key: [u8; 32],
        root_node_id: Uuid,
        region: Region,
    ) -> anyhow::Result<()> {
        let data = CloudClientData {
            master_key: master_key.clone(),
            encryption_key,
            region,
            root_node_id,
        };
        let bytes = postcard::to_allocvec(&data).unwrap();
        let _ = std::fs::create_dir_all(
            CloudClient::data_dir().parent().unwrap(),
        );
        std::fs::write(CloudClient::data_dir(), bytes)?;
        Ok(())
    }

    pub fn load_data() -> anyhow::Result<CloudClientData> {
        let b = std::fs::read(CloudClient::data_dir())?;
        Ok(postcard::from_bytes(&b)?)
    }

    pub fn load_config() -> ClientConfig {
        std::fs::read(CloudClient::config_dir())
            .ok()
            .and_then(|b| postcard::from_bytes(&b).ok())
            .unwrap_or_default()
    }

    async fn post<Req, Res>(
        &self,
        path: &str,
        req: &Req,
    ) -> anyhow::Result<Res>
    where
        Req: Serialize,
        Res: DeserializeOwned,
    {
        let bearer = self.bearer().await?;
        let body = postcard::to_allocvec(req)?;
        let url = self.url.join(path)?;

        let bytes = self
            .client
            .post(url)
            .bearer_auth(bearer)
            .body(body)
            .send()
            .await?
            .error_for_status()?
            .bytes()
            .await?;

        Ok(postcard::from_bytes(&bytes)?)
    }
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

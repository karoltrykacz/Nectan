mod auth;
mod cached_urls;
mod config;
mod download;
mod events;
mod frecent;
mod http_helpers;
mod kms;
mod links;
mod nodes;
pub mod pending_actions;
mod stars;
mod storage;
mod sync;
pub(crate) mod upload;
mod versions;

use crate::api::NECTAN_URL;
use crate::api::versions::NodeVersion;
use crate::client::auth::Auth;
use crate::client::cached_urls::CachedUrls;
use crate::client::pending_actions::PendingActions;
use crate::client::upload::TRANSFER_WORKERS;
use crate::database::Database;
use crate::region::Region;
use crate::sparse_file_storage::SparseFileStorage;
use anyhow::Context;
use chacha20poly1305::ChaChaPoly1305;
use chacha20poly1305::{ChaCha20Poly1305, KeyInit};
use ed25519_dalek::{SigningKey, VerifyingKey};
use reqwest::Url;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch::{self, Ref};
use tokio::sync::{Mutex, Notify, Semaphore};
use tracing::{error, info};
use uuid::Uuid;

#[derive(Clone)]
pub struct CloudClient {
    master_key: SigningKey,
    encryption_key: ChaCha20Poly1305,
    pub database: Database,
    encryption_key_bytes: [u8; 32],
    // events: LiveEvents,
    user_id: VerifyingKey,
    client: reqwest::Client,
    pub root_node_id: Uuid,
    auth: Auth,
    /// Operator server url
    url: Url,
    /// Client config.
    config: watch::Sender<ClientConfig>,
    upload_notify: Arc<tokio::sync::Notify>,
    upload_sem: Arc<tokio::sync::Semaphore>,
    in_flight: Arc<Mutex<HashSet<Uuid>>>,
    cached_urls: CachedUrls,
    cached_versions: Arc<Mutex<HashMap<Uuid, NodeVersion>>>,
    pending_actions: PendingActions,
    storage: SparseFileStorage,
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

    pub fn new() -> anyhow::Result<Self> {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(30))
            .build()
            .unwrap();
        let data = CloudClient::load_data()
            .context("Failed to load data.")?;
        let user_id = data.master_key.verifying_key();
        let database = Database::open_mem()
            .context("Failed to open database.")?;
        let encryption_key =
            ChaChaPoly1305::new(&data.encryption_key.into());

        let url = data.region.operator_url();
        // let (events, rx) = LiveEvents::new(&url);
        let config = watch::Sender::new(CloudClient::load_config());
        let upload_notify = Arc::new(Notify::new());

        let storage = SparseFileStorage::new(
            CloudClient::storage_dir(),
            1_000_000_000,
        )
        .unwrap();

        let c = CloudClient {
            client,
            user_id,
            // events,
            master_key: data.master_key,
            url,
            auth: Auth::default(),
            encryption_key,
            database,
            encryption_key_bytes: data.encryption_key,
            root_node_id: data.root_node_id,
            config,
            upload_notify,
            upload_sem: Arc::new(Semaphore::new(TRANSFER_WORKERS)),
            in_flight: Arc::new(Mutex::new(HashSet::new())),
            cached_versions: Arc::new(Mutex::new(HashMap::new())),
            cached_urls: CachedUrls::new(),
            pending_actions: PendingActions::new(),
            storage,
        };

        CloudClient::ensure_storage_exists();

        Ok(c)
    }

    pub fn purge_db(&self) -> anyhow::Result<()> {
        self.database.purge_tables()
    }

    pub fn create_db_tables(&self) -> anyhow::Result<()> {
        self.database.create_tables()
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
}

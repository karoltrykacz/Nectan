mod auth;
mod cached_urls;
mod config;
pub mod contacts;
mod db;
mod download;
mod events;
mod feedback;
mod frecent;
mod http_helpers;
pub(crate) mod kms;
mod links;
mod nodes;
mod share;
mod stars;
mod stats;
mod storage;
mod sync;
mod versions;

pub mod pending_actions;

pub(crate) mod upload;

use crate::api::NECTAN_URL;
use crate::api::versions::NodeVersion;
use crate::client::auth::Auth;
use crate::client::cached_urls::CachedUrls;
use crate::client::config::ClientConfig;
use crate::client::contacts::Contacts;
use crate::client::pending_actions::PendingActions;
use crate::client::upload::TRANSFER_WORKERS;
use crate::database::Database;
use crate::sparse_file_storage::SparseFileStorage;
use chacha20poly1305::ChaChaPoly1305;
use chacha20poly1305::{ChaCha20Poly1305, KeyInit};
use email_address::EmailAddress;
use ml_dsa::{MlDsa65, SigningKey};
use ml_kem::MlKem1024;
use ml_kem::kem::DecapsulationKey;
use reqwest::Url;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;
use tokio::sync::{Mutex, Notify, Semaphore};
use uuid::Uuid;

pub struct Account {
    signing_key: SigningKey<MlDsa65>,
    root_cipher: ChaCha20Poly1305,
    email: EmailAddress,
    d_key: DecapsulationKey<MlKem1024>,
    root_node_id: Uuid,
    url: Url,
}

pub struct Accounts(Arc<Mutex<Vec<Account>>>);

#[derive(Clone)]
pub struct CloudClient {
    signing_key: SigningKey<MlDsa65>,
    root_cipher: ChaCha20Poly1305,
    email: EmailAddress,
    /// DecapsulationKey (for inbox).
    d_key: DecapsulationKey<MlKem1024>,
    database: Database,
    // events: LiveEvents,
    client: reqwest::Client,
    root_node_id: Uuid,
    auth: Auth,
    /// Operator server url.
    url: Url,
    config: watch::Sender<ClientConfig>,
    upload_notify: Arc<tokio::sync::Notify>,
    upload_sem: Arc<tokio::sync::Semaphore>,
    in_flight: Arc<Mutex<HashSet<Uuid>>>,
    cached_urls: CachedUrls,
    cached_versions: Arc<Mutex<HashMap<Uuid, NodeVersion>>>,
    pending_actions: PendingActions,
    storage: SparseFileStorage,
    contacts: Contacts,
}

impl CloudClient {
    pub fn new() -> anyhow::Result<Self> {
        let client = build_client()?;
        let data = CloudClient::load_data()?;
        let root_cipher =
            ChaChaPoly1305::new(&data.encryption_key.into());
        let database = Database::open_mem()?;
        let url = data.region.operator_url();
        // let (events, rx) = LiveEvents::new(&url);
        let config = watch::Sender::new(CloudClient::load_config());
        let upload_notify = Arc::new(Notify::new());
        let storage = SparseFileStorage::new(
            CloudClient::storage_dir(),
            1_000_000_000,
        )?;
        let d_key = data.decapsulation_key;
        let signing_key = data.signing_key;

        CloudClient::ensure_storage_exists();

        Ok(CloudClient {
            email: data.email,
            signing_key,
            d_key,
            client,
            // events,
            url,
            auth: Auth::default(),
            root_cipher,
            database,
            root_node_id: data.root_node_id,
            config,
            upload_notify,
            upload_sem: Arc::new(Semaphore::new(TRANSFER_WORKERS)),
            in_flight: Arc::new(Mutex::new(HashSet::new())),
            cached_versions: Arc::new(Mutex::new(HashMap::new())),
            cached_urls: CachedUrls::new(),
            pending_actions: PendingActions::new(),
            storage,
            contacts: Contacts::new(),
        })
    }

    pub fn root_node_id(&self) -> Uuid {
        self.root_node_id
    }

    pub fn root_cipher(&self) -> &ChaCha20Poly1305 {
        &self.root_cipher
    }
}

fn build_client() -> anyhow::Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(30))
        .build()?)
}

use crate::client::CloudClient;
use crate::crypto::ml_d_key_serde;
use crate::crypto::ml_dsa_sk_65_serde;
use crate::region::Region;
use anyhow::Context;
use email_address::EmailAddress;
use ml_dsa::{MlDsa65, SigningKey};
use ml_kem::{MlKem1024, kem::DecapsulationKey};
use serde::{Deserialize, Serialize};
use serde_with::serde_as;
use std::path::PathBuf;
use tokio::sync::watch::Ref;
use tracing::info;
use uuid::Uuid;

#[derive(Default, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub(super) enum NameConflictBehaviour {
    #[default]
    Rename,
    NewVersion,
}

#[serde_as]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CloudClientData {
    #[serde(with = "ml_dsa_sk_65_serde")]
    pub signing_key: SigningKey<MlDsa65>,
    #[serde(with = "ml_d_key_serde")]
    pub decapsulation_key: DecapsulationKey<MlKem1024>,
    pub encryption_key: [u8; 32],
    pub email: EmailAddress,
    pub root_node_id: Uuid,
    pub region: Region,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct ClientConfig {
    data: Option<CloudClientData>,
    pub(super) name_conflict_behaviour: NameConflictBehaviour,
    mount_name: String,
}

fn default_mount_name() -> String {
    "Nectan".into()
}

impl Default for ClientConfig {
    fn default() -> Self {
        Self {
            data: None,
            name_conflict_behaviour: NameConflictBehaviour::default(),
            mount_name: default_mount_name(),
        }
    }
}

impl CloudClient {
    pub fn config_dir() -> PathBuf {
        dirs::data_dir().unwrap().join("Nectan/cloud_config.bin")
    }

    pub fn config(&self) -> Ref<'_, ClientConfig> {
        self.config.borrow()
    }

    pub fn mount_name(&self) -> String {
        self.config().mount_name.clone()
    }

    pub fn set_mount_name(
        &self,
        mount_name: impl Into<String>,
    ) -> anyhow::Result<()> {
        let mount_name = mount_name.into();
        anyhow::ensure!(
            !mount_name.is_empty(),
            "Mount name cannot be empty."
        );
        anyhow::ensure!(
            mount_name != "."
                && mount_name != ".."
                && !mount_name.contains('/')
                && !mount_name.contains('\0'),
            "Mount name must be a single valid directory name."
        );

        let mut config = ClientConfig::clone(&self.config());
        config.mount_name = mount_name;
        self.update_config(config)
    }

    fn save_config(config: &ClientConfig) -> anyhow::Result<()> {
        let bytes = postcard::to_allocvec(config).unwrap();
        let _ = std::fs::create_dir_all(
            CloudClient::config_dir().parent().unwrap(),
        );
        std::fs::write(CloudClient::config_dir(), bytes)?;
        Ok(())
    }

    pub fn update_config(
        &self,
        config: ClientConfig,
    ) -> anyhow::Result<()> {
        CloudClient::save_config(&config)?;
        self.config.send_replace(config);
        Ok(())
    }

    pub fn persist_data(
        signing_key: &SigningKey<MlDsa65>,
        decapsulation_key: &DecapsulationKey<MlKem1024>,
        encryption_key: [u8; 32],
        root_node_id: Uuid,
        email: &EmailAddress,
        region: Region,
    ) -> anyhow::Result<()> {
        let mut config = CloudClient::load_config();
        config.data = Some(CloudClientData {
            signing_key: signing_key.to_owned(),
            email: email.to_owned(),
            decapsulation_key: decapsulation_key.to_owned(),
            encryption_key,
            region,
            root_node_id,
        });
        CloudClient::save_config(&config)
    }

    pub fn load_data() -> anyhow::Result<CloudClientData> {
        CloudClient::load_config()
            .data
            .context("Client data not found.")
    }

    pub fn load_config() -> ClientConfig {
        std::fs::read(CloudClient::config_dir())
            .ok()
            .and_then(|b| postcard::from_bytes(&b).ok())
            .unwrap_or_default()
    }

    pub fn purge_data_and_config() {
        match std::fs::remove_file(CloudClient::config_dir()) {
            Ok(()) => info!("Purged client config and data."),
            Err(_) => info!("Client config not found."),
        }
    }
}

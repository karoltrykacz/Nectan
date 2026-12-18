//! Client configuration and persistent data.

use std::path::PathBuf;

use ed25519_dalek::SigningKey;
use tracing::info;
use uuid::Uuid;

use crate::{
    client::{CloudClient, CloudClientData},
    region::Region,
};

impl CloudClient {
    pub fn data_dir() -> PathBuf {
        dirs::data_dir().unwrap().join("Nectan/cloud")
    }

    pub fn purge_data() {
        match std::fs::remove_file(CloudClient::data_dir()) {
            Ok(()) => {
                info!("Purged client data.");
            }
            Err(_) => {
                info!("Client data not found.");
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
}

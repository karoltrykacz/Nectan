#![allow(clippy::missing_panics_doc, clippy::missing_errors_doc)]

pub mod code_lookup;
pub mod common;
pub mod devices;
pub mod format;
pub mod messages;
pub mod path_tree;
pub mod protocol;
pub mod protocols;
pub mod storage;
pub mod stream;
pub mod transfers;
pub mod utils;
pub mod walker;

use crate::{
    devices::{DeviceId, Devices, UserInfo},
    messages::AppEvent,
    protocol::{
        ALPN, NectanProtocol, NectanState, announce_endpoint,
        start_mdns_discovery,
    },
    storage::Storage,
    transfers::Transfers,
};
use anyhow::Context;
use anyhow::Result;
use ed25519_dalek::SigningKey;
use iroh::{
    Endpoint,
    endpoint::{
        Connection, QuicTransportConfig,
        presets::{self},
    },
    protocol::{AcceptError, ProtocolHandler, Router},
};
pub use iroh::{EndpointAddr, EndpointId};
use std::{sync::Arc, time::Duration};
use tokio::sync::Mutex;

#[allow(clippy::too_many_arguments)]
pub async fn setup_core(
    app_event_tx: tokio::sync::mpsc::Sender<AppEvent>,
    device_id: DeviceId,
    userinfo: UserInfo,
    signing_key: SigningKey,
    devices: Devices,
    transfers: Transfers,
    storage: Arc<Storage>,
    local_only: bool,
) -> anyhow::Result<Arc<NectanState>> {
    let builder = if local_only {
        Endpoint::builder(presets::Minimal)
    } else {
        Endpoint::builder(presets::N0)
    };
    let builder = builder.transport_config(transport_config());
    let endpoint = builder.bind().await.context("Failed to bind")?;
    let mdns = Arc::new(Mutex::new(None));

    let state = NectanState::build(
        userinfo,
        device_id,
        signing_key,
        devices,
        transfers,
        app_event_tx,
        storage,
        mdns,
    );

    let s = Arc::new(state.clone());
    let prot = NectanProtocol::new(endpoint.clone(), s.clone());
    let router = Router::builder(endpoint).accept(ALPN, prot).spawn();

    s.attach_router(&router);

    tokio::spawn(start_mdns_discovery(s.clone()));
    tokio::spawn(announce_endpoint(s.clone()));

    Ok(s)
}

fn transport_config() -> QuicTransportConfig {
    QuicTransportConfig::builder()
        .stream_receive_window(32_000_000u32.into())
        .receive_window(128_000_000u32.into())
        .send_window(64_000_000u64)
        .initial_mtu(1200)
        .min_mtu(1200)
        .enable_segmentation_offload(true)
        .max_idle_timeout(Some(
            Duration::from_secs(20).try_into().unwrap(),
        ))
        .keep_alive_interval(Duration::from_secs(5))
        .build()
}

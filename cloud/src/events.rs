use crate::api::{Node, events::LiveEvent};
use anyhow::Context;
use futures::{SinkExt, StreamExt};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use std::time::Duration;
use tokio::sync::broadcast;
use tracing::{debug, error, info, warn};
use {
    tokio::time::{self, MissedTickBehavior},
    tokio_tungstenite::{
        connect_async,
        tungstenite::{Message, client::IntoClientRequest},
    },
};

const EVENTS_PING_INTERVAL: Duration = Duration::from_secs(30);
const MIN_BACKOFF: Duration = Duration::from_millis(250);
const MAX_BACKOFF: Duration = Duration::from_secs(7);

#[derive(Clone)]
pub struct LiveEvents {
    url: Url,
    tx: broadcast::Sender<LiveEvent>,
}

impl LiveEvents {
    pub fn new(
        base_url: &Url,
    ) -> (Self, broadcast::Receiver<LiveEvent>) {
        let mut url = base_url.join("events").unwrap();
        let scheme =
            if url.scheme() == "https" { "wss" } else { "ws" };
        url.set_scheme(scheme).unwrap();

        let (tx, rx) = broadcast::channel(1024);
        let this = Self { url, tx };

        this.spawn();

        (this, rx)
    }

    pub fn subscribe(&self) -> broadcast::Receiver<LiveEvent> {
        self.tx.subscribe()
    }

    fn spawn(&self) {
        let url = self.url.clone();
        let tx = self.tx.clone();

        tokio::spawn(async move {
            let mut backoff = MIN_BACKOFF;
            loop {
                match run_once(&url, &tx, &mut backoff).await {
                    Ok(()) => {
                        info!("Live events closed.")
                    }
                    Err(err) => {
                        error!(%url, error = %err, "Live events dropped.")
                    }
                }
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(MAX_BACKOFF);
            }
        });
    }
}

async fn run_once(
    url: &Url,
    tx: &broadcast::Sender<LiveEvent>,
    backoff: &mut Duration,
) -> anyhow::Result<()> {
    debug!("Connecting to events gateway.");

    let req = url.as_str().into_client_request()?;
    let (mut ws, _) =
        time::timeout(Duration::from_secs(10), connect_async(req))
            .await
            .context("Failed to connect to events gateway.")??;

    info!(%url, "Connected to events gateway.");
    // Auth here...

    let mut ping = time::interval(EVENTS_PING_INTERVAL);

    ping.set_missed_tick_behavior(MissedTickBehavior::Skip);

    // Skip immediate first tick.
    ping.tick().await;

    // Parse, reset backoff on server's Connected, forward to receivers.
    let mut forward = |ev: LiveEvent| {
        if matches!(ev, LiveEvent::Connected) {
            *backoff = MIN_BACKOFF;
        }
        let _ = tx.send(ev);
    };

    debug!("Listening for live events.");
    loop {
        tokio::select! {
            _ = ping.tick() => {
                ws.send(Message::Ping(b"p".to_vec().into())).await?;
            }
            msg = ws.next() => match msg {
                None => return Ok(()),
                Some(Err(e)) => return Err(e.into()),
                Some(Ok(Message::Close(_))) => return Ok(()),
                Some(Ok(Message::Ping(p))) => ws.send(Message::Pong(p)).await?,
                Some(Ok(Message::Text(t))) => {
                    match serde_json::from_str::<LiveEvent>(t.as_str()) {
                        Ok(ev) => forward(ev),
                        Err(e) => warn!(error = %e, "Bad live event (text)"),
                    }
                }
                Some(Ok(Message::Binary(b))) => {
                    match postcard::from_bytes::<LiveEvent>(&b) {
                        Ok(ev) => forward(ev),
                        Err(e) => warn!(error = %e, "Bad live event (binary)"),
                    }
                }
                Some(Ok(_)) => {}
            }
        }
    }
}

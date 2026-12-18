use crate::api::events::LIVE_EVENTS_AUTH_TAG;
use crate::api::events::LiveEvent;
use crate::client::CloudClient;
use anyhow::bail;
use ed25519_dalek::Signer;
use futures::SinkExt;
use futures::StreamExt;
use tokio_tungstenite::tungstenite::Message;
use tracing::error;
use tracing::info;
use tracing::trace;

impl CloudClient {
    async fn connect_once() -> anyhow::Result<()> {
        Ok(())
    }
    pub async fn connect_live_events(&self) -> anyhow::Result<()> {
        info!("Connecting to LiveEventsService.");
        let (ws, r) = tokio_tungstenite::connect_async(
            "ws://localhost:3333/live_events",
        )
        .await?;
        let (mut tx, mut rx) = ws.split();
        info!("Connected to LiveEventsService.");
        let challenge = match rx.next().await {
            Some(Ok(Message::Binary(b))) => b,
            _ => bail!("No auth challenge received"),
        };
        trace!("Signing challenge.");
        let mut signed = LIVE_EVENTS_AUTH_TAG.to_vec();
        signed.extend_from_slice(&challenge);
        let sig = self.master_key.sign(&signed);

        let mut out = Vec::with_capacity(96);
        out.extend_from_slice(
            self.master_key.verifying_key().as_bytes(),
        );
        out.extend_from_slice(&sig.to_bytes());
        tx.send(Message::Binary(out.into())).await?;
        trace!("Sent signed challenge.");

        let Some(Ok(Message::Binary(b))) = rx.next().await else {
            bail!("Connection closed before Ok (auth failed)");
        };
        let LiveEvent::Ok = postcard::from_bytes::<LiveEvent>(&b)?
        else {
            bail!("Expected Ok event");
        };

        info!("Server granted access.");

        while let Some(msg) = rx.next().await {
            if let Err(e) = msg.as_ref() {
                error!("Failed to read LiveEvent {e}.");
            }

            if let Message::Binary(b) = msg.unwrap() {
                let event: LiveEvent = postcard::from_bytes(&b)?;
                info!("Received new event from server {event:#?}.");
            }
        }

        Ok(())
    }
}

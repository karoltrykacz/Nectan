//! Pending Actions are actions that require user input.

use crate::client::CloudClient;
use futures::lock::Mutex;
use std::sync::Arc;
use tokio::sync::mpsc::Receiver;
use uuid::Uuid;

#[derive(Clone)]
pub struct PendingAction {
    id: Uuid,
    title: String,
    subtitle: String,
    on_action: Arc<dyn Fn(String) + Send + Sync>,
}

#[derive(Clone)]
pub struct PendingActions {
    inner: Arc<Mutex<Vec<PendingAction>>>,
    rx: Arc<tokio::sync::mpsc::Receiver<PendingAction>>,
    tx: tokio::sync::mpsc::Sender<PendingAction>,
}

impl PendingActions {
    pub(crate) fn new() -> Self {
        let (tx, rx) = tokio::sync::mpsc::channel(4);
        PendingActions {
            inner: Arc::new(Mutex::new(Vec::new())),
            rx: Arc::new(rx),
            tx,
        }
    }

    pub(crate) async fn add(&self, action: PendingAction) {
        self.inner.lock().await.push(action.clone());
        self.tx.send(action);
    }
}

impl CloudClient {
    pub fn listen_for_actions(&self) -> Arc<Receiver<PendingAction>> {
        self.pending_actions.rx.clone()
    }
}

//! UniversalClipboardProtocol
//! Synchronizes clipboard state inside cluster of connected devices.
//! Big files (under set threshold) are downloaded lazily on paste.

use crate::stream::StreamPair;
use clipboard_rs::{
    Clipboard, ClipboardContent, ClipboardContext, ClipboardHandler,
    ClipboardWatcher, ClipboardWatcherContext, ContentFormat,
    RustImageData, common::RustImage,
};
use iroh::{
    endpoint::Connection,
    protocol::{AcceptError, ProtocolHandler},
};
use serde::{Deserialize, Serialize};
use std::{
    fmt,
    sync::{Arc, Mutex},
};
use tokio::sync::watch;
use tracing::{info, warn};

pub const CLIPBOARD_ALPN: &[u8] = b"nectan/clipboard/0";

const MB: u64 = 1024 * 1024;

/// Files below this threshold are sent immediately.
/// Larger ones are downloaded lazily.
/// TODO this shold be tuneable.
const SMALL_FILE_THRESHOLD: u64 = 64 * MB;

const FORMATS: [ContentFormat; 5] = [
    ContentFormat::Files,
    ContentFormat::Image,
    ContentFormat::Html,
    ContentFormat::Rtf,
    ContentFormat::Text,
];

#[derive(Debug, Clone)]
pub struct UniversalClipboardProtocol {
    clipboard: SystemClipboard,
}

impl UniversalClipboardProtocol {
    pub fn new() -> anyhow::Result<Self> {
        Ok(Self {
            clipboard: SystemClipboard::spawn()?,
        })
    }

    pub async fn sync_with(
        &self,
        conn: Connection,
    ) -> anyhow::Result<()> {
        handle_connection(conn, self.clipboard.clone()).await
    }

    pub fn clipboard(&self) -> SystemClipboard {
        self.clipboard.clone()
    }
}

impl ProtocolHandler for UniversalClipboardProtocol {
    async fn accept(
        &self,
        conn: Connection,
    ) -> Result<(), AcceptError> {
        info!("New UniversalClipboard connection.");

        if let Err(e) = self.sync_with(conn).await {
            warn!("Connecton closed {e}.");
        }

        Ok(())
    }
}

async fn handle_connection(
    conn: Connection,
    clipboard: SystemClipboard,
) -> anyhow::Result<()> {
    tokio::try_join!(
        send_loop(&conn, clipboard.subscribe()),
        recv_loop(&conn, &clipboard),
    )?;
    Ok(())
}

/// Listen for changes on clipboard and send it to peer.
async fn send_loop(
    conn: &Connection,
    mut rx: watch::Receiver<Content>,
) -> anyhow::Result<()> {
    loop {
        rx.changed().await?;
        let content = rx.borrow_and_update().clone();
        let mut stream = StreamPair::open(conn).await?;
        stream.write(&content).await?;
    }
}

/// Receive content from peer and update current clipboard.
async fn recv_loop(
    conn: &Connection,
    clipboard: &SystemClipboard,
) -> anyhow::Result<()> {
    loop {
        let mut stream = StreamPair::accept(conn).await?;
        let content: Content = stream.read().await?;
        clipboard.set(content)?;
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Content {
    Empty,
    Text(String),
    RichText {
        text: String,
        html: Option<String>,
        rtf: Option<String>,
    },
    /// Image encoded as PNG bytes.
    Image(Vec<u8>),
    // TODO local path only: the wire needs the bytes (small) or a hash (large)
    File {
        path: String,
        size: u64,
    },
}

impl Content {
    pub fn is_large_file(&self) -> bool {
        matches!(self, Content::File { size, .. } if *size >= SMALL_FILE_THRESHOLD)
    }
}

#[derive(Clone)]
pub struct SystemClipboard {
    clipboard_context: Arc<Mutex<ClipboardContext>>,
    tx: watch::Sender<Content>,
    ignore: Arc<Mutex<Option<Content>>>,
}

impl fmt::Debug for SystemClipboard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SystemClipboard")
    }
}

impl SystemClipboard {
    pub fn spawn() -> anyhow::Result<Self> {
        let clipboard_context = Arc::new(Mutex::new(
            ClipboardContext::new()
                .map_err(|e| anyhow::anyhow!("{e}"))?,
        ));
        let this = Self {
            tx: watch::Sender::new(Content::Empty),
            ignore: Default::default(),
            clipboard_context,
        };

        let mut watcher = ClipboardWatcherContext::new()
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        watcher.add_handler(this.clone());
        std::thread::spawn(move || watcher.start_watch());

        Ok(this)
    }

    /// Subscribe to clipboard changes.
    pub fn subscribe(&self) -> watch::Receiver<Content> {
        self.tx.subscribe()
    }

    /// Writes content to the clipboard.
    pub fn set(&self, content: Content) -> anyhow::Result<()> {
        *self.ignore.lock().unwrap() = Some(content.clone());
        self.clipboard_context
            .lock()
            .unwrap()
            .set(content.into())
            .map_err(|e| anyhow::anyhow!("{e}"))
    }
}

impl ClipboardHandler for SystemClipboard {
    fn on_clipboard_change(&mut self) {
        let items =
            self.clipboard_context.lock().unwrap().get(&FORMATS);
        let content = Content::from(items.unwrap_or_default());
        let last = self.ignore.lock().unwrap().take().as_ref()
            == Some(&content);

        if content == Content::Empty || last {
            return;
        }

        // Publish only if the content differs, to avoid unnecessary network traffic.
        self.tx.send_if_modified(|current| {
            if *current == content {
                return false;
            }
            *current = content;
            true
        });
    }
}

// Some helpers

impl From<Vec<ClipboardContent>> for Content {
    fn from(items: Vec<ClipboardContent>) -> Self {
        let (mut file, mut image, mut text, mut html, mut rtf) =
            Default::default();

        for item in items {
            match item {
                ClipboardContent::Files(f) => {
                    file = f.into_iter().next()
                }
                ClipboardContent::Image(i) => {
                    image = i
                        .to_png()
                        .ok()
                        .map(|p| p.get_bytes().to_vec())
                }
                ClipboardContent::Text(t) => text = Some(t),
                ClipboardContent::Html(h) => html = Some(h),
                ClipboardContent::Rtf(r) => rtf = Some(r),
                ClipboardContent::Other(..) => {}
            }
        }

        if let Some(path) = file {
            let size = std::fs::metadata(&path)
                .map(|m| m.len())
                .unwrap_or(0);
            Content::File { path, size }
        } else if let Some(png) = image {
            Content::Image(png)
        } else if html.is_some() || rtf.is_some() {
            Content::RichText {
                text: text.unwrap_or_default(),
                html,
                rtf,
            }
        } else if let Some(text) = text {
            Content::Text(text)
        } else {
            Content::Empty
        }
    }
}

impl From<Content> for Vec<ClipboardContent> {
    fn from(content: Content) -> Self {
        match content {
            Content::Empty => vec![],
            Content::Text(t) => vec![ClipboardContent::Text(t)],
            Content::RichText { text, html, rtf } => [
                Some(ClipboardContent::Text(text)),
                html.map(ClipboardContent::Html),
                rtf.map(ClipboardContent::Rtf),
            ]
            .into_iter()
            .flatten()
            .collect(),
            Content::Image(png) => RustImageData::from_bytes(&png)
                .map(ClipboardContent::Image)
                .into_iter()
                .collect(),
            Content::File { path, .. } => {
                vec![ClipboardContent::Files(vec![path])]
            }
        }
    }
}

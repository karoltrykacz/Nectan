use crate::{
    api::{
        PrepareIdResponse,
        authentication::{
            AuthRequest, AuthResponse, EARLY_AUTH_TTL, ServerNonce,
        },
        user::{RegisterUserPayload, RegisterUserRequest},
    },
    client::{CloudClient, NECTAN_URL},
    crypto::{SALT_LEN, SEALED_KEY_LEN, seal},
    password::Password,
    region::Region,
};
use anyhow::bail;
use argon2::Argon2;
use blake3::KEY_LEN;
use chacha20poly1305::{ChaCha20Poly1305, KeyInit};
use ed25519_dalek::Signer;
use email_address::EmailAddress;
use http::StatusCode;
use rand::{Rng, rand_core::UnwrapErr, rngs::SysRng};
use std::{sync::Arc, time::Duration};
use tokio::sync::Mutex;
use tracing::{debug, info, trace, warn};
use uuid::Uuid;

pub struct Session {
    token: Uuid,
}
impl Session {
    pub fn new(token: Uuid) -> Self {
        Session { token }
    }
    fn token(&self) -> Uuid {
        self.token
    }
}

#[derive(Default, Clone)]
pub struct Auth {
    inner: Arc<Mutex<Option<Session>>>,
}

impl Auth {
    async fn set(&self, s: Session) {
        *self.inner.lock().await = Some(s);
    }
}

impl CloudClient {
    pub async fn register(
        email: EmailAddress,
        password: Password,
        region: Region,
        sent: tokio::sync::oneshot::Sender<()>,
    ) -> anyhow::Result<()> {
        // Create new account identity.
        let mut rng = UnwrapErr(SysRng);
        let master_key =
            ed25519_dalek::SigningKey::generate(&mut rng);

        let mut salt = [0u8; SALT_LEN];
        rng.fill_bytes(&mut salt);

        // Derive master key encryption key.
        // Aka the key that will wrap client's master key so it can be sent to servers.
        let mut master_encryption_key = [0u8; KEY_LEN];
        CloudClient::account_argon2_params().hash_password_into(
            password.get().as_bytes(),
            &salt,
            &mut master_encryption_key,
        )?;

        // Encrypt the master key.
        let cipher =
            ChaCha20Poly1305::new(&master_encryption_key.into());
        let aad = b"nectan/master-key/v1";
        let sealed_master_key: [u8; SEALED_KEY_LEN] =
            seal(&cipher, aad, master_key.as_bytes())
                .try_into()
                .unwrap();

        let client = reqwest::Client::new();

        let user_id = master_key.verifying_key();
        let p = RegisterUserPayload {
            user_id,
            email,
            sealed_master_key,
            salt,
            region,
        };
        let p = RegisterUserRequest::new(&master_key, p);
        let body = postcard::to_allocvec(&p).unwrap();

        let r = client
            .post(format!("{NECTAN_URL}/register"))
            .body(body)
            .send()
            .await?;

        if !r.status().is_success() {
            bail!(format!("Register error {}", r.status()))
        }

        let body = r.bytes().await?;
        let session_id = postcard::from_bytes::<Uuid>(&body)?;

        info!("Register email sent. Session id = {session_id}");
        let _ = sent.send(());

        let url = format!(
            "{NECTAN_URL}/poll_registered?session_id={session_id}"
        );

        let r = loop {
            let res = client.get(&url).send().await?;

            match res.status() {
                StatusCode::OK => {
                    info!("Registered");
                    break res;
                }
                StatusCode::REQUEST_TIMEOUT => {
                    tracing::info!("Poll timeout, retrying...");
                    continue;
                }
                code => bail!(code),
            }
        };

        let root_node_id: Uuid =
            postcard::from_bytes(&r.bytes().await?)?;

        CloudClient::persist_data(
            &master_key,
            master_encryption_key,
            root_node_id,
            region,
        )?;

        Ok(())
    }

    /// Get current auth bearer.
    pub async fn bearer(&self) -> anyhow::Result<Uuid> {
        let Some(s) = &*self.auth.inner.lock().await else {
            bail!("Not authorized")
        };
        Ok(s.token())
    }

    /// Call regional cloud opeator to obtain auth bearer.
    async fn authorize_once(&self) -> anyhow::Result<()> {
        let url = self.url.join("authorize").unwrap();
        info!("Authorizing client. [{url}].");

        let nonce = self.obtain_nonce().await?;
        let user_id = self.user_id;
        let sig =
            self.master_key.sign(&postcard::to_allocvec(&nonce)?);

        let r = AuthRequest {
            user_id,
            nonce,
            sig,
        };
        let r_body = postcard::to_allocvec(&r).unwrap();
        let r = self
            .client
            .get(url)
            .body(r_body)
            .send()
            .await?
            .error_for_status()?;

        let auth =
            postcard::from_bytes::<AuthResponse>(&r.bytes().await?)?;
        let s = Session::new(auth.bearer);
        self.auth.set(s).await;
        info!("Authorized client.");
        Ok(())
    }

    pub async fn authorize(self: Arc<Self>) -> anyhow::Result<()> {
        self.authorize_once().await?;

        tokio::spawn(async move {
            loop {
                tokio::time::sleep(EARLY_AUTH_TTL).await;
                trace!("Automatic auth renewal.");
                while let Err(e) = self.authorize_once().await {
                    warn!("Auth refresh failed: {e}");
                    tokio::time::sleep(Duration::from_secs(5)).await;
                }
            }
        });
        Ok(())
    }

    /// Get random number from server.
    async fn obtain_nonce(&self) -> anyhow::Result<ServerNonce> {
        trace!("Obtaining server nonce.");
        let r = self
            .client
            .get(format!("{NECTAN_URL}/nonce"))
            .send()
            .await?;
        let nonce =
            postcard::from_bytes::<ServerNonce>(&r.bytes().await?)?;
        trace!("Obtained server nonce {nonce:#?}.");
        Ok(nonce)
    }

    pub async fn prepare_id(
        &self,
    ) -> anyhow::Result<PrepareIdResponse> {
        debug!("Preparing id");
        let bearer = self.bearer().await?;
        let r = self
            .client
            .post(format!("{NECTAN_URL}/prepare_id"))
            .bearer_auth(bearer)
            .send()
            .await?
            .error_for_status()?
            .bytes()
            .await?;
        let r = postcard::from_bytes::<PrepareIdResponse>(&r)?;
        debug!("Id prepared");
        Ok(r)
    }

    /// Argon2 params for links.
    pub fn links_argon2_params() -> Argon2<'static> {
        let params =
            argon2::Params::new(64 * 1024, 3, 1, Some(32)).unwrap();
        argon2::Argon2::new(
            argon2::Algorithm::Argon2id,
            argon2::Version::V0x13,
            params,
        )
    }

    /// Argon2 params for master key.
    pub fn account_argon2_params() -> Argon2<'static> {
        let params =
            argon2::Params::new(256 * 1024, 3, 1, Some(32)).unwrap();
        argon2::Argon2::new(
            argon2::Algorithm::Argon2id,
            argon2::Version::V0x13,
            params,
        )
    }
}

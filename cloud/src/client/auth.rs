use crate::{
    api::{
        authentication::{
            AuthRequest, AuthResponse, EARLY_AUTH_TTL, ServerNonce,
        },
        user::{
            RegisterUserPayload, RegisterUserRequest,
            SEALED_ACCOUNT_SEED_LEN,
        },
    },
    client::{CloudClient, NECTAN_URL, api_client::ApiClient},
    crypto::{PlainKey, SALT_LEN, seal},
    filename::{FileName, PlainText},
    password::Password,
    region::Region,
};
use anyhow::{Context, bail};
use argon2::Argon2;
use chacha20poly1305::{ChaCha20Poly1305, KeyInit};
use email_address::EmailAddress;
use http::StatusCode;
use ml_dsa::{Keypair, MlDsa65, Signer, SigningKey};
use ml_kem::{DecapsulationKey, MlKem1024};
use rand::{Rng, rand_core::UnwrapErr, rngs::SysRng};
use std::{sync::Arc, time::Duration};
use tokio::sync::Mutex;
use tracing::{debug, info, warn};
use uuid::Uuid;

struct Session {
    token: Uuid,
}

#[derive(Default, Clone)]
pub struct Auth {
    inner: Arc<Mutex<Option<Session>>>,
}

impl Auth {
    pub(crate) async fn set(&self, token: Uuid) {
        *self.inner.lock().await = Some(Session { token });
    }

    pub(crate) async fn bearer(&self) -> Option<Uuid> {
        self.inner
            .lock()
            .await
            .as_ref()
            .map(|session| session.token)
    }
}

#[derive(Default)]
pub(crate) struct AuthWorker {
    task: std::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl AuthWorker {
    fn is_running(&self) -> bool {
        self.task
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|task| !task.is_finished())
    }

    fn start(&self, client: Arc<CloudClient>) {
        let mut task = self.task.lock().unwrap();
        if task.as_ref().is_some_and(|task| !task.is_finished()) {
            return;
        }

        let client = Arc::downgrade(&client);
        *task = Some(tokio::spawn(async move {
            loop {
                tokio::time::sleep(EARLY_AUTH_TTL).await;
                let mut retry = 0;
                loop {
                    let Some(client) = client.upgrade() else {
                        return;
                    };
                    match client.authorize_once().await {
                        Ok(()) => break,
                        Err(error) => {
                            retry += 1;
                            let delay =
                                super::api_client::renewal_retry_delay(retry);
                            warn!(
                                error = format_args!("{error:#}"),
                                ?delay,
                                "auth refresh failed"
                            );
                            drop(client);
                            tokio::time::sleep(delay).await;
                        }
                    }
                }
            }
        }));
    }
}

impl Drop for AuthWorker {
    fn drop(&mut self) {
        if let Some(task) = self.task.get_mut().unwrap().take() {
            task.abort();
        }
    }
}

impl CloudClient {
    pub async fn register(
        email: EmailAddress,
        password: Password,
        region: Region,
        sent: tokio::sync::oneshot::Sender<()>,
    ) -> anyhow::Result<()> {
        let mut rng = UnwrapErr(SysRng);

        // Create new account identity.
        let mut master_seed = [0u8; 32];
        rng.fill_bytes(&mut master_seed);

        let mut password_salt = [0u8; SALT_LEN];
        rng.fill_bytes(&mut password_salt);

        // Create key encryption key. Which encrypts private decapsulation key.
        let mut key_encryption_key = [0u8; 32];
        CloudClient::account_argon2_params().hash_password_into(
            password.get().as_bytes(),
            &password_salt,
            &mut key_encryption_key,
        )?;

        let cipher =
            ChaCha20Poly1305::new(&key_encryption_key.into());

        let sealed_account_seed: [u8; SEALED_ACCOUNT_SEED_LEN] =
            seal(&cipher, &[], &master_seed).try_into().unwrap();

        let mut hasher = blake3::Hasher::new_derive_key("kem-seed");
        hasher.update(&master_seed);

        let mut kem_seed = [0u8; 64];
        blake3::Hasher::new_derive_key("kem-seed")
            .update(&master_seed)
            .finalize_xof()
            .fill(&mut kem_seed);

        let d_key = DecapsulationKey::<MlKem1024>::from_seed(
            ml_kem::Seed::from(kem_seed),
        );
        let e_key = d_key.encapsulation_key().clone();

        let dsa_seed: [u8; 32] =
            blake3::derive_key("dsa-seed", &master_seed);
        let dsa_signing_key =
            SigningKey::<MlDsa65>::from_seed(&dsa_seed.into());
        let dsa_verifying_key: ml_dsa::VerifyingKey<MlDsa65> =
            dsa_signing_key.verifying_key();

        let api = ApiClient::new(reqwest::Url::parse(NECTAN_URL)?)?;

        // Obtain nonce with keyed blake3 hash. Required to create and seal first root node.
        let server_nonce: ServerNonce =
            api.post_public("nonce", &(), false).await?;

        // Prepare root node.
        let root_node_id = server_nonce.nonce;
        let root_node_key =
            crate::crypto::Key::<PlainKey>::generate();
        let root_name = FileName::<PlainText>::new("root")
            .unwrap()
            .seal(root_node_id, &cipher);
        let root_node_key = root_node_key.seal(root_node_id, &cipher);

        let p = RegisterUserPayload {
            email: email.clone(),
            dsa_verifying_key,
            e_key,
            sealed_account_seed,
            salt: password_salt,
            region,
            root_node_key,
            server_nonce,
            root_name,
        };
        let p = RegisterUserRequest::new(&dsa_signing_key, p);
        let session_id: Uuid =
            api.post_public("register", &p, false).await?;

        info!("Register email sent. Session id = {session_id}");
        let _ = sent.send(());

        let path = format!("register/poll?session_id={session_id}");
        tokio::time::timeout(Duration::from_secs(300), async {
            let mut retry = 0;
            loop {
                match api.post_public_status(&path, &()).await? {
                    (StatusCode::OK, _) => {
                        info!("Registered");
                        return Ok::<(), anyhow::Error>(());
                    }
                    (StatusCode::REQUEST_TIMEOUT, retry_after) => {
                        retry += 1;
                        let delay = retry_after.unwrap_or_else(|| {
                            super::api_client::renewal_retry_delay(retry)
                        });
                        debug!(
                            ?delay,
                            "registration poll timed out; retrying"
                        );
                        tokio::time::sleep(delay).await;
                    }
                    (status, _) => bail!(
                        "registration failed with HTTP {status}"
                    ),
                }
            }
        })
        .await
        .context("Registration polling exceeded five minutes")??;

        CloudClient::persist_data(
            &dsa_signing_key,
            &d_key,
            key_encryption_key,
            root_node_id,
            &email,
            region,
        )?;
        Ok(())
    }

    /// Call regional cloud opeator to obtain auth bearer.
    async fn authorize_once(&self) -> anyhow::Result<()> {
        info!("Authorizing client.");
        let nonce = self
            .obtain_nonce()
            .await
            .context("Failed to obtain server nonce.")?;
        let sig =
            self.signing_key.sign(&postcard::to_allocvec(&nonce)?);

        let request = AuthRequest {
            email: self.email.clone(),
            nonce,
            sig,
        };
        let auth: AuthResponse = self
            .api
            .post_public("authorize", &request, false)
            .await?;
        self.api.set_bearer(auth.bearer).await;
        info!("Authorized client.");
        Ok(())
    }

    pub async fn authorize(self: Arc<Self>) -> anyhow::Result<()> {
        if self.auth_worker.is_running() {
            return Ok(());
        }
        self.authorize_once().await?;
        self.auth_worker.start(self.clone());
        Ok(())
    }

    /// Get random number from server with keyed hash.
    pub async fn obtain_nonce(&self) -> anyhow::Result<ServerNonce> {
        let nonce = self.api.post_public("nonce", &(), false).await?;
        debug!("Server nonce {nonce:#?}.");
        Ok(nonce)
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
            argon2::Params::new(64 * 1024, 3, 1, Some(32)).unwrap();
        argon2::Argon2::new(
            argon2::Algorithm::Argon2id,
            argon2::Version::V0x13,
            params,
        )
    }
}

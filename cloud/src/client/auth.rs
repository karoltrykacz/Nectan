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
    client::{CloudClient, NECTAN_URL},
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

        let client = reqwest::Client::new();

        // Obtain nonce with keyed blake3 hash. Required to create and seal first root node.
        let r =
            client.post(format!("{NECTAN_URL}/nonce")).send().await?;
        let server_nonce =
            postcard::from_bytes::<ServerNonce>(&r.bytes().await?)?;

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
            "{NECTAN_URL}/register/poll?session_id={session_id}"
        );

        loop {
            let res = client.post(&url).send().await?;

            match res.status() {
                StatusCode::OK => {
                    info!("Registered");
                    break;
                }
                StatusCode::REQUEST_TIMEOUT => {
                    tracing::info!("Poll timeout, retrying...");
                    continue;
                }
                code => bail!(code),
            }
        }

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
        let nonce = self
            .obtain_nonce()
            .await
            .context("Failed to obtain server nonce.")?;
        let sig =
            self.signing_key.sign(&postcard::to_allocvec(&nonce)?);

        let r = AuthRequest {
            email: self.email.clone(),
            nonce,
            sig,
        };

        let r_body = postcard::to_allocvec(&r).unwrap();
        let r = self
            .client
            .post(url)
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

    /// Get random number from server with keyed hash.
    pub async fn obtain_nonce(&self) -> anyhow::Result<ServerNonce> {
        let bytes = self
            .client
            .post(self.url.join("nonce").unwrap())
            .send()
            .await?
            .error_for_status()?
            .bytes()
            .await?;
        let nonce = postcard::from_bytes(&bytes)?;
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

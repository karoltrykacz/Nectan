use std::sync::Arc;

use cloud_client::{client::CloudClient, password::Password};
use email_address::EmailAddress;
use tracing::info;

async fn load_client() -> CloudClient {
    if let Some(client) = CloudClient::new() {
        info!("Loaded client.");
        return client;
    } else {
        info!("Registering new client.");
        let email = EmailAddress::new_unchecked("nectan@nectan.co");
        let password = "Hujek123123123@";
        let password = Password::new(password).unwrap();
        let (tx, _rx) = tokio::sync::oneshot::channel();
        CloudClient::register(
            email,
            password,
            cloud_client::region::Region::EuCentral1,
            tx,
        )
        .await
        .unwrap();
        CloudClient::new().unwrap()
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt().without_time().init();
    let client = load_client().await;
    let client = Arc::new(client);

    CloudClient::authorize(client.clone()).await?;

    client.sync().await?;

    Ok(())
}

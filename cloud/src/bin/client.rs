use anyhow::Context;
use cloud_client::{client::CloudClient, password::Password};
use email_address::EmailAddress;
use ml_kem::{Encapsulate, KeyExport};
use tracing::info;

async fn load_client() -> CloudClient {
    if let Ok(client) = CloudClient::new() {
        info!("Loaded client.");
        return client;
    } else {
        info!("Registering.");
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
        .expect("Failed to register");
        CloudClient::new().unwrap()
    }
}

fn cleanup_stale_mount(path: &std::path::Path) -> anyhow::Result<()> {
    let Err(error) = std::fs::metadata(path) else {
        return Ok(());
    };
    if error.raw_os_error() != Some(libc::ENOTCONN) {
        return Ok(());
    }

    info!("Removing disconnected mount at {}", path.display());
    let status = std::process::Command::new("fusermount3")
        .arg("-u")
        .arg(path)
        .status()
        .context("Failed to run fusermount3")?;
    if !status.success() {
        anyhow::bail!("Failed to remove stale mount: {status}");
    }
    Ok(())
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    use ml_kem::{Kem, MlKem768};
    let (decaps_key, encaps_key) = MlKem768::generate_keypair();
    let encaps_key_bytes = encaps_key.to_bytes();
    println!("Encaps key bytes len {}", encaps_key_bytes.len());

    let recipient_pk = encaps_key;
    let (kem_ciphertext, shared_secret) = recipient_pk.encapsulate();

    // // tracing_subscriber::fmt()
    // //     .without_time()
    // //     .with_max_level(LevelFilter::DEBUG)
    // //     .init();
    // tracing_subscriber::registry()
    //     .with(tracing_subscriber::fmt::layer().without_time())
    //     .with(
    //         Targets::new()
    //             .with_target("cloud_client", LevelFilter::DEBUG),
    //     )
    //     .init();
    //
    // // CloudClient::purge_data_and_config();
    //
    // let client = load_client().await;
    // let client = Arc::new(client);
    //
    // CloudClient::authorize(client.clone()).await?;
    // client.clone().sync().await?;
    //
    // // client.sync_all().await?;
    //
    // // let all_nodes = client.database.get_all_nodes().await?;
    // // println!("ALL LOCAL NODES LEN {}", all_nodes.len());
    // // let r = client.list_root_dir().await?;
    // // let ids: Vec<Uuid> = r.children.iter().map(|n| n.id).collect();
    // // client.delete_nodes(&ids).await?;
    //
    // let mountpoint = dirs::home_dir()
    //     .context("Could not determine home directory")?
    //     .join(client.mount_name());
    // let _ = std::fs::create_dir_all(&mountpoint);
    // cleanup_stale_mount(&mountpoint)?;
    //
    // let path = PathBuf::from(
    //     "/home/karol/Music/MP3/Disc 1 - 808s & Heartbreak/01 - Say You Will.mp3",
    // );
    // let filename = path.file_name().unwrap().to_str().unwrap();
    // info!("Uploading {filename}");
    // tokio::spawn(client.clone().run_upload_worker());
    // // client.shedule_upload(client.root_node_id(), path).await?;
    //
    // let filesystem = Filesystem::new(client.clone());
    // let session = filesystem.mount(&mountpoint)?;
    // info!("Mounted at {}", mountpoint.display());
    //
    // let mut terminate = tokio::signal::unix::signal(
    //     tokio::signal::unix::SignalKind::terminate(),
    // )?;
    // tokio::select! {
    //     result = tokio::signal::ctrl_c() => result?,
    //     _ = terminate.recv() => {},
    // }
    //
    // drop(session);
    // info!("Unmounted {}", mountpoint.display());
    //
    // // let holidays = client
    // //     .create_dir(client.root_node_id, "Holidays")
    // //     .await
    // //     .context("Failed to create directory.")?;
    //
    // // let holidays = client
    // //     .create_dir(client.root_node_id, "Holidays")
    // //     .await
    // //     .context("Failed to create directory.")?;
    //
    // info!("All good.");

    Ok(())
}

use futures::StreamExt;
use iroh::{
    Endpoint, EndpointId, endpoint::presets::N0, protocol::Router,
};
use iroh_mdns_address_lookup::{DiscoveryEvent, MdnsAddressLookup};
use nectan_core::universal_clipboard::{
    CLIPBOARD_ALPN, UniversalClipboardProtocol,
};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt().without_time().init();

    let endpoint = Endpoint::bind(N0).await?;

    let prot = UniversalClipboardProtocol::new()?;
    let clipboard = prot.clipboard();
    let p = prot.clone();
    let id = endpoint.id();
    let ep = endpoint.clone();
    tokio::spawn(async move {
        let mdns = MdnsAddressLookup::builder()
            .service_name("nectan_user")
            .advertise(true)
            .build(id)
            .unwrap();
        let mut events = mdns.subscribe().await;
        while let Some(event) = events.next().await {
            match event {
                DiscoveryEvent::Discovered {
                    endpoint_info, ..
                } => {
                    let ep_id = endpoint_info.endpoint_id;

                    if let Ok(conn) =
                        ep.connect(ep_id, CLIPBOARD_ALPN).await
                    {
                        println!("Connected to remote device!");

                        if let Err(e) = p.sync_with(conn).await {
                            eprintln!("connection closed: {e}");
                        };
                    }
                }
                _ => {}
            }
        }
    });

    let router = Router::builder(endpoint.clone())
        .accept(CLIPBOARD_ALPN, prot.clone())
        .spawn();

    let _ = clipboard.set(
        nectan_core::universal_clipboard::Content::Text(
            endpoint.id().to_string(),
        ),
    );
    println!(
        "Clipboard endpoint id {}. [Copied to clipboard ;p]",
        endpoint.id()
    );

    if let Some(id) = std::env::args().nth(1) {
        let conn = endpoint
            .connect(id.parse::<EndpointId>()?, CLIPBOARD_ALPN)
            .await?;

        println!("Connected to remote device!");

        if let Err(e) = prot.sync_with(conn).await {
            eprintln!("connection closed: {e}");
        };
    }

    println!("Awaiting connections.");

    tokio::signal::ctrl_c().await?;
    router.shutdown().await?;
    Ok(())
}

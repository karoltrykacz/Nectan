use reqwest::Url;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;
use std::time::{Duration, Instant};
use tokio::{
    net::{TcpStream, lookup_host},
    time::timeout,
};
use tracing::info;

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize,
)]
#[repr(u16)]
pub enum Region {
    /// Amsterdam
    EuCentral1 = 0,
    // Oregon
    // UsWest1,
    //
    // San Jose, CA
    // UsWest2,
    //
    // UsEast1,      // Virginia
    // UsEast2,      // Virginia
    // UsCentral1,   // Plano, Texas
    // CaCentral1,   // Toronto
    // EuWest1,      // United Kingdom
    // EuWest3,      // United Kingdom
    // EuWest2,      // Paris
    // EuCentral2,   // Frankfurt
    // EuSouth1,     // Milan
    // ApNortheast1, // Tokyo
    // ApNortheast2, // Osaka
    // ApSoutheast1, // Singapore
    // ApSoutheast2, // Sydney
}

impl fmt::Display for Region {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Region {
    pub const ALL: [Region; 1] = [
        // Self::UsWest1,
        // Self::UsWest2,
        // Self::UsEast1,
        // Self::UsEast2,
        // Self::UsCentral1,
        // Self::CaCentral1,
        // Self::EuWest1,
        // Self::EuWest3,
        // Self::EuWest2,
        Self::EuCentral1,
        // Self::EuCentral2,
        // Self::EuSouth1,
        // Self::ApNortheast1,
        // Self::ApNortheast2,
        // Self::ApSoutheast1,
        // Self::ApSoutheast2,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            // Self::UsWest1 => "us-west-1",
            // Self::UsWest2 => "us-west-2",
            // Self::UsEast1 => "us-east-1",
            // Self::UsEast2 => "us-east-2",
            // Self::UsCentral1 => "us-central-1",
            // Self::CaCentral1 => "ca-central-1",
            // Self::EuWest1 => "eu-west-1",
            // Self::EuWest2 => "eu-west-2",
            // Self::EuWest3 => "eu-west-3",
            Self::EuCentral1 => "eu-central-1",
            // Self::EuCentral2 => "eu-central-2",
            // Self::EuSouth1 => "eu-south-1",
            // Self::ApNortheast1 => "ap-northeast-1",
            // Self::ApNortheast2 => "ap-northeast-2",
            // Self::ApSoutheast1 => "ap-southeast-1",
            // Self::ApSoutheast2 => "ap-southeast-2",
        }
    }

    pub fn index(self) -> u16 {
        self as u16
    }

    pub fn from_index(i: u16) -> Option<Self> {
        Self::ALL.iter().copied().find(|r| r.index() == i)
    }

    pub fn from_code(s: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|r| r.as_str() == s)
    }

    pub fn endpoint(&self) -> String {
        match self {
            r => format!("https://s3.{}.wasabisys.com", r.as_str()),
        }
    }

    fn host(&self) -> String {
        self.endpoint().trim_start_matches("https://").to_string()
    }

    async fn probe(&self, samples: usize) -> Option<Duration> {
        let host = self.host();
        let addr =
            lookup_host((host.as_str(), 443)).await.ok()?.next()?;

        let mut times = Vec::with_capacity(samples);
        for _ in 0..samples {
            let t = Instant::now();
            if let Ok(Ok(_)) = timeout(
                Duration::from_secs(2),
                TcpStream::connect(addr),
            )
            .await
            {
                times.push(t.elapsed());
            }
        }
        if times.is_empty() {
            return None;
        }
        times.sort();
        Some(times[times.len() / 2])
    }
    pub async fn closest() -> anyhow::Result<Region> {
        info!("Finding closest region.");

        let results = futures::future::join_all(
            Self::ALL.iter().map(|r| async move {
                let d = timeout(Duration::from_secs(2), r.probe(3))
                    .await
                    .ok()
                    .flatten();
                (*r, d)
            }),
        )
        .await;

        let region = results
            .into_iter()
            .filter_map(|(r, d)| d.map(|d| (r, d)))
            .min_by_key(|(_, d)| *d)
            .map(|(r, _)| r)
            .ok_or_else(|| anyhow::anyhow!("No region reachable"))?;

        info!("Closest region = {region}");
        Ok(region)
    }

    pub fn operator_url(&self) -> Url {
        // Url::from_str(&format!("https://{}.nectan.co", { self.as_str() })).unwrap()
        Url::from_str(&"http://localhost:3333").unwrap()
    }
}

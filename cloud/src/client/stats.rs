use crate::{api::stats::CloudDriveStats, client::CloudClient};

impl CloudClient {
    /// Fetch stats of owned drive.
    pub async fn fetch_stats(
        &self,
    ) -> anyhow::Result<CloudDriveStats> {
        self.post("stats", &()).await
    }
}

use crate::client::CloudClient;
use serde::{Serialize, de::DeserializeOwned};
use tracing::{debug, error, instrument};
use uuid::Uuid;

impl CloudClient {
    #[instrument(level = "debug", skip_all, fields(path = %path), err(Debug))]
    pub(crate) async fn post<Req, Res>(
        &self,
        path: &str,
        req: &Req,
    ) -> anyhow::Result<Res>
    where
        Req: Serialize,
        Res: DeserializeOwned,
    {
        let response = self.api.post(path, req).await?;
        debug!("decoded response");
        Ok(response)
    }

    #[instrument(level = "debug", skip_all, fields(path = %path), err(Debug))]
    pub(crate) async fn get<Res>(
        &self,
        path: &str,
    ) -> anyhow::Result<Res>
    where
        Res: DeserializeOwned,
    {
        self.api.get(path).await.map_err(Into::into)
    }

    #[instrument(level = "debug", skip_all, fields(path = %path))]
    pub(crate) async fn post_with_error<Req, Res, E>(
        &self,
        path: &str,
        req: &Req,
    ) -> Result<Res, E>
    where
        Req: Serialize,
        Res: DeserializeOwned,
        E: DeserializeOwned + From<anyhow::Error>,
    {
        self.api.post_with_error(path, req).await
    }

    #[instrument(level = "debug", skip_all, fields(%node))]
    pub async fn or_sync<T, E: std::fmt::Display>(
        &self,
        node: Uuid,
        op: impl Future<Output = Result<T, E>>,
    ) -> Option<T> {
        match op.await {
            Ok(v) => Some(v),
            Err(e) => {
                error!(error = %e, "[DB] operation failed, resyncing node");
                self.sync_node_detached(node);
                None
            }
        }
    }

    #[instrument(level = "debug", skip_all, fields(count = nodes.len()))]
    pub async fn or_sync_multiple<T, E: std::fmt::Display>(
        &self,
        nodes: &[Uuid],
        op: impl Future<Output = Result<T, E>>,
    ) -> Option<T> {
        match op.await {
            Ok(v) => Some(v),
            Err(e) => {
                error!(error = %e, ?nodes, "[DB] operation failed, resyncing nodes");
                self.sync_nodes_detached(nodes.to_vec());
                None
            }
        }
    }
}

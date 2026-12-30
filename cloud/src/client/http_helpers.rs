use crate::client::CloudClient;
use http::StatusCode;
use serde::{Serialize, de::DeserializeOwned};
use tracing::{debug, error, instrument, warn};
use uuid::Uuid;

fn traced<E: Into<anyhow::Error>>(
    stage: &'static str,
) -> impl FnOnce(E) -> anyhow::Error {
    move |e| {
        let e = e.into();
        error!(
            stage,
            error = format_args!("{e:#}"),
            "request failed"
        );
        e
    }
}

impl CloudClient {
    #[instrument(level = "debug", skip_all, fields(path = %path), err(Debug))]
    pub async fn post<Req, Res>(
        &self,
        path: &str,
        req: &Req,
    ) -> anyhow::Result<Res>
    where
        Req: Serialize,
        Res: DeserializeOwned,
    {
        let bearer = self.bearer().await?;
        let url = self.url.join(path)?;
        let body = postcard::to_allocvec(req)?;

        let res = self
            .client
            .post(url)
            .bearer_auth(bearer)
            .body(body)
            .send()
            .await?;
        debug!(status = %res.status(), "response");

        let bytes = res.error_for_status()?.bytes().await?;

        Ok(postcard::from_bytes(&bytes)?)
    }

    #[instrument(level = "debug", skip_all, fields(path = %path), err(Debug))]
    pub async fn get<Res>(&self, path: &str) -> anyhow::Result<Res>
    where
        Res: DeserializeOwned,
    {
        let bearer = self.bearer().await?;
        let url = self.url.join(path)?;

        let res =
            self.client.get(url).bearer_auth(bearer).send().await?;
        debug!(status = %res.status(), "response");

        let bytes = res.error_for_status()?.bytes().await?;

        Ok(postcard::from_bytes(&bytes)?)
    }

    #[instrument(level = "debug", skip_all, fields(path = %path), err(Debug))]
    pub async fn delete(&self, path: &str) -> anyhow::Result<()> {
        let bearer = self.bearer().await?;
        let url = self.url.join(path)?;

        let res = self
            .client
            .delete(url)
            .bearer_auth(bearer)
            .send()
            .await?;
        debug!(status = %res.status(), "response");

        res.error_for_status()?;
        Ok(())
    }

    #[instrument(level = "debug", skip_all, fields(path = %path))]
    pub async fn post_with_error<Req, Res, E>(
        &self,
        path: &str,
        req: &Req,
    ) -> Result<Res, E>
    where
        Req: Serialize,
        Res: DeserializeOwned,
        E: DeserializeOwned + From<anyhow::Error>,
    {
        let bearer = self.bearer().await.map_err(traced("bearer"))?;
        let url = self.url.join(path).map_err(traced("url"))?;
        let body =
            postcard::to_allocvec(req).map_err(traced("encode"))?;

        let res = self
            .client
            .post(url)
            .bearer_auth(bearer)
            .body(body)
            .send()
            .await
            .map_err(traced("send"))?;

        let status = res.status();
        debug!(%status, "response");
        let bytes = res.bytes().await.map_err(traced("read"))?;

        if status.is_success() {
            return Ok(postcard::from_bytes(&bytes)
                .map_err(traced("decode"))?);
        }

        if status.is_client_error() {
            if let Ok(e) = postcard::from_bytes::<E>(&bytes) {
                warn!(%status, "server returned typed error");
                return Err(e);
            }
        }
        error!(%status, "unexpected status");
        Err(anyhow::anyhow!("unexpected status {status}").into())
    }

    #[instrument(level = "debug", skip_all, fields(path = %path))]
    pub async fn post_with_status<Req, Res, E>(
        &self,
        path: &str,
        req: &Req,
        on_status: impl FnOnce(Option<StatusCode>) -> E,
    ) -> Result<Res, E>
    where
        Req: Serialize,
        Res: DeserializeOwned,
    {
        let mut failed_status = None;
        let result: anyhow::Result<Res> = async {
            let bearer = self.bearer().await?;
            let url = self.url.join(path)?;
            let body = postcard::to_allocvec(req)?;

            let res = self
                .client
                .post(url)
                .bearer_auth(bearer)
                .body(body)
                .send()
                .await?;

            let status = res.status();
            debug!(%status, "response");
            if !status.is_success() {
                failed_status = Some(status);
                anyhow::bail!("unexpected status {status}");
            }

            Ok(postcard::from_bytes(&res.bytes().await?)?)
        }
        .await;

        result.map_err(|e| {
            error!(error = format_args!("{e:#}"), "request failed");
            on_status(failed_status)
        })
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

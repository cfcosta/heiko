//! One admission queue and dialer per provider client. Hyper owns
//! connection reuse within one Tokio runtime and one origin.

use std::{
    error::Error as _,
    fmt,
    io,
    sync::{Arc, Mutex},
    task::{Context, Poll},
    time::Duration,
};

use bytes::Bytes;
use futures_util::future::BoxFuture;
use http::Uri;
use http_body_util::Full;
use hyper_util::{
    client::legacy::{
        Client as HyperClient,
        connect::{Connected, Connection},
    },
    rt::{TokioExecutor, TokioIo, TokioTimer},
};
use tokio::{
    runtime::{Handle, Id},
    sync::{OwnedSemaphorePermit, Semaphore},
    time::Instant,
};
use tower_service::Service;
use url::Url;

use super::{
    CloseOnUnexpectedEof,
    Dialer,
    Request,
    Streaming,
    invalid,
    within,
};
use crate::retry::{AttemptBudget, Delivery};

/// HTTP limits per client, shared by its clones. Account refresh and
/// metadata use separate one-shot connections.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub max_active: usize,
    pub max_connecting: usize,
    /// Set to zero to use a fresh HTTP/1.1 connection on each request.
    pub max_idle_per_host: usize,
    pub idle_timeout: Duration,
    pub admission_timeout: Duration,
    pub connect_timeout: Duration,
    /// For pooled calls this includes checkout and connection setup.
    pub headers_timeout: Duration,
    pub max_request_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_active: 128,
            max_connecting: 16,
            max_idle_per_host: 8,
            idle_timeout: Duration::from_secs(60),
            admission_timeout: Duration::from_secs(30),
            connect_timeout: super::CONNECT_TIMEOUT,
            headers_timeout: super::HEADERS_TIMEOUT,
            max_request_bytes: 64 * 1024 * 1024,
        }
    }
}

type Pool<D> = HyperClient<Connector<D>, Full<Bytes>>;

struct Shared<D> {
    dialer: Arc<D>,
    limits: Limits,
    active: Arc<Semaphore>,
    connecting: Arc<Semaphore>,
    // Keep at most one pool. A runtime switch cannot reuse a socket
    // driven by a stopped or unrelated runtime. Live calls own clones.
    runtime: Mutex<Option<(Id, Pool<D>)>>,
}

/// A cloneable HTTP client. Use a separate instance for each account
/// and transport configuration. Authorization is bound to each request.
pub struct Client<D>(Arc<Shared<D>>);

impl<D> Clone for Client<D> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<D> fmt::Debug for Client<D> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Client")
            .field("limits", &self.0.limits)
            .finish_non_exhaustive()
    }
}

impl<D: Dialer> Client<D> {
    pub fn new(dialer: D, limits: Limits) -> Self {
        Self::shared(Arc::new(dialer), limits)
    }

    pub(crate) fn shared(dialer: Arc<D>, limits: Limits) -> Self {
        let capacity = |n: usize| {
            Arc::new(Semaphore::new(n.clamp(1, Semaphore::MAX_PERMITS)))
        };
        Self(Arc::new(Shared {
            dialer,
            limits,
            active: capacity(limits.max_active),
            connecting: capacity(limits.max_connecting),
            runtime: Mutex::new(None),
        }))
    }

    fn pool(&self) -> Pool<D> {
        let id = Handle::current().id();
        let mut slot = self.0.runtime.lock().expect("not poisoned");
        if let Some((owner, pool)) = slot.as_ref()
            && *owner == id
        {
            return pool.clone();
        }
        let limits = self.0.limits;
        let pool = HyperClient::builder(TokioExecutor::new())
            .pool_timer(TokioTimer::new())
            .pool_idle_timeout(limits.idle_timeout)
            .pool_max_idle_per_host(limits.max_idle_per_host)
            .http1_max_buf_size(128 * 1024)
            // Never replay an inference POST outside AttemptBudget.
            .retry_canceled_requests(false)
            .build(Connector {
                dialer: self.0.dialer.clone(),
                connecting: self.0.connecting.clone(),
                timeout: limits.connect_timeout,
            });
        *slot = Some((id, pool.clone()));
        pool
    }

    /// A single request with no redirects, transparent retries or
    /// automatic decompression. Drop the returned body to cancel.
    pub async fn open(
        &self,
        request: Request,
    ) -> io::Result<Streaming<D::Stream>> {
        let budget = AttemptBudget::default();
        let lease = self.admit(&budget).await?;
        self.submit(request, lease, &budget).await
    }

    pub(crate) async fn admit(
        &self,
        budget: &AttemptBudget,
    ) -> io::Result<OwnedSemaphorePermit> {
        let start = Instant::now();
        let permit = within(
            self.0.limits.admission_timeout,
            "HTTP admission timed out",
            async {
                Ok(self
                    .0
                    .active
                    .clone()
                    .acquire_owned()
                    .await
                    .expect("never closed"))
            },
        )
        .await;
        budget.current(|record| record.queued_for = start.elapsed());
        permit
    }

    pub(crate) async fn submit(
        &self,
        mut request: Request,
        lease: OwnedSemaphorePermit,
        budget: &AttemptBudget,
    ) -> io::Result<Streaming<D::Stream>> {
        let limits = self.0.limits;
        if request.body.len() > limits.max_request_bytes {
            return Err(invalid("HTTP request exceeded the byte limit"));
        }
        let body = Bytes::from(std::mem::take(&mut request.body));
        let pooled = limits.max_idle_per_host != 0;
        let req = request.build(body, pooled)?;
        let mut streaming = if pooled {
            let pool = self.pool();
            budget.current(|record| record.delivery = Delivery::Dispatched);
            let response = within(
                limits.headers_timeout,
                "HTTP upload or headers timed out",
                async {
                    pool.request(req).await.map_err(|err| {
                        // Only a proven connection failure is known to precede dispatch.
                        if err.is_connect() {
                            budget.current(|record| {
                                record.delivery = Delivery::Rejected
                            });
                        }
                        let kind = err
                            .source()
                            .and_then(|source| {
                                source.downcast_ref::<io::Error>()
                            })
                            .map_or(io::ErrorKind::Other, io::Error::kind);
                        io::Error::new(kind, err)
                    })
                },
            )
            .await?;
            super::streaming(response, None)
        } else {
            super::open_once(
                &*self.0.dialer,
                &request.url,
                req,
                Some(budget),
                limits,
            )
            .await?
        };
        streaming.lease = Some(lease);
        Ok(streaming)
    }
}

struct Connector<D> {
    dialer: Arc<D>,
    connecting: Arc<Semaphore>,
    timeout: Duration,
}

impl<D> Clone for Connector<D> {
    fn clone(&self) -> Self {
        Self {
            dialer: self.dialer.clone(),
            connecting: self.connecting.clone(),
            timeout: self.timeout,
        }
    }
}

impl<D: Dialer> Service<Uri> for Connector<D> {
    type Response = TokioIo<CloseOnUnexpectedEof<D::Stream>>;
    type Error = io::Error;
    type Future = BoxFuture<'static, io::Result<Self::Response>>;

    fn poll_ready(
        &mut self,
        _: &mut Context<'_>,
    ) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, uri: Uri) -> Self::Future {
        let connector = self.clone();
        Box::pin(async move {
            let url = Url::parse(&uri.to_string())
                .map_err(|_| invalid("invalid HTTP origin"))?;
            within(connector.timeout, "HTTP connect timed out", async {
                let _permit =
                    connector.connecting.acquire().await.expect("never closed");
                let stream = connector.dialer.dial(&url).await?;
                Ok(TokioIo::new(CloseOnUnexpectedEof(stream)))
            })
            .await
        })
    }
}

impl<S> Connection for CloseOnUnexpectedEof<S> {
    fn connected(&self) -> Connected {
        Connected::new()
    }
}

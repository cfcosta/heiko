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
        connect::{Connected, Connection, capture_connection},
    },
    rt::{TokioExecutor, TokioIo, TokioTimer},
};
use tokio::{
    runtime::{Handle, Id},
    sync::{OnceCell, OwnedSemaphorePermit, Semaphore},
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
use crate::{
    admission::Admission,
    retry::{Attempt, AttemptBudget, Quota, RetryRate},
};

/// HTTP limits per client, shared by its clones. Account refresh and
/// metadata use separate one-shot connections.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Extra inference attempts per client, across all its sessions.
    pub retry_rate: Option<RetryRate>,
    pub max_active: usize,
    /// Callers waiting for active capacity. Zero rejects excess calls immediately.
    pub max_waiting: usize,
    pub max_connecting: usize,
    /// Set to zero to use a fresh HTTP/1.1 connection on each request.
    pub max_idle_per_host: usize,
    pub idle_timeout: Duration,
    pub admission_timeout: Duration,
    pub connect_timeout: Duration,
    /// For pooled calls this includes checkout and connection setup.
    pub headers_timeout: Duration,
    pub max_request_bytes: usize,
    /// Offer h2 over ALPN. Use HTTP/1.1 if it is not selected.
    pub prefer_http2: bool,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            retry_rate: Some(RetryRate::default()),
            max_active: 128,
            max_waiting: 256,
            max_connecting: 16,
            max_idle_per_host: 8,
            idle_timeout: Duration::from_secs(60),
            admission_timeout: Duration::from_secs(30),
            connect_timeout: super::CONNECT_TIMEOUT,
            headers_timeout: super::HEADERS_TIMEOUT,
            max_request_bytes: 64 * 1024 * 1024,
            prefer_http2: false,
        }
    }
}

type Pool<D> = HyperClient<Connector<D>, Full<Bytes>>;

struct RuntimePool<D> {
    owner: Id,
    client: Pool<D>,
    first: Option<(url::Origin, Arc<OnceCell<()>>)>,
}

struct Shared<D> {
    dialer: Arc<D>,
    limits: Limits,
    admission: Admission,
    quota: Quota,
    connecting: Arc<Semaphore>,
    // Keep at most one pool. A runtime switch cannot reuse a socket
    // driven by a stopped or unrelated runtime. Live calls own clones.
    runtime: Mutex<Option<RuntimePool<D>>>,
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
        Self::with_quota(dialer, limits, Quota::new(limits.retry_rate))
    }

    /// Same dialer, independent admission, retry quota and sockets.
    pub(crate) fn reconfigured(&self, limits: Limits) -> Self {
        Self::shared(self.0.dialer.clone(), limits)
    }

    pub(crate) fn with_quota(
        dialer: Arc<D>,
        limits: Limits,
        quota: Quota,
    ) -> Self {
        Self(Arc::new(Shared {
            dialer,
            limits,
            admission: Admission::new(limits.max_active, limits.max_waiting),
            quota,
            connecting: Arc::new(Semaphore::new(
                limits.max_connecting.clamp(1, Semaphore::MAX_PERMITS),
            )),
            runtime: Mutex::new(None),
        }))
    }

    fn pool(&self, url: &Url) -> (Pool<D>, Option<Arc<OnceCell<()>>>) {
        let id = Handle::current().id();
        let mut slot = self.0.runtime.lock().expect("not poisoned");
        if let Some(pool) = slot.as_ref()
            && pool.owner == id
        {
            let gate = pool
                .first
                .as_ref()
                .filter(|(origin, ready)| {
                    !ready.initialized() && *origin == url.origin()
                })
                .map(|(_, ready)| ready.clone());
            return (pool.client.clone(), gate);
        }
        let limits = self.0.limits;
        let pool = HyperClient::builder(TokioExecutor::new())
            .pool_timer(TokioTimer::new())
            .pool_idle_timeout(limits.idle_timeout)
            .pool_max_idle_per_host(limits.max_idle_per_host)
            .http1_max_buf_size(128 * 1024)
            // Reserve enough receive credit for every default lane even if
            // the other 127 have a full window of unread data.
            .http2_initial_stream_window_size(128 * 1024)
            .http2_initial_connection_window_size(16 * 1024 * 1024)
            .http2_max_header_list_size(128 * 1024)
            // Never replay an inference POST outside AttemptBudget.
            .retry_canceled_requests(false)
            .build(Connector {
                dialer: self.0.dialer.clone(),
                connecting: self.0.connecting.clone(),
                timeout: limits.connect_timeout,
                prefer_http2: limits.prefer_http2,
            });
        let gate = limits.prefer_http2.then(|| Arc::new(OnceCell::new()));
        *slot = Some(RuntimePool {
            owner: id,
            client: pool.clone(),
            first: gate.clone().map(|ready| (url.origin(), ready)),
        });
        (pool, gate)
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
        let _timer = QueueTime(budget, Instant::now());
        budget
            .until_deadline(within(
                self.0.limits.admission_timeout,
                "HTTP admission timed out",
                async {
                    self.0.admission.acquire().await.ok_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::WouldBlock,
                            "HTTP admission queue is full",
                        )
                    })
                },
            ))
            .await
            .flatten()
    }

    pub(crate) fn retry_quota(&self) -> &Quota {
        &self.0.quota
    }

    /// Encoded body limit for this client. Use with [`Request::post_json_limited`].
    pub fn max_request_bytes(&self) -> usize {
        self.0.limits.max_request_bytes
    }

    pub(crate) async fn submit(
        &self,
        request: Request,
        lease: OwnedSemaphorePermit,
        budget: &AttemptBudget,
    ) -> io::Result<Streaming<D::Stream>> {
        let limits = self.0.limits;
        if request.body.len() > limits.max_request_bytes {
            return Err(invalid("HTTP request exceeded the byte limit"));
        }
        budget
            .until_deadline(self.send(request, lease, budget))
            .await?
    }

    async fn send(
        &self,
        mut request: Request,
        lease: OwnedSemaphorePermit,
        budget: &AttemptBudget,
    ) -> io::Result<Streaming<D::Stream>> {
        let limits = self.0.limits;
        let body = Bytes::from(std::mem::take(&mut request.body));
        let pooled = limits.max_idle_per_host != 0;
        let req = request.build(body, pooled)?;
        let mut streaming = if pooled {
            let (pool, gate) = self.pool(&request.url);
            let response = within(
                limits.headers_timeout,
                "HTTP upload or headers timed out",
                dispatch(pool, gate, req, budget),
            )
            .await?;
            super::streaming(response, None)
        } else {
            super::open_once(
                async {
                    let _permit = self
                        .0
                        .connecting
                        .acquire()
                        .await
                        .expect("never closed");
                    self.0.dialer.dial(&request.url).await
                },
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

// A dropped queue wait is still part of the cancelled attempt.
struct QueueTime<'a>(&'a AttemptBudget, Instant);

impl Drop for QueueTime<'_> {
    fn drop(&mut self) {
        self.0
            .current(|attempt| attempt.queued_for = self.1.elapsed());
    }
}

async fn dispatch<D: Dialer>(
    pool: Pool<D>,
    gate: Option<Arc<OnceCell<()>>>,
    mut request: http::Request<Full<Bytes>>,
    budget: &AttemptBudget,
) -> io::Result<http::Response<hyper::body::Incoming>> {
    let captured = gate.map(|ready| (ready, capture_connection(&mut request)));
    let mut send = std::pin::pin!(async {
        budget.current(Attempt::dispatch);
        pool.request(request).await
    });

    // A burst before ALPN completes would open one socket per caller.
    // Wait only for this origin's first checkout, never for model output.
    // Cancellation gives the next waiter a chance to connect. Each
    // caller still owns and polls its own POST exactly once.
    let mut early = None;
    if let Some((ready, mut connection)) = captured {
        ready
            .get_or_init(|| async {
                tokio::select! {
                    result = &mut send => early = Some(result),
                    _ = connection.wait_for_connection_metadata() => {}
                }
            })
            .await;
    }
    let result = match early {
        Some(result) => result,
        None => send.await,
    };
    result.map_err(|err| {
        // Only a proven connection failure is known to precede dispatch.
        if err.is_connect() {
            budget.current(Attempt::connect_failed);
        }
        let kind = err
            .source()
            .and_then(|source| source.downcast_ref::<io::Error>())
            .map_or(io::ErrorKind::Other, io::Error::kind);
        io::Error::new(kind, err)
    })
}

struct Connector<D> {
    dialer: Arc<D>,
    connecting: Arc<Semaphore>,
    timeout: Duration,
    prefer_http2: bool,
}

impl<D> Clone for Connector<D> {
    fn clone(&self) -> Self {
        Self {
            dialer: self.dialer.clone(),
            connecting: self.connecting.clone(),
            timeout: self.timeout,
            prefer_http2: self.prefer_http2,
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
                let (stream, version) = if connector.prefer_http2 {
                    connector.dialer.dial_with_alpn(&url).await?
                } else {
                    (connector.dialer.dial(&url).await?, http::Version::HTTP_11)
                };
                if !matches!(
                    version,
                    http::Version::HTTP_11 | http::Version::HTTP_2
                ) {
                    return Err(invalid("unsupported HTTP version"));
                }
                Ok(TokioIo::new(CloseOnUnexpectedEof(stream, version)))
            })
            .await
        })
    }
}

impl<S> Connection for CloseOnUnexpectedEof<S> {
    fn connected(&self) -> Connected {
        if self.1 == http::Version::HTTP_2 {
            Connected::new().negotiated_h2()
        } else {
            Connected::new()
        }
    }
}

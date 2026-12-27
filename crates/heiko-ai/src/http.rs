//! HTTP transport for account requests and streaming inference. The
//! one-shot functions use HTTP/1.1 and close the connection. Provider
//! clients share a [`Client`] across turns, using the same [`Dialer`].

mod pool;

use std::{
    error::Error as _,
    fmt,
    future::Future,
    io,
    marker::PhantomData,
    pin::Pin,
    sync::{Arc, LazyLock},
    task::{Context, Poll},
    time::Duration,
};

use bytes::Bytes;
use http::{
    Method,
    Uri,
    header::{CONNECTION, HOST, HeaderName, HeaderValue, USER_AGENT},
};
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper_util::rt::TokioIo;
pub use pool::{Client, Limits};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    net::TcpStream,
    sync::OwnedSemaphorePermit,
    task::JoinHandle,
};
use tokio_rustls::{
    TlsConnector,
    client::TlsStream,
    rustls::{
        ClientConfig,
        RootCertStore,
        crypto::ring,
        pki_types::ServerName,
    },
};
use url::Url;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
const HEADERS_TIMEOUT: Duration = Duration::from_secs(120);
const BODY_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_BODY_BYTES: usize = 16 * 1024 * 1024;

async fn within<T>(
    limit: Duration,
    phase: &'static str,
    operation: impl Future<Output = io::Result<T>>,
) -> io::Result<T> {
    tokio::time::timeout(limit, operation)
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, phase))?
}

/// What heiko sends as `User-Agent`.
pub fn user_agent() -> String {
    format!("heiko/{}", env!("CARGO_PKG_VERSION"))
}

/// Opens the byte stream a request to `url` runs over.
pub trait Dialer: Send + Sync + 'static {
    type Stream: AsyncRead + AsyncWrite + Unpin + Send + 'static;

    fn dial(
        &self,
        url: &Url,
    ) -> impl Future<Output = io::Result<Self::Stream>> + Send;

    /// Used only when a pooled HTTP caller opts into protocol negotiation.
    /// Existing dialers and the WebSocket upgrade retain HTTP/1.1.
    fn dial_with_alpn(
        &self,
        url: &Url,
    ) -> impl Future<Output = io::Result<(Self::Stream, http::Version)>> + Send
    {
        async { Ok((self.dial(url).await?, http::Version::HTTP_11)) }
    }
}

/// The real network: TCP, then TLS with rustls and Mozilla's roots. Only
/// `https` URLs.
#[derive(Debug, Clone, Copy, Default)]
pub struct Tls;

impl Dialer for Tls {
    type Stream = TlsStream<TcpStream>;

    async fn dial(&self, url: &Url) -> io::Result<Self::Stream> {
        Self::connect(url, tls_connector()).await
    }

    async fn dial_with_alpn(
        &self,
        url: &Url,
    ) -> io::Result<(Self::Stream, http::Version)> {
        static CONFIG: LazyLock<Arc<ClientConfig>> = LazyLock::new(|| {
            let mut config = tls_config();
            config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
            Arc::new(config)
        });
        let tls =
            Self::connect(url, TlsConnector::from(CONFIG.clone())).await?;
        let version = match tls.get_ref().1.alpn_protocol() {
            Some(b"h2") => http::Version::HTTP_2,
            Some(b"http/1.1") | None => http::Version::HTTP_11,
            _ => return Err(invalid("unsupported negotiated HTTP protocol")),
        };
        Ok((tls, version))
    }
}

impl Tls {
    async fn connect(
        url: &Url,
        connector: TlsConnector,
    ) -> io::Result<TlsStream<TcpStream>> {
        let invalid = |why: &str| {
            io::Error::new(io::ErrorKind::InvalidInput, format!("{why}: {url}"))
        };
        if url.scheme() != "https" && url.scheme() != "wss" {
            return Err(invalid("not an https URL"));
        }
        let host = url.host_str().ok_or_else(|| invalid("no host"))?;
        let port = url.port_or_known_default().unwrap_or(443);
        let tcp = TcpStream::connect((host, port)).await?;
        tcp.set_nodelay(true)?;
        let name = ServerName::try_from(host.to_owned()).map_err(|error| {
            io::Error::new(io::ErrorKind::InvalidInput, error)
        })?;
        connector.connect(name, tcp).await
    }
}

/// Shared TLS configuration built once per process so repeated dials
/// reuse the parsed Mozilla root certificate store.
fn shared_tls_config() -> Arc<ClientConfig> {
    static CONFIG: LazyLock<Arc<ClientConfig>> = LazyLock::new(|| {
        let roots = RootCertStore {
            roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
        };
        Arc::new(
            ClientConfig::builder_with_provider(Arc::new(
                ring::default_provider(),
            ))
            .with_safe_default_protocol_versions()
            .expect("ring supports the default protocol versions")
            .with_root_certificates(roots)
            .with_no_client_auth(),
        )
    });
    Arc::clone(&CONFIG)
}

/// heiko's TLS for every client it opens: rustls, the `ring` provider and
/// Mozilla's roots from `webpki-roots`, with no system certificate
/// store and no native crypto build.
pub fn tls_config() -> ClientConfig {
    (*shared_tls_config()).clone()
}

fn tls_connector() -> TlsConnector {
    TlsConnector::from(shared_tls_config())
}

/// A request to send.
#[derive(Clone)]
pub struct Request {
    pub method: &'static str,
    pub url: Url,
    /// Additional headers. The client supplies Host, Connection,
    /// Content-Length and Transfer-Encoding. Authorization is singular.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl fmt::Debug for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The URL path, credentials and query can also contain secrets.
        f.debug_struct("Request")
            .field("method", &self.method)
            .field("origin", &self.url.origin().ascii_serialization())
            .finish_non_exhaustive()
    }
}

impl Request {
    pub fn get(url: Url) -> Self {
        Self {
            method: "GET",
            url,
            headers: vec![("Accept".into(), "application/json".into())],
            body: Vec::new(),
        }
    }

    /// A form-encoded POST of `pairs`.
    pub fn post_form(url: Url, pairs: &[(&str, &str)]) -> Self {
        let body = url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs(pairs)
            .finish();
        Self {
            method: "POST",
            url,
            headers: vec![
                ("Accept".into(), "application/json".into()),
                (
                    "Content-Type".into(),
                    "application/x-www-form-urlencoded".into(),
                ),
            ],
            body: body.into_bytes(),
        }
    }

    /// A JSON POST. For large inputs, use [`Self::post_json_limited`]
    /// to enforce a limit during serialization.
    pub fn post_json(url: Url, body: &serde_json::Value) -> Self {
        Self::json_bytes(
            url,
            serde_json::to_vec(body).expect("serializing a JSON value"),
        )
    }

    /// Encode once and stop at the first write beyond `limit`, including
    /// JSON escapes. A size error has [`io::ErrorKind::FileTooLarge`].
    /// Pass [`Client::max_request_bytes`] for the connection pool's limit.
    pub fn post_json_limited(
        url: Url,
        body: &impl serde::Serialize,
        limit: usize,
    ) -> serde_json::Result<Self> {
        crate::wire_json::encode(body, limit)
            .map(|bytes| Self::json_bytes(url, bytes))
    }

    fn json_bytes(url: Url, body: Vec<u8>) -> Self {
        Self {
            method: "POST",
            url,
            headers: vec![("Content-Type".into(), "application/json".into())],
            body,
        }
    }

    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_owned(), value.to_owned()));
        self
    }

    pub fn bearer(self, token: &str) -> Self {
        self.header("Authorization", &format!("Bearer {token}"))
    }

    /// Converts into a validated `http::Request` for `hyper`. Refuses
    /// invalid methods, URIs, and header names/values (including CR/LF
    /// injection).
    fn to_hyper(&self) -> io::Result<http::Request<Full<Bytes>>> {
        self.build(Bytes::copy_from_slice(&self.body), false)
    }

    fn build(
        &self,
        body: Bytes,
        pooled: bool,
    ) -> io::Result<http::Request<Full<Bytes>>> {
        let method = Method::from_bytes(self.method.as_bytes())
            .map_err(|e| invalid(&format!("invalid HTTP method: {e}")))?;
        if !matches!(self.url.scheme(), "http" | "https")
            || !self.url.has_host()
            || !self.url.username().is_empty()
            || self.url.password().is_some()
        {
            return Err(invalid("invalid HTTP origin"));
        }
        let target = if pooled {
            &self.url[..url::Position::AfterQuery]
        } else {
            &self.url[url::Position::BeforePath..url::Position::AfterQuery]
        };
        let uri = Uri::try_from(target)
            .map_err(|e| invalid(&format!("invalid request URI: {e}")))?;
        let ua_value = HeaderValue::from_str(&user_agent())
            .map_err(|e| invalid(&format!("invalid User-Agent header: {e}")))?;

        let mut req = http::Request::builder()
            .method(method)
            .uri(uri)
            .body(Full::new(body))
            .map_err(|e| invalid(&format!("invalid HTTP request: {e}")))?;

        let headers = req.headers_mut();
        if !pooled {
            let host =
                &self.url[url::Position::BeforeHost..url::Position::AfterPort];
            headers.append(
                HOST,
                HeaderValue::from_str(host).map_err(|e| {
                    invalid(&format!("invalid Host header: {e}"))
                })?,
            );
            headers.append(CONNECTION, HeaderValue::from_static("close"));
        }
        headers.append(USER_AGENT, ua_value);
        for (name, value) in &self.headers {
            let header_name = HeaderName::from_bytes(name.as_bytes())
                .map_err(|e| invalid(&format!("invalid header name: {e}")))?;
            let mut header_value = HeaderValue::from_str(value)
                .map_err(|e| invalid(&format!("invalid header value: {e}")))?;
            if matches!(
                header_name,
                HOST | CONNECTION
                    | http::header::TRANSFER_ENCODING
                    | http::header::CONTENT_LENGTH
            ) {
                return Err(invalid("reserved HTTP framing header"));
            }
            if header_name == http::header::AUTHORIZATION
                && headers.contains_key(&header_name)
            {
                return Err(invalid("multiple HTTP authorization headers"));
            }
            if matches!(
                header_name.as_str(),
                "authorization"
                    | "proxy-authorization"
                    | "cookie"
                    | "dpop"
                    | "x-api-key"
                    | "x-goog-api-key"
            ) {
                header_value.set_sensitive(true);
            }
            headers.append(header_name, header_value);
        }
        Ok(req)
    }
}

/// A whole response.
#[derive(Clone, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    /// Response headers (lowercase names).
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl fmt::Debug for Response {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Response")
            .field("status", &self.status)
            .field("bytes", &self.body.len())
            .finish_non_exhaustive()
    }
}

impl Response {
    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    /// The first header named `name`, ignoring case.
    pub fn header(&self, name: &str) -> Option<&str> {
        header(&self.headers, name)
    }

    /// OpenAI's `x-request-id`, which support asks for.
    pub fn request_id(&self) -> Option<&str> {
        self.header("x-request-id")
    }
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

/// Sends `request` and reads the whole response.
pub async fn send<D: Dialer>(
    dialer: &D,
    request: &Request,
) -> io::Result<Response> {
    let mut streaming = open(dialer, request).await?;
    let body = streaming.read_limited(MAX_BODY_BYTES, BODY_TIMEOUT).await?;
    Ok(Response {
        status: streaming.status,
        headers: streaming.headers,
        body,
    })
}

/// Sends `request` and returns once the response head has arrived; the
/// body is read with [`Streaming::chunk`].
pub async fn open<D: Dialer>(
    dialer: &D,
    request: &Request,
) -> io::Result<Streaming<D::Stream>> {
    // A custom dialer may start work when constructing the future.
    let prepared = request.to_hyper()?;
    open_once(dialer.dial(&request.url), prepared, None, Limits::default())
        .await
}

async fn open_once<S>(
    dial: impl Future<Output = io::Result<S>>,
    http_request: http::Request<Full<Bytes>>,
    budget: Option<&crate::retry::AttemptBudget>,
    limits: Limits,
) -> io::Result<Streaming<S>>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let stream =
        within(limits.connect_timeout, "HTTP connect timed out", dial).await?;
    let io = TokioIo::new(CloseOnUnexpectedEof(stream, http::Version::HTTP_11));
    let (mut sender, conn) = hyper::client::conn::http1::handshake(io)
        .await
        .map_err(hyper_error)?;
    if let Some(budget) = budget {
        if budget.expired() {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "inference deadline exceeded",
            ));
        }
        budget.current(|attempt| {
            attempt.delivery = crate::retry::Delivery::Dispatched
        });
    }
    let response_fut = sender.send_request(http_request);
    let driver = AbortOnDrop(tokio::spawn(async move {
        let _ = conn.await;
    }));
    let response = within(
        limits.headers_timeout,
        "HTTP upload or headers timed out",
        async { response_fut.await.map_err(hyper_error) },
    )
    .await?;
    Ok(streaming(response, Some(driver)))
}

fn streaming<S>(
    response: http::Response<Incoming>,
    driver: Option<AbortOnDrop>,
) -> Streaming<S> {
    let (parts, body) = response.into_parts();
    let status = parts.status.as_u16();
    let headers = parts
        .headers
        .iter()
        .map(|(name, value)| {
            (
                name.as_str().to_owned(),
                String::from_utf8_lossy(value.as_bytes()).into_owned(),
            )
        })
        .collect();
    Streaming {
        status,
        headers,
        version: parts.version,
        body,
        lease: None,
        _driver: driver,
        _stream: PhantomData,
    }
}

/// Aborts the background HTTP/1.1 connection driver when dropped.
struct AbortOnDrop(JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// A response whose body is still arriving.
pub struct Streaming<S> {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    body: Incoming,
    pub version: http::Version,
    lease: Option<OwnedSemaphorePermit>,
    _driver: Option<AbortOnDrop>,
    _stream: PhantomData<fn() -> S>,
}

impl<S> fmt::Debug for Streaming<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Streaming")
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}

impl<S> Streaming<S> {
    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        header(&self.headers, name)
    }

    pub fn request_id(&self) -> Option<&str> {
        self.header("x-request-id")
    }

    /// The next piece of the body, `None` at its end.
    pub async fn chunk(&mut self) -> io::Result<Option<Vec<u8>>> {
        Ok(self.bytes().await?.map(|bytes| bytes.to_vec()))
    }

    /// Read to completion within a total time and space budget, including
    /// chunked or EOF-delimited bodies. Never classify partial error JSON.
    pub(crate) async fn read_limited(
        &mut self,
        max: usize,
        timeout: Duration,
    ) -> io::Result<Vec<u8>> {
        within(timeout, "HTTP response body timed out", async {
            let mut body = Vec::new();
            while let Some(chunk) = self.bytes().await? {
                if chunk.len() > max - body.len() {
                    return Err(invalid(
                        "HTTP response body exceeded the byte limit",
                    ));
                }
                body.extend_from_slice(&chunk);
            }
            Ok(body)
        })
        .await
    }

    /// A terminal event may precede the final chunk or a short trailer.
    /// Only drain successful pooled turns. User cancellation, failures
    /// and long tails cause Hyper to discard the unfinished response.
    pub(crate) fn finish(mut self, work: crate::retry::InFlight) {
        use hyper::body::Body as _;
        if self.lease.is_none()
            || self._driver.is_some()
            || self.version == http::Version::HTTP_2
            || self.body.is_end_stream()
        {
            return;
        }
        let lease = self.lease.take();
        let mut body = self.body;
        tokio::spawn(async move {
            let _work = work;
            let _lease = lease;
            let _ = tokio::time::timeout(Duration::from_millis(50), async {
                let mut remaining = 16 * 1024;
                while let Some(Ok(frame)) = body.frame().await {
                    if let Some(data) = frame.data_ref() {
                        if data.len() > remaining {
                            break;
                        }
                        remaining -= data.len();
                    }
                }
            })
            .await;
        });
    }

    /// Borrow the allocation directly from Hyper. Avoid retaining short
    /// slices beyond consumption of this frame.
    pub async fn bytes(&mut self) -> io::Result<Option<Bytes>> {
        loop {
            match self.body.frame().await {
                Some(Ok(frame)) => {
                    if let Ok(data) = frame.into_data()
                        && !data.is_empty()
                    {
                        return Ok(Some(data));
                    }
                }
                Some(Err(error)) => return Err(hyper_error(error)),
                None => {
                    self.lease.take();
                    return Ok(None);
                }
            }
        }
    }
}

/// Treats `UnexpectedEof` on read as clean EOF so a TLS peer that closes
/// without `close_notify` still ends an EOF-delimited response cleanly
/// (while hyper still rejects truncated heads, `Content-Length`, and
/// chunked bodies).
struct CloseOnUnexpectedEof<S>(S, http::Version);

impl<S: AsyncRead + Unpin> AsyncRead for CloseOnUnexpectedEof<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        match Pin::new(&mut self.0).poll_read(cx, buf) {
            Poll::Ready(Err(error))
                if self.1 == http::Version::HTTP_11
                    && error.kind() == io::ErrorKind::UnexpectedEof =>
            {
                Poll::Ready(Ok(()))
            }
            other => other,
        }
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for CloseOnUnexpectedEof<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.0).poll_write(cx, buf)
    }

    fn poll_flush(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_flush(cx)
    }

    fn poll_shutdown(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_shutdown(cx)
    }
}

fn invalid(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why.to_owned())
}

fn hyper_error(error: hyper::Error) -> io::Error {
    if error.is_incomplete_message()
        || error.is_parse()
        || error.is_parse_status()
    {
        return io::Error::new(io::ErrorKind::InvalidData, error);
    }
    if let Some(io_err) =
        error.source().and_then(|s| s.downcast_ref::<io::Error>())
    {
        return io::Error::new(io_err.kind(), error);
    }
    io::Error::new(io::ErrorKind::InvalidData, error)
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]
mod tests {
    use std::{sync::Mutex, task::Waker};

    use super::*;

    #[test]
    fn a_limited_json_request_matches_the_original_wire_body_at_the_boundary() {
        let url = Url::parse("https://example.test/responses").unwrap();
        let value = serde_json::json!({"prompt":["🎯", "\0".repeat(4000)]});
        let expected = Request::post_json(url.clone(), &value);
        let limit = expected.body.len();
        let error = Request::post_json_limited(url.clone(), &value, limit - 1)
            .unwrap_err();
        assert_eq!(error.io_error_kind(), Some(io::ErrorKind::FileTooLarge));
        let got = Request::post_json_limited(url, &value, limit).unwrap();
        assert_eq!(got.method, expected.method);
        assert_eq!(got.url, expected.url);
        assert_eq!(got.headers, expected.headers);
        assert_eq!(got.body, expected.body);
    }

    #[test]
    fn transport_debug_omits_url_secrets_headers_bodies_and_error_details() {
        use crate::{chatgpt::ApiError, refusal::Refusal};
        let url=Url::parse("https://private:private@host.test:9443/private?token=private#private").unwrap();
        let request =
            Request::post_json(url, &serde_json::json!({"token":"private"}))
                .bearer("private");
        let response=Response {
            status: 429,
            headers:vec![("x-request-id".into(),"private".into())],
            body:br#"{"error":{"code":"rate_limit_exceeded","message":"private"}}"#.to_vec(),
        };
        let api = ApiError::from_response(&response);
        let oauth = crate::chatgpt::OAuthError::from_response(&response);
        assert_eq!(oauth.description.as_deref(), Some("private"));
        let refusal = Refusal::from_api(&api);
        assert!(format!("{request:?}").contains("https://host.test:9443"));
        let raw = format!("{:?}", response.body);
        for text in [
            format!("{request:?}"),
            format!("{response:?}"),
            format!("{api:?}"),
            format!("{oauth:?}"),
            format!("{refusal:?}"),
        ] {
            assert!(
                !text.contains("private") && !text.contains(&raw),
                "leaked raw data"
            );
        }
        assert_eq!(refusal.status, Some(429));
        assert_eq!(refusal.request_id.as_deref(), Some("private"));
        assert_eq!(refusal.body.as_bytes(), response.body);
        assert_eq!(refusal.code.as_deref(), Some("rate_limit_exceeded"));
    }

    #[test]
    fn transport_headers_mark_credentials_sensitive_on_both_http_paths() {
        for pooled in [true, false] {
            for name in [
                "Authorization",
                "DPoP",
                "X-Api-Key",
                "x-goog-api-key",
                "Cookie",
                "Proxy-Authorization",
            ] {
                let request =
                    Request::get(Url::parse("https://host.test/").unwrap())
                        .header(name, "private");
                let built = request.build(Bytes::new(), pooled).unwrap();
                assert_eq!(built.headers()[name], "private");
                assert!(built.headers()[name].is_sensitive(), "{name}");
                assert!(!format!("{:?}", built.headers()).contains("private"));
            }
        }
    }

    /// A stream that hands out its response bytes `step` at a time once
    /// the request has been written, and optionally ends with
    /// `UnexpectedEof` (like a TLS peer closing without `close_notify`).
    struct Trickle {
        data: Vec<u8>,
        at: usize,
        step: usize,
        eof_error: bool,
        written: Arc<Mutex<Vec<u8>>>,
        read_waker: Option<Waker>,
    }

    impl AsyncRead for Trickle {
        fn poll_read(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buf: &mut ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            if self.written.lock().unwrap().is_empty() {
                self.read_waker = Some(cx.waker().clone());
                return Poll::Pending;
            }
            if self.at >= self.data.len() {
                if self.eof_error {
                    return Poll::Ready(Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "peer closed without close_notify",
                    )));
                }
                return Poll::Ready(Ok(()));
            }
            let take = self
                .step
                .min(self.data.len() - self.at)
                .min(buf.remaining());
            buf.put_slice(&self.data[self.at..self.at + take]);
            self.at += take;
            Poll::Ready(Ok(()))
        }
    }

    impl AsyncWrite for Trickle {
        fn poll_write(
            mut self: Pin<&mut Self>,
            _: &mut Context<'_>,
            buf: &[u8],
        ) -> Poll<io::Result<usize>> {
            self.written.lock().unwrap().extend_from_slice(buf);
            if let Some(waker) = self.read_waker.take() {
                waker.wake();
            }
            Poll::Ready(Ok(buf.len()))
        }

        fn poll_flush(
            self: Pin<&mut Self>,
            _: &mut Context<'_>,
        ) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }

        fn poll_shutdown(
            self: Pin<&mut Self>,
            _: &mut Context<'_>,
        ) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    struct TrickleDialer {
        data: Vec<u8>,
        step: usize,
        eof_error: bool,
        written: Arc<Mutex<Vec<u8>>>,
    }

    impl TrickleDialer {
        fn new(data: Vec<u8>, step: usize) -> Self {
            Self {
                data,
                step,
                eof_error: false,
                written: Arc::new(Mutex::new(Vec::new())),
            }
        }
    }

    impl Dialer for TrickleDialer {
        type Stream = Trickle;

        async fn dial(&self, _url: &Url) -> io::Result<Self::Stream> {
            Ok(Trickle {
                data: self.data.clone(),
                at: 0,
                step: self.step,
                eof_error: self.eof_error,
                written: Arc::clone(&self.written),
                read_waker: None,
            })
        }
    }

    async fn stream_all(raw: &[u8], step: usize) -> io::Result<Vec<u8>> {
        let dialer = TrickleDialer::new(raw.to_vec(), step);
        let url = Url::parse("https://example.test/").unwrap();
        let response = send(&dialer, &Request::get(url)).await?;
        Ok(response.body)
    }

    /// A response as a server frames its body: by length, in chunks of
    /// the given sizes (some with an extension), or until the close.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Frame {
        Length,
        Chunked,
        UntilClose,
    }

    hegel::pretty_print_as_debug!(Frame);

    /// `(framing, raw response, body)`.
    #[hegel::composite]
    fn response(tc: &hegel::TestCase) -> (Frame, Vec<u8>, Vec<u8>) {
        use hegel::generators as gs;
        let body: Vec<u8> =
            tc.draw(gs::vecs(gs::integers::<u8>()).max_size(60));
        let frame = tc.draw(gs::sampled_from(vec![
            Frame::Length,
            Frame::Chunked,
            Frame::UntilClose,
        ]));
        let mut raw = b"HTTP/1.1 200 OK\r\nX-Request-Id: req_1\r\n".to_vec();
        match frame {
            Frame::Length => {
                raw.extend(
                    format!("Content-Length: {}\r\n\r\n", body.len()).bytes(),
                );
                raw.extend(&body);
            }
            Frame::Chunked => {
                raw.extend(b"Transfer-Encoding: chunked\r\n\r\n");
                let mut rest = body.as_slice();
                while !rest.is_empty() {
                    let take = tc.draw(
                        gs::integers::<usize>()
                            .min_value(1)
                            .max_value(rest.len()),
                    );
                    let extension =
                        if tc.draw(gs::booleans()) { ";x=y" } else { "" };
                    raw.extend(format!("{:x}{extension}\r\n", take).bytes());
                    raw.extend(&rest[..take]);
                    raw.extend(b"\r\n");
                    rest = &rest[take..];
                }
                raw.extend(b"0\r\n\r\n");
            }
            Frame::UntilClose => {
                raw.extend(b"\r\n");
                raw.extend(&body);
            }
        }
        (frame, raw, body)
    }

    fn run<T>(future: impl std::future::Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
            .block_on(future)
    }

    /// However the bytes arrive, one at a time or a few, the stream
    /// yields the expected body.
    #[hegel::test(test_cases = 200)]
    fn streaming_matches_the_whole_parse_at_any_read_size(tc: hegel::TestCase) {
        use hegel::generators as gs;
        let (_, raw, body) = tc.draw(response());
        let step =
            tc.draw(gs::integers::<usize>().min_value(1).max_value(raw.len()));
        assert_eq!(run(stream_all(&raw, step)).unwrap(), body);
    }

    /// A response cut short is an error, not a shorter body: anywhere
    /// inside a head, a length-framed body or a chunked one. (A body
    /// that ends when the connection does cannot be told from a whole
    /// one, so it is left out.)
    #[hegel::test(test_cases = 300)]
    fn a_cut_response_is_an_error(tc: hegel::TestCase) {
        use hegel::generators as gs;
        let (frame, raw, body) = tc.draw(response());
        tc.assume(frame != Frame::UntilClose);
        // A cut inside the final `0\r\n\r\n` of a chunked body may leave
        // a body that is already whole; every other cut loses data.
        let tail = if frame == Frame::Chunked { 5 } else { 0 };
        let keep =
            tc.draw(gs::integers::<usize>().max_value(raw.len() - tail - 1));
        let step =
            tc.draw(gs::integers::<usize>().min_value(1).max_value(raw.len()));
        match run(stream_all(&raw[..keep], step)) {
            Err(_) => {}
            Ok(got) => panic!(
                "{keep} of {} bytes gave {got:?}, not an error (body {body:?})",
                raw.len()
            ),
        }
    }

    /// A TLS peer that closes without `close_notify` (`UnexpectedEof`)
    /// still finishes an EOF-delimited response cleanly, while a
    /// truncated `Content-Length` response remains an error.
    #[test]
    fn unexpected_eof_ends_until_close_but_rejects_truncated_length() {
        let url = Url::parse("https://example.test/").unwrap();
        let until_close = TrickleDialer {
            data: b"HTTP/1.1 200 OK\r\n\r\nhello".to_vec(),
            step: 4,
            eof_error: true,
            written: Arc::new(Mutex::new(Vec::new())),
        };
        let resp = run(send(&until_close, &Request::get(url.clone()))).unwrap();
        assert_eq!(resp.body, b"hello");

        let truncated = TrickleDialer {
            data: b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nhello"
                .to_vec(),
            step: 4,
            eof_error: true,
            written: Arc::new(Mutex::new(Vec::new())),
        };
        let err = run(send(&truncated, &Request::get(url)))
            .expect_err("truncated Content-Length must fail");
        assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof);
    }

    /// The property's shrunk case, a lone CR in a value, and a bearer
    /// token that would add a header of its own: both are refused.
    #[test]
    fn a_header_with_a_line_break_is_refused() {
        let url = Url::parse("https://auth.openai.com/oauth/token").unwrap();
        let lone = Request::get(url.clone()).header("A", "\r");
        let err = lone.to_hyper().expect_err("lone CR must be refused");
        assert!(
            err.to_string().contains("line break")
                || err.to_string().contains("header"),
            "unexpected error: {err}"
        );
        let injected = Request::get(url).bearer("tok\r\nX-Evil: 1");
        let err = injected
            .to_hyper()
            .expect_err("CRLF injection must be refused");
        assert!(
            err.to_string().contains("line break")
                || err.to_string().contains("header"),
            "unexpected error: {err}"
        );
    }

    /// A header as a caller might pass it: a name and a value, either of
    /// which may hold a CR or an LF, as a stored token read back wrong
    /// would.
    #[hegel::composite]
    fn header_pair(tc: &hegel::TestCase) -> (String, String) {
        use hegel::generators as gs;
        let text = |tc: &hegel::TestCase| {
            tc.draw(hegel::one_of!(
                gs::from_regex("[A-Za-z0-9_.-]{1,12}").fullmatch(true),
                gs::from_regex("[A-Za-z0-9 ]{0,6}(\r|\n|\r\n)[A-Za-z: ]{0,8}")
                    .fullmatch(true),
            ))
        };
        let name = text(tc);
        let value = text(tc);
        (name, value)
    }

    /// A request head serializes the request line, `Host`, `User-Agent`,
    /// every given header, `Content-Length` when there is a body or the
    /// method is not GET, and `Connection: close`. Any header containing
    /// CR or LF in its name or value, a reserved framing header or a
    /// duplicate Authorization is refused before dialing.
    #[hegel::test(test_cases = 300)]
    fn a_request_head_has_exactly_the_lines_it_was_given(tc: hegel::TestCase) {
        use hegel::generators as gs;
        let headers = tc.draw(gs::vecs(header_pair()).max_size(4));
        let post = tc.draw(gs::booleans());
        let url = Url::parse("https://auth.openai.com/oauth/token").unwrap();
        let mut request = if post {
            Request::post_form(url, &[("a", "b")])
        } else {
            Request::get(url)
        };
        let given = request.headers.clone();
        for (name, value) in &headers {
            request = request.header(name, value);
        }
        let breaks = |text: &String| text.contains('\r') || text.contains('\n');
        let reserved =
            ["host", "connection", "transfer-encoding", "content-length"];
        let auths = headers
            .iter()
            .filter(|(name, _)| name.eq_ignore_ascii_case("authorization"))
            .count();
        let broken = auths > 1
            || headers.iter().any(|(name, value)| {
                breaks(name)
                    || breaks(value)
                    || reserved.iter().any(|h| name.eq_ignore_ascii_case(h))
            });
        let built = request.to_hyper();
        if broken {
            assert!(built.is_err(), "{built:?}");
            return;
        }
        assert!(built.is_ok(), "{built:?}");

        let dialer = TrickleDialer::new(
            b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n".to_vec(),
            64,
        );
        run(send(&dialer, &request)).unwrap();
        let wire = String::from_utf8(dialer.written.lock().unwrap().clone())
            .expect("valid UTF-8 request");
        let (head, body) = wire.split_once("\r\n\r\n").expect("head separator");
        assert_eq!(body.as_bytes(), request.body.as_slice());

        let mut lines = head.split("\r\n");
        let expected_line = if post {
            "POST /oauth/token HTTP/1.1"
        } else {
            "GET /oauth/token HTTP/1.1"
        };
        assert_eq!(lines.next(), Some(expected_line));

        let mut actual_headers: Vec<(String, String)> = lines
            .map(|line| {
                let (k, v) = line.split_once(": ").expect("header line");
                (k.to_ascii_lowercase(), v.to_owned())
            })
            .collect();
        actual_headers.sort();

        let mut expected_headers: Vec<(String, String)> = vec![
            ("host".to_owned(), "auth.openai.com".to_owned()),
            ("user-agent".to_owned(), user_agent()),
            ("connection".to_owned(), "close".to_owned()),
        ];
        for (name, value) in given.iter().chain(&headers) {
            expected_headers.push((name.to_ascii_lowercase(), value.clone()));
        }
        if post {
            expected_headers.push((
                "content-length".to_owned(),
                request.body.len().to_string(),
            ));
        }
        expected_headers.sort();
        assert_eq!(actual_headers, expected_headers);
    }
}

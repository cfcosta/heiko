//! A real loopback TLS peer. Trust only the ephemeral test certificate.
//! Count successful handshakes and validate what the server received.

use std::{
    convert::Infallible,
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

use bytes::Bytes;
use heiko_ai::http::Dialer;
use http::{Request, Response, Version};
use http_body_util::{BodyExt, Full};
use hyper::{body::Incoming, server::conn, service::service_fn};
use hyper_util::rt::{TokioExecutor, TokioIo};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::oneshot,
    task::{JoinHandle, JoinSet},
};
use tokio_rustls::{
    TlsAcceptor,
    TlsConnector,
    client::TlsStream,
    rustls::{
        ClientConfig,
        RootCertStore,
        ServerConfig,
        crypto::ring,
        pki_types::{PrivatePkcs8KeyDer, ServerName},
    },
};
use url::Url;

#[derive(Clone)]
pub struct LocalTls {
    plain: Arc<ClientConfig>,
    negotiate: Arc<ClientConfig>,
}

impl LocalTls {
    async fn connect(
        url: &Url,
        config: Arc<ClientConfig>,
    ) -> io::Result<TlsStream<TcpStream>> {
        let tcp =
            TcpStream::connect(("127.0.0.1", url.port().unwrap())).await?;
        tcp.set_nodelay(true)?;
        let server = ServerName::try_from("127.0.0.1").unwrap();
        TlsConnector::from(config).connect(server, tcp).await
    }
}

impl Dialer for LocalTls {
    type Stream = TlsStream<TcpStream>;

    async fn dial(&self, url: &Url) -> io::Result<Self::Stream> {
        Self::connect(url, self.plain.clone()).await
    }

    async fn dial_with_alpn(
        &self,
        url: &Url,
    ) -> io::Result<(Self::Stream, Version)> {
        let tls = Self::connect(url, self.negotiate.clone()).await?;
        let version = match tls.get_ref().1.alpn_protocol() {
            Some(b"h2") => Version::HTTP_2,
            Some(b"http/1.1") | None => Version::HTTP_11,
            other => panic!("unexpected ALPN {other:?}"),
        };
        Ok((tls, version))
    }
}

#[derive(Default)]
struct Stats {
    connections: AtomicUsize,
    h2: AtomicUsize,
    requests: AtomicUsize,
    invalid: AtomicUsize,
    used: AtomicUsize,
    active: AtomicUsize,
}

struct Serving(Arc<Stats>);

impl Drop for Serving {
    fn drop(&mut self) {
        self.0.active.fetch_sub(1, Ordering::Relaxed);
    }
}

pub struct Peer {
    pub url: Url,
    pub tls: LocalTls,
    stats: Arc<Stats>,
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl Peer {
    /// Finish after sampling. Runtime teardown can otherwise cancel the
    /// listener's children and hide a panic in the detached listener.
    pub async fn shutdown(self) {
        drop(self.stop);
        self.task.await.expect("TLS listener");
        assert_eq!(self.stats.active.load(Ordering::Relaxed), 0);
        assert_eq!(self.stats.invalid.load(Ordering::Relaxed), 0);
    }

    /// Returns (TLS connections, HTTP/2 connections, requests).
    pub fn counts(&self) -> (usize, usize, usize) {
        assert_eq!(self.stats.invalid.load(Ordering::Relaxed), 0);
        (
            self.stats.connections.load(Ordering::Relaxed),
            self.stats.h2.load(Ordering::Relaxed),
            self.stats.requests.load(Ordering::Relaxed),
        )
    }

    /// Connections that received a request, including closed connections.
    pub fn used(&self) -> usize {
        self.stats.used.load(Ordering::Relaxed)
    }

    /// Server tasks still serving an established TLS connection.
    pub fn active(&self) -> usize {
        self.stats.active.load(Ordering::Relaxed)
    }

    pub async fn start(
        allow_h2: bool,
        streams: u32,
        expected: Bytes,
        response: Bytes,
    ) -> Self {
        let key = rcgen::KeyPair::generate().unwrap();
        let cert = rcgen::CertificateParams::new(vec!["127.0.0.1".into()])
            .unwrap()
            .self_signed(&key)
            .unwrap()
            .der()
            .clone();
        let provider = Arc::new(ring::default_provider());
        let mut server = ServerConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![cert.clone()],
                PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
            )
            .unwrap();
        let mut roots = RootCertStore::empty();
        roots.add(cert).unwrap();
        let mut config = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let plain = Arc::new(config.clone());
        config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
        server.alpn_protocols = if allow_h2 {
            config.alpn_protocols.clone()
        } else {
            vec![b"http/1.1".to_vec()]
        };
        let tls = LocalTls {
            plain,
            negotiate: Arc::new(config),
        };
        let acceptor = TlsAcceptor::from(Arc::new(server));
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let url = Url::parse(&format!(
            "https://{}/responses",
            listener.local_addr().unwrap()
        ))
        .unwrap();
        let stats = Arc::new(Stats::default());
        let counters = stats.clone();
        let (stop, mut stopped) = oneshot::channel();
        let task = tokio::spawn(async move {
            let mut tasks = JoinSet::new();
            loop {
                let (tcp, _) = tokio::select! {
                    biased;
                    _ = &mut stopped => break,
                    result = listener.accept() => result.unwrap(),
                };
                tcp.set_nodelay(true).unwrap();
                let (counts, acceptor) = (counters.clone(), acceptor.clone());
                let (expected, response) = (expected.clone(), response.clone());
                while let Some(result) = tasks.try_join_next() {
                    result.unwrap();
                }
                tasks.spawn(async move {
                    let Ok(tls) = acceptor.accept(tcp).await else {
                        return;
                    };
                    let h2 = tls.get_ref().1.alpn_protocol() == Some(b"h2");
                    counts.connections.fetch_add(1, Ordering::Relaxed);
                    counts.active.fetch_add(1, Ordering::Relaxed);
                    let _serving = Serving(counts.clone());
                    if h2 {
                        counts.h2.fetch_add(1, Ordering::Relaxed);
                    }
                    let fresh = AtomicBool::new(true);
                    let service = service_fn(move |req: Request<Incoming>| {
                        if fresh.swap(false, Ordering::Relaxed) {
                            counts.used.fetch_add(1, Ordering::Relaxed);
                        }
                        let (counts, expected, response) = (
                            counts.clone(),
                            expected.clone(),
                            response.clone(),
                        );
                        async move {
                            let (head, body) = req.into_parts();
                            let good = (head.version == Version::HTTP_2) == h2
                                && (!h2
                                    || !head.headers.contains_key(
                                        http::header::CONNECTION,
                                    ))
                                && head.method == http::Method::POST
                                && body
                                    .collect()
                                    .await
                                    .is_ok_and(|v| v.to_bytes() == expected);
                            if !good {
                                counts.invalid.fetch_add(1, Ordering::Relaxed);
                            }
                            counts.requests.fetch_add(1, Ordering::Relaxed);
                            let bytes = if head.uri.path() == "/large" {
                                Bytes::from(vec![1; 2 * 1024 * 1024])
                            } else {
                                response
                            };
                            Ok::<_, Infallible>(
                                Response::builder()
                                    .header("content-type", "text/event-stream")
                                    .body(Full::new(bytes))
                                    .unwrap(),
                            )
                        }
                    });
                    if h2 {
                        let _ = conn::http2::Builder::new(TokioExecutor::new())
                            .max_concurrent_streams(streams)
                            .serve_connection(TokioIo::new(tls), service)
                            .await;
                    } else {
                        let _ = conn::http1::Builder::new()
                            .serve_connection(TokioIo::new(tls), service)
                            .await;
                    }
                });
            }
            tasks.abort_all();
            while let Some(result) = tasks.join_next().await {
                if let Err(error) = result {
                    assert!(error.is_cancelled(), "TLS handler: {error}");
                }
            }
        });
        Self {
            stop,
            url,
            tls,
            stats,
            task,
        }
    }
}

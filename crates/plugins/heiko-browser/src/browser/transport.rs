//! The socket task owns the connection and the managed Chromium process.

use anyhow::{Context, Result, anyhow};
use async_trait::async_trait;
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::{
    sync::{Mutex, mpsc, oneshot},
    task::JoinHandle,
};
use tokio_tungstenite::tungstenite::Message;

use crate::{
    backend::{CdpClient, TargetInfo},
    browser::launch::LaunchedBrowser,
    cdp::machine::{Command, Connection},
};

pub struct WsCdpClient {
    tx: mpsc::UnboundedSender<Command>,
    driver: Mutex<Option<JoinHandle<Result<()>>>>,
}

impl WsCdpClient {
    pub async fn launch(binary: Option<&str>) -> Result<Self> {
        let browser = LaunchedBrowser::spawn(binary).await?;
        let url = browser.ws_url().clone();
        Self::connect(url.as_str(), browser.close()).await
    }

    async fn connect(
        url: &str,
        shutdown: impl Future<Output = Result<()>> + Send + 'static,
    ) -> Result<Self> {
        let (mut socket, _) = match tokio_tungstenite::connect_async(url).await
        {
            Ok(pair) => pair,
            Err(err) => {
                let _ = shutdown.await;
                return Err(err).context("connecting to Chromium");
            }
        };
        let (tx, mut rx) = mpsc::unbounded_channel();
        let driver = tokio::spawn(async move {
            let drive = async {
                let mut connection = Connection::default();
                loop {
                    tokio::select! {
                        command = rx.recv() => {
                            let request = match command {
                                Some(Command::Call { method, params, session, reply }) =>
                                    connection.call(method, params, session, reply),
                                Some(Command::Attach { target, reply }) => {
                                    let Some(request) = connection.attach(target, reply) else { continue };
                                    request
                                }
                                Some(Command::Close) | None => {
                                    let _ = socket.close(None).await;
                                    return Ok::<(), anyhow::Error>(());
                                }
                            };
                            socket.send(Message::Text(serde_json::to_string(&request)?.into())).await?;
                        }
                        frame = socket.next() => match frame.transpose()? {
                            Some(Message::Text(text)) => connection.receive(serde_json::from_str(&text)?)?,
                            Some(Message::Ping(_)) => socket.flush().await?,
                            Some(Message::Close(_)) | None => return Ok(()),
                            _ => {}
                        }
                    }
                }
            }.await;
            drop(rx);
            let closed = shutdown.await;
            drive.and(closed)
        });
        Ok(Self {
            tx,
            driver: Mutex::new(Some(driver)),
        })
    }

    async fn request<T>(
        &self,
        build: impl FnOnce(oneshot::Sender<Result<T>>) -> Command,
    ) -> Result<T> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(build(tx))
            .map_err(|_| anyhow!("browser is closed"))?;
        rx.await.context("browser closed before replying")?
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Targets {
    target_infos: Vec<Target>,
}

#[derive(Deserialize)]
#[serde(tag = "type")]
enum Target {
    #[serde(rename = "page")]
    Page {
        #[serde(rename = "targetId")]
        id: String,
        title: String,
        url: String,
    },
    #[serde(other)]
    Other,
}

#[async_trait]
impl CdpClient for WsCdpClient {
    async fn send(
        &self,
        session_id: Option<&str>,
        method: &str,
        params: Value,
    ) -> Result<Value> {
        self.request(|reply| Command::Call {
            method: method.into(),
            params,
            session: session_id.map(str::to_owned),
            reply,
        })
        .await
    }

    async fn list_targets(&self) -> Result<Vec<TargetInfo>> {
        let result = self.send(None, "Target.getTargets", json!({})).await?;
        let targets: Targets =
            serde_json::from_value(result).context("reading browser tabs")?;
        Ok(targets
            .target_infos
            .into_iter()
            .filter_map(|item| match item {
                Target::Page { id, title, url } => {
                    Some(TargetInfo { id, title, url })
                }
                Target::Other => None,
            })
            .collect())
    }

    async fn attach_target(&self, target_id: &str) -> Result<String> {
        self.request(|reply| Command::Attach {
            target: target_id.into(),
            reply,
        })
        .await
    }

    async fn close(&self) -> Result<()> {
        let mut driver = self.driver.lock().await;
        if let Some(handle) = driver.as_mut() {
            let _ = self.tx.send(Command::Close);
            let result = handle.await;
            driver.take();
            result??;
        }
        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::disallowed_methods)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use tokio::net::TcpListener;

    use super::*;

    /// Spawns a loopback fake CDP WebSocket server.
    ///
    /// Returns `(ws_url, attach_count, detach_tx, server_handle)`.
    /// Sending a `(session_id, target_id)` on `detach_tx` pushes a
    /// `Target.detachedFromTarget` event to the connected client.
    async fn spawn_fake_cdp_server() -> (
        String,
        Arc<AtomicUsize>,
        mpsc::UnboundedSender<(String, String, oneshot::Sender<()>)>,
        JoinHandle<()>,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind loopback listener");
        let addr = listener.local_addr().expect("local addr");
        let ws_url = format!("ws://{addr}/devtools/browser/fake");
        let attach_count = Arc::new(AtomicUsize::new(0));
        let attach_count_server = Arc::clone(&attach_count);
        let (detach_tx, mut detach_rx) =
            mpsc::unbounded_channel::<(String, String, oneshot::Sender<()>)>();

        let handle = tokio::spawn(async move {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            let Ok(ws) = tokio_tungstenite::accept_async(stream).await else {
                return;
            };
            let (mut sink, mut source) = ws.split();

            loop {
                tokio::select! {
                    maybe_detach = detach_rx.recv() => {
                        if let Some((session_id, target_id, ack)) = maybe_detach {
                            let event = json!({
                                "method": "Target.detachedFromTarget",
                                "params": {
                                    "sessionId": session_id,
                                    "targetId": target_id,
                                }
                            });
                            let _ = sink.send(Message::Text(event.to_string().into())).await;
                            let _ = ack.send(());
                        }
                    }
                    maybe_msg = source.next() => {
                        let Some(Ok(msg)) = maybe_msg else {
                            break;
                        };
                        match msg {
                            Message::Text(text) => {
                                let req: Value = serde_json::from_str(&text).expect("valid json");
                                let id = req["id"].as_u64().expect("request id");
                                let method = req["method"].as_str().expect("method");
                                let session_id = req.get("sessionId").and_then(Value::as_str);

                                let resp = match method {
                                    "Browser.getVersion" => json!({
                                        "id": id,
                                        "result": {
                                            "product": "FakeChrome/1.0",
                                            "echoSession": session_id,
                                        }
                                    }),
                                    "Runtime.failMe" => json!({
                                        "id": id,
                                        "error": {
                                            "code": -32000,
                                            "message": "boom",
                                        }
                                    }),
                                    "Target.getTargets" => json!({
                                        "id": id,
                                        "result": {
                                            "targetInfos": [
                                                {
                                                    "targetId": "page-1",
                                                    "type": "page",
                                                    "title": "Example",
                                                    "url": "https://example.com"
                                                },
                                                {
                                                    "targetId": "worker-1",
                                                    "type": "service_worker",
                                                    "title": "SW",
                                                    "url": "https://example.com/sw.js"
                                                },
                                                {
                                                    "targetId": "page-2",
                                                    "type": "page",
                                                    "title": "Blank",
                                                    "url": "about:blank"
                                                }
                                            ]
                                        }
                                    }),
                                    "Target.attachToTarget" => {
                                        assert_eq!(req["params"]["flatten"], json!(true));
                                        let target_id = req["params"]["targetId"].as_str().unwrap();
                                        let n = attach_count_server.fetch_add(1, Ordering::SeqCst) + 1;
                                        json!({
                                            "id": id,
                                            "result": {
                                                "sessionId": format!("sess-{target_id}-{n}")
                                            }
                                        })
                                    }
                                    other => json!({
                                        "id": id,
                                        "error": {
                                            "code": -32601,
                                            "message": format!("unknown method: {other}")
                                        }
                                    }),
                                };

                                if sink.send(Message::Text(resp.to_string().into())).await.is_err() {
                                    break;
                                }
                            }
                            Message::Close(_) => {
                                let _ = sink.send(Message::Close(None)).await;
                                break;
                            }
                            _ => {}
                        }
                    }
                }
            }
        });

        (ws_url, attach_count, detach_tx, handle)
    }

    #[tokio::test]
    async fn ws_cdp_client_send_list_attach_evict_and_close() {
        let (ws_url, attach_count, detach_tx, server_handle) =
            spawn_fake_cdp_server().await;
        let client = WsCdpClient::connect(&ws_url, async { Ok(()) })
            .await
            .expect("connect to fake cdp server");

        // 1. Basic send without sessionId and with flat sessionId
        let version = client
            .send(None, "Browser.getVersion", json!({}))
            .await
            .expect("Browser.getVersion");
        assert_eq!(version["product"], json!("FakeChrome/1.0"));
        assert!(version["echoSession"].is_null());

        let scoped = client
            .send(Some("sid-42"), "Browser.getVersion", json!({}))
            .await
            .expect("scoped send");
        assert_eq!(scoped["echoSession"], json!("sid-42"));

        // 2. Error propagation
        let err = client
            .send(None, "Runtime.failMe", json!({}))
            .await
            .expect_err("should surface CDP error");
        assert!(err.to_string().contains("-32000"));
        assert!(err.to_string().contains("boom"));

        // 3. list_targets filters to type == "page"
        let targets = client.list_targets().await.expect("list_targets");
        assert_eq!(
            targets,
            vec![
                TargetInfo {
                    id: "page-1".to_string(),
                    title: "Example".to_string(),
                    url: "https://example.com".to_string(),
                },
                TargetInfo {
                    id: "page-2".to_string(),
                    title: "Blank".to_string(),
                    url: "about:blank".to_string(),
                },
            ]
        );

        // 4. attach_target caches existing session
        let (a, b) = tokio::join!(
            client.attach_target("page-1"),
            client.attach_target("page-1")
        );
        let s1 = a.expect("first attach");
        let s2 = b.expect("concurrent attach");
        assert_eq!(client.attach_target("page-1").await.unwrap(), s1);
        assert_eq!(s1, "sess-page-1-1");
        assert_eq!(s2, s1);
        assert_eq!(attach_count.load(Ordering::SeqCst), 1);

        // 5. Target.detachedFromTarget evicts cached session
        let (ack_tx, ack_rx) = oneshot::channel();
        detach_tx
            .send((s1.clone(), "page-1".to_string(), ack_tx))
            .expect("send detach event");
        ack_rx.await.expect("server sent detach event");

        // Perform a round-trip so the driver processes the detach frame (FIFO on the WS stream)
        // before re-attaching.
        let _ = client
            .send(None, "Browser.getVersion", json!({}))
            .await
            .expect("round-trip barrier");

        let s3 = client
            .attach_target("page-1")
            .await
            .expect("re-attach after detach");
        assert_eq!(s3, "sess-page-1-2");
        assert_eq!(attach_count.load(Ordering::SeqCst), 2);

        // 6. close shuts down cleanly and is idempotent
        client.close().await.expect("first close");
        client.close().await.expect("second close is idempotent");

        let post_close_err = client
            .send(None, "Browser.getVersion", json!({}))
            .await
            .expect_err("send after close should fail");
        assert!(
            post_close_err.to_string().contains("closed"),
            "unexpected post-close error: {post_close_err:#}"
        );

        server_handle.await.expect("server exited cleanly");
    }
}

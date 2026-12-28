//! WebSocket-backed [`CdpClient`] implementation over `tokio-tungstenite`.

use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use anyhow::{Context, anyhow};
use async_trait::async_trait;
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tokio::{
    sync::{Mutex, mpsc, oneshot},
    task::JoinHandle,
};
use tokio_tungstenite::tungstenite::Message;
use url::Url;

use crate::{
    backend::{CdpClient, TargetInfo},
    browser::launch::{LaunchConfig, LaunchedBrowser, fetch_ws_url_from_port},
};

enum DriverCommand {
    Request {
        id: u64,
        payload: String,
        reply: oneshot::Sender<anyhow::Result<Value>>,
    },
    Close,
}

/// CDP WebSocket client implementing [`CdpClient`].
pub struct WsCdpClient {
    cmd_tx: mpsc::UnboundedSender<DriverCommand>,
    next_id: AtomicU64,
    sessions: Arc<Mutex<HashMap<String, String>>>,
    driver_handle: Mutex<Option<JoinHandle<()>>>,
    child: Mutex<Option<LaunchedBrowser>>,
    port: Option<u16>,
}

impl WsCdpClient {
    /// Connects to a CDP WebSocket debugger URL and optionally takes ownership
    /// of a spawned [`LaunchedBrowser`] process to tear down on [`CdpClient::close`].
    pub async fn connect(
        ws_url: &str,
        child: Option<LaunchedBrowser>,
    ) -> anyhow::Result<Self> {
        let port = child
            .as_ref()
            .map(LaunchedBrowser::port)
            .or_else(|| Url::parse(ws_url).ok().and_then(|u| u.port()));

        let (ws_stream, _response) =
            match tokio_tungstenite::connect_async(ws_url).await {
                Ok(pair) => pair,
                Err(err) => {
                    if let Some(mut browser) = child {
                        let _ = browser.close().await;
                    }
                    return Err(err).with_context(|| {
                        format!("connecting to CDP WebSocket at {ws_url}")
                    });
                }
            };

        let (mut ws_sink, mut ws_source) = ws_stream.split();
        let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<DriverCommand>();
        let sessions: Arc<Mutex<HashMap<String, String>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let sessions_for_driver = Arc::clone(&sessions);

        let driver_handle = tokio::spawn(async move {
            let mut pending: HashMap<
                u64,
                oneshot::Sender<anyhow::Result<Value>>,
            > = HashMap::new();

            loop {
                tokio::select! {
                    maybe_cmd = cmd_rx.recv() => {
                        match maybe_cmd {
                            Some(DriverCommand::Request { id, payload, reply }) => {
                                pending.insert(id, reply);
                                if let Err(err) = ws_sink.send(Message::Text(payload.into())).await {
                                    if let Some(tx) = pending.remove(&id) {
                                        let _ = tx.send(Err(anyhow!("CDP WebSocket send failed: {err}")));
                                    }
                                    fail_all_pending(&mut pending, &format!("CDP WebSocket write error: {err}"));
                                    break;
                                }
                            }
                            Some(DriverCommand::Close) | None => {
                                let _ = ws_sink.send(Message::Close(None)).await;
                                let _ = ws_sink.close().await;
                                fail_all_pending(&mut pending, "CDP connection closed");
                                break;
                            }
                        }
                    }
                    maybe_msg = ws_source.next() => {
                        match maybe_msg {
                            Some(Ok(Message::Text(text))) => {
                                handle_incoming_text(&text, &mut pending, &sessions_for_driver).await;
                            }
                            Some(Ok(Message::Ping(payload))) => {
                                if let Err(err) = ws_sink.send(Message::Pong(payload)).await {
                                    fail_all_pending(&mut pending, &format!("CDP WebSocket pong error: {err}"));
                                    break;
                                }
                            }
                            Some(Ok(Message::Close(_))) => {
                                fail_all_pending(&mut pending, "CDP WebSocket closed by peer");
                                break;
                            }
                            Some(Ok(_)) => {}
                            Some(Err(err)) => {
                                fail_all_pending(&mut pending, &format!("CDP WebSocket read error: {err}"));
                                break;
                            }
                            None => {
                                fail_all_pending(&mut pending, "CDP WebSocket stream ended");
                                break;
                            }
                        }
                    }
                }
            }
        });

        Ok(Self {
            cmd_tx,
            next_id: AtomicU64::new(1),
            sessions,
            driver_handle: Mutex::new(Some(driver_handle)),
            child: Mutex::new(child),
            port,
        })
    }

    /// Connects to an existing Chromium instance on `cfg.debug_port`, or spawns
    /// a managed headless Chromium process when `cfg.debug_port` is `None`.
    pub async fn launch_or_connect(cfg: &LaunchConfig) -> anyhow::Result<Self> {
        if let Some(port) = cfg.debug_port {
            let ws_url = fetch_ws_url_from_port(port).await?;
            return Self::connect(&ws_url, None).await;
        }

        let browser = LaunchedBrowser::spawn(cfg).await?;
        let ws_url = browser.ws_url().to_string();
        Self::connect(&ws_url, Some(browser)).await
    }

    /// Returns the DevTools TCP port if known.
    pub fn port(&self) -> Option<u16> {
        self.port
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct IncomingMessage {
    #[serde(default)]
    id: Option<u64>,
    #[serde(default)]
    result: Option<Value>,
    #[serde(default)]
    error: Option<CdpError>,
    #[serde(default)]
    method: Option<String>,
    #[serde(default)]
    params: Option<Value>,
}

#[derive(Deserialize)]
struct CdpError {
    #[serde(default)]
    code: Option<i64>,
    #[serde(default)]
    message: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DetachedFromTargetParams {
    #[serde(default)]
    session_id: Option<String>,
    #[serde(default)]
    target_id: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CdpRequest<'a> {
    id: u64,
    method: &'a str,
    params: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    session_id: Option<&'a str>,
}

#[derive(Serialize)]
struct EmptyParams {}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GetTargetsResponse {
    target_infos: Vec<RawTargetInfo>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawTargetInfo {
    #[serde(rename = "type", default)]
    target_type: String,
    #[serde(default)]
    target_id: Option<String>,
    #[serde(default)]
    title: String,
    #[serde(default)]
    url: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AttachToTargetParams<'a> {
    target_id: &'a str,
    flatten: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AttachTargetResponse {
    session_id: String,
}

async fn handle_incoming_text(
    text: &str,
    pending: &mut HashMap<u64, oneshot::Sender<anyhow::Result<Value>>>,
    sessions: &Arc<Mutex<HashMap<String, String>>>,
) {
    let Ok(msg) = serde_json::from_str::<IncomingMessage>(text) else {
        return;
    };

    if let Some(id) = msg.id {
        if let Some(reply) = pending.remove(&id) {
            if let Some(err_obj) = msg.error {
                let code = err_obj.code.unwrap_or(-1);
                let message =
                    err_obj.message.as_deref().unwrap_or("unknown CDP error");
                let _ =
                    reply.send(Err(anyhow!("CDP error ({code}): {message}")));
            } else {
                let result =
                    msg.result.unwrap_or_else(|| Value::Object(Map::new()));
                let _ = reply.send(Ok(result));
            }
        }
        return;
    }

    if msg.method.as_deref() == Some("Target.detachedFromTarget")
        && let Some(params) = msg.params.and_then(|p| {
            serde_json::from_value::<DetachedFromTargetParams>(p).ok()
        })
        && (params.session_id.is_some() || params.target_id.is_some())
    {
        let detached_session = params.session_id.as_deref();
        let detached_target = params.target_id.as_deref();
        let mut guard = sessions.lock().await;
        guard.retain(|target_id, session_id| {
            let session_matches = detached_session == Some(session_id.as_str());
            let target_matches = detached_target == Some(target_id.as_str());
            !(session_matches || target_matches)
        });
    }
}

fn fail_all_pending(
    pending: &mut HashMap<u64, oneshot::Sender<anyhow::Result<Value>>>,
    reason: &str,
) {
    for (_, tx) in pending.drain() {
        let _ = tx.send(Err(anyhow!("{reason}")));
    }
}

#[async_trait]
impl CdpClient for WsCdpClient {
    async fn send(
        &self,
        session_id: Option<&str>,
        method: &str,
        params: Value,
    ) -> anyhow::Result<Value> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let req = CdpRequest {
            id,
            method,
            params,
            session_id,
        };

        let payload = serde_json::to_string(&req)
            .context("serializing CDP JSON-RPC request")?;
        let (reply_tx, reply_rx) = oneshot::channel();

        self.cmd_tx
            .send(DriverCommand::Request {
                id,
                payload,
                reply: reply_tx,
            })
            .map_err(|_| anyhow!("CDP WebSocket driver is closed"))?;

        reply_rx.await.map_err(|_| {
            anyhow!("CDP WebSocket driver terminated before replying")
        })?
    }

    async fn list_targets(&self) -> anyhow::Result<Vec<TargetInfo>> {
        let params = serde_json::to_value(EmptyParams {})
            .context("serializing Target.getTargets params")?;
        let result = self.send(None, "Target.getTargets", params).await?;
        let resp: GetTargetsResponse = serde_json::from_value(result)
            .context("Target.getTargets response missing targetInfos array")?;

        let pages = resp
            .target_infos
            .into_iter()
            .filter(|item| item.target_type == "page")
            .filter_map(|item| {
                let id = item.target_id?;
                Some(TargetInfo {
                    id,
                    target_type: item.target_type,
                    title: item.title,
                    url: item.url,
                })
            })
            .collect();

        Ok(pages)
    }

    async fn attach_target(&self, target_id: &str) -> anyhow::Result<String> {
        {
            let guard = self.sessions.lock().await;
            if let Some(existing) = guard.get(target_id) {
                return Ok(existing.clone());
            }
        }

        let params = serde_json::to_value(AttachToTargetParams {
            target_id,
            flatten: true,
        })
        .context("serializing Target.attachToTarget params")?;
        let result = self.send(None, "Target.attachToTarget", params).await?;
        let resp: AttachTargetResponse = serde_json::from_value(result)
            .context("Target.attachToTarget response missing sessionId")?;
        let session_id = resp.session_id;

        let mut guard = self.sessions.lock().await;
        guard.insert(target_id.to_string(), session_id.clone());
        Ok(session_id)
    }

    async fn close(&self) -> anyhow::Result<()> {
        let _ = self.cmd_tx.send(DriverCommand::Close);

        if let Some(handle) = self.driver_handle.lock().await.take() {
            let _ = handle.await;
        }

        self.sessions.lock().await.clear();

        if let Some(mut child) = self.child.lock().await.take() {
            child.close().await?;
        }

        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::disallowed_methods)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use serde_json::json;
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
        let client = WsCdpClient::connect(&ws_url, None)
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
                    target_type: "page".to_string(),
                    title: "Example".to_string(),
                    url: "https://example.com".to_string(),
                },
                TargetInfo {
                    id: "page-2".to_string(),
                    target_type: "page".to_string(),
                    title: "Blank".to_string(),
                    url: "about:blank".to_string(),
                },
            ]
        );

        // 4. attach_target caches existing session
        let s1 = client.attach_target("page-1").await.expect("first attach");
        let s2 = client.attach_target("page-1").await.expect("cached attach");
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

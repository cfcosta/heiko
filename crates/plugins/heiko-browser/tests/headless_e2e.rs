//! End-to-end integration test launching real headless Chromium and driving it
//! from a Luau script via `heiko_luau::run` + `BrowserToolSource`.

#![cfg(feature = "host")]
#![allow(clippy::disallowed_methods)]

use std::{collections::BTreeMap, sync::Arc};

use async_trait::async_trait;
use heiko_agent::{
    plugin::Plugin,
    tool::{ExecutionMode, ToolCtx, ToolSource},
};
use heiko_browser::{
    backend::CdpClient,
    browser::{LaunchConfig, WsCdpClient, find_browser_binary},
    plugin::BrowserPlugin,
};
use heiko_decide::{Answer, DecideUsage, Decider, Response, fake::FakeDecider};
use heiko_luau::{
    CancellationToken,
    Host,
    Item,
    Namespace as LuauNamespace,
    Options,
    Request,
    Source,
    ToolCall,
    ToolEntry,
    ToolReply,
    store::Snapshot,
};
use serde_json::Value;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

struct TestLuauHost {
    source: Arc<dyn ToolSource>,
}

#[async_trait]
impl Host for TestLuauHost {
    fn tools(&self) -> Vec<ToolEntry> {
        let namespaces = self.source.namespaces();
        self.source
            .tools()
            .into_iter()
            .map(|tool| {
                let name = tool.name().to_owned();
                let namespace = namespaces
                    .iter()
                    .find(|ns| ns.tools.iter().any(|t| t == &name))
                    .map(|ns| ns.name.clone());
                ToolEntry {
                    name,
                    description: tool.description().to_owned(),
                    input_schema: tool.parameters().clone(),
                    output_schema: tool.output_schema().cloned(),
                    namespace,
                    sequential: tool.execution_mode()
                        == ExecutionMode::Sequential,
                }
            })
            .collect()
    }

    fn namespaces(&self) -> Vec<LuauNamespace> {
        self.source
            .namespaces()
            .into_iter()
            .map(|ns| LuauNamespace {
                name: ns.name,
                description: Some(ns.description),
                instructions: ns.instructions,
            })
            .collect()
    }

    async fn call_tool(&self, call: ToolCall) -> Result<ToolReply, String> {
        let tool = self
            .source
            .tools()
            .into_iter()
            .find(|t| t.name() == call.name)
            .ok_or_else(|| format!("unknown tool `{}`", call.name))?;
        let has_output_schema = tool.output_schema().is_some();
        let result = tool.call(call.args, ToolCtx::detached()).await;
        heiko_codemode::plugin::script_reply(has_output_schema, result)
    }
}

async fn start_test_http_server() -> (String, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind loopback http server");
    let addr = listener.local_addr().unwrap();
    let html = r#"<!doctype html>
<html>
  <head><title>Heiko Browser E2E</title></head>
  <body>
    <h1>Heiko Headless Demo</h1>
    <button id="inc" onclick="document.getElementById('count').textContent = String(Number(document.getElementById('count').textContent) + 1)">Increment</button>
    <span id="count">0</span>
    <input id="name" type="text" aria-label="Your name" />
  </body>
</html>"#;
    let body = html.as_bytes().to_vec();
    let handle = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let body = body.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 2048];
                let _ = stream.read(&mut buf).await;
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes()).await;
                let _ = stream.write_all(&body).await;
                let _ = stream.shutdown().await;
            });
        }
    });
    (format!("http://{addr}/"), handle)
}

#[tokio::test]
async fn headless_chromium_luau_end_to_end() {
    if find_browser_binary(None).is_err() {
        eprintln!(
            "skipping headless_chromium_luau_end_to_end: no Chromium binary found"
        );
        return;
    }

    let (url, server) = start_test_http_server().await;

    let plugin = BrowserPlugin::from_factory(Box::new(|| {
        Box::pin(async {
            let client =
                WsCdpClient::launch_or_connect(&LaunchConfig::default())
                    .await?;
            Ok(Arc::new(client) as Arc<dyn CdpClient>)
        })
    }));
    let source = plugin.tool_source().expect("BrowserPlugin tool_source");
    let host = Arc::new(TestLuauHost { source });

    let script = format!(
        r##"
local opened = tools.browser_open({{ url = {url:?} }})
assert(opened.target_id and #opened.target_id > 0, "expected target_id")
local tid = opened.target_id

local res = tools.browser_eval({{ target = tid, expression = "document.title" }})
local title = res.value
assert(title == "Heiko Browser E2E", "unexpected title: " .. tostring(title))

local snap = tools.browser_snap({{ target = tid }})
assert(type(snap) == "string" and string.find(snap, "Increment", 1, true), "snap missing Increment: " .. tostring(snap))

tools.browser_click({{ target = tid, selector = "#inc" }})
local count = tools.browser_eval({{ target = tid, expression = "document.getElementById('count').textContent" }})
assert(count.value == "1", "expected count 1, got " .. tostring(count.value))

tools.browser_click({{ target = tid, selector = "#name" }})
tools.browser_type({{ target = tid, text = "heiko" }})
local typed = tools.browser_eval({{ target = tid, expression = "document.getElementById('name').value" }})
assert(typed.value == "heiko", "expected heiko, got " .. tostring(typed.value))

local shot = tools.browser_shot({{ target = tid }})
assert(type(shot.png_base64) == "string" and #shot.png_base64 > 100, "expected non-empty screenshot")
assert(shot.width > 0 and shot.height > 0, "expected non-zero viewport")

tools.browser_close({{ browser = true }})
return {{ title = title, count = count.value, typed = typed.value, shot_len = #shot.png_base64 }}
"##
    );

    let outcome = heiko_luau::run(
        host,
        Request {
            call_id: "e2e-headless-chromium".to_owned(),
            source: Source {
                options: Options::default(),
                code: script,
            },
            store: Snapshot::default(),
            cancel: CancellationToken::new(),
            inputs: Vec::new(),
        },
    )
    .await;

    server.abort();

    assert!(
        outcome.failure.is_none(),
        "Luau headless E2E script failed: {:?}",
        outcome.failure
    );
    let value = outcome
        .items
        .iter()
        .find_map(|item| match item {
            Item::Json(text) | Item::Text(text) => {
                serde_json::from_str::<Value>(text).ok()
            }
            Item::Image(_) => None,
        })
        .expect("script returned JSON summary");

    assert_eq!(value["title"], "Heiko Browser E2E");
    assert_eq!(value["count"], "1");
    assert_eq!(value["typed"], "heiko");
    assert!(value["shot_len"].as_u64().unwrap_or(0) > 100);
}

#[tokio::test]
async fn headless_chromium_luau_ref_ids_and_decider_mode() {
    if find_browser_binary(None).is_err() {
        eprintln!(
            "skipping headless_chromium_luau_ref_ids_and_decider_mode: no Chromium binary found"
        );
        return;
    }

    let (url, server) = start_test_http_server().await;

    // 1. Verify normal mode (no decider) exposes 13 tools and `[ref=eN]` works.
    let normal_plugin = BrowserPlugin::from_factory(Box::new(|| {
        Box::pin(async {
            let client =
                WsCdpClient::launch_or_connect(&LaunchConfig::default())
                    .await?;
            Ok(Arc::new(client) as Arc<dyn CdpClient>)
        })
    }));
    let normal_source = normal_plugin.tool_source().expect("tool_source");
    assert_eq!(normal_source.tools().len(), 13);
    assert!(
        !normal_source
            .tools()
            .iter()
            .any(|t| t.name() == "browser_act")
    );

    let normal_host = Arc::new(TestLuauHost {
        source: normal_source,
    });
    let normal_script = format!(
        r##"
local opened = tools.browser_open({{ url = {url:?} }})
local tid = opened.target_id
local snap = tools.browser_snap({{ target = tid }})
local inc_ref = string.match(snap, "%[ref=(e%d+)%] button \"Increment\"")
assert(inc_ref, "expected [ref=eN] for Increment button in:\n" .. snap)
local name_ref = string.match(snap, "%[ref=(e%d+)%] textbox \"Your name\"")
assert(name_ref, "expected [ref=eN] for Your name textbox in:\n" .. snap)

tools.browser_click({{ target = tid, ref = inc_ref }})
tools.browser_type({{ target = tid, ref = name_ref, text = "ref-mode" }})

local count = tools.browser_eval({{ target = tid, expression = "document.getElementById('count').textContent" }})
local typed = tools.browser_eval({{ target = tid, expression = "document.getElementById('name').value" }})
tools.browser_close({{ browser = true }})
return {{ count = count.value, typed = typed.value }}
"##
    );
    let normal_outcome = heiko_luau::run(
        normal_host,
        Request {
            call_id: "e2e-ref-mode".to_owned(),
            source: Source {
                options: Options::default(),
                code: normal_script,
            },
            store: Snapshot::default(),
            cancel: CancellationToken::new(),
            inputs: Vec::new(),
        },
    )
    .await;
    assert!(
        normal_outcome.failure.is_none(),
        "normal ref-mode script failed: {:?}",
        normal_outcome.failure
    );
    let normal_val = normal_outcome
        .items
        .iter()
        .find_map(|item| match item {
            Item::Json(text) | Item::Text(text) => {
                serde_json::from_str::<Value>(text).ok()
            }
            Item::Image(_) => None,
        })
        .expect("normal JSON summary");
    assert_eq!(normal_val["count"], "1");
    assert_eq!(normal_val["typed"], "ref-mode");

    // 2. Verify decider mode exposes 16 tools and drives real Chromium via
    //    `browser_act` + `browser_verify`.
    let fixed_answers: BTreeMap<String, Answer> = BTreeMap::from([
        ("exists".to_owned(), Answer::Predicate { predicate: 0.97 }),
        (
            "element".to_owned(),
            Answer::Choice {
                // In our test HTML: e1 = heading, e2 = button "Increment", e3 = textbox "Your name"
                choice: "e2".into(),
                probabilities: BTreeMap::from([
                    ("e1".into(), 0.01),
                    ("e2".into(), 0.97),
                    ("e3".into(), 0.02),
                ]),
                confidence: 0.95,
            },
        ),
        ("achieved".to_owned(), Answer::Predicate { predicate: 0.94 }),
        (
            "has_error".to_owned(),
            Answer::Predicate { predicate: 0.02 },
        ),
        ("blocked".to_owned(), Answer::Predicate { predicate: 0.01 }),
    ]);
    let decider: Arc<dyn Decider> = Arc::new(FakeDecider::new(move |_req| {
        Ok(Response {
            model: "fake-decider".to_owned(),
            answers: fixed_answers.clone(),
            usage: DecideUsage::default(),
        })
    }));

    let decide_plugin = BrowserPlugin::from_factory_with_decider(
        Box::new(|| {
            Box::pin(async {
                let client =
                    WsCdpClient::launch_or_connect(&LaunchConfig::default())
                        .await?;
                Ok(Arc::new(client) as Arc<dyn CdpClient>)
            })
        }),
        Some(decider),
    );
    let decide_source = decide_plugin.tool_source().expect("tool_source");
    assert_eq!(decide_source.tools().len(), 16);

    let decide_host = Arc::new(TestLuauHost {
        source: decide_source,
    });
    let decide_script = format!(
        r##"
local opened = tools.browser_open({{ url = {url:?} }})
local tid = opened.target_id
local acted = tools.browser_act({{ target = tid, intent = "click the increment button" }})
assert(acted.status == "acted", "expected acted, got " .. tostring(acted.status))
local count = tools.browser_eval({{ target = tid, expression = "document.getElementById('count').textContent" }})
local verified = tools.browser_verify({{ target = tid, goal = "counter incremented to 1" }})
assert(verified.status == "verified", "expected verified, got " .. tostring(verified.status))
tools.browser_close({{ browser = true }})
return {{ ref = acted.ref, count = count.value, verified = verified.status }}
"##
    );
    let decide_outcome = heiko_luau::run(
        decide_host,
        Request {
            call_id: "e2e-decide-mode".to_owned(),
            source: Source {
                options: Options::default(),
                code: decide_script,
            },
            store: Snapshot::default(),
            cancel: CancellationToken::new(),
            inputs: Vec::new(),
        },
    )
    .await;

    server.abort();

    assert!(
        decide_outcome.failure.is_none(),
        "decide-mode script failed: {:?}",
        decide_outcome.failure
    );
    let decide_val = decide_outcome
        .items
        .iter()
        .find_map(|item| match item {
            Item::Json(text) | Item::Text(text) => {
                serde_json::from_str::<Value>(text).ok()
            }
            Item::Image(_) => None,
        })
        .expect("decide JSON summary");
    assert_eq!(decide_val["ref"], "e2");
    assert_eq!(decide_val["count"], "1");
    assert_eq!(decide_val["verified"], "verified");
}

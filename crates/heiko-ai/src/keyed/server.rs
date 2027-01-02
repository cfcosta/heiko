//! What a model server the person runs, or knows the address of, has to
//! offer (ADR 0098). Ollama and LM Studio say what each model can do; any
//! other server only names its models.

use std::{net::IpAddr, time::Duration};

use futures_util::{StreamExt as _, stream};
use heiko_ai_types::providers::SoldModel;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use url::{Host, Url};

use crate::{
    http::{self, Dialer, Request},
    responses::request::ReasoningEffort,
};

/// Where the two usual ones answer on the computer they run on.
pub const OLLAMA: &str = "http://127.0.0.1:11434";
pub const LM_STUDIO: &str = "http://127.0.0.1:1234";

const MAX_MODELS: usize = 500;
const AT_ONCE: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServerKind {
    Ollama,
    LmStudio,
    Other,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Server {
    pub kind: ServerKind,
    /// Everything before `/chat/completions`.
    pub url: Url,
    /// Only the ones that can call tools, when the server says so.
    pub models: Vec<SoldModel>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ServerTrouble {
    #[error("This is not the address of a server.")]
    Address,
    #[error(
        "Use an https address. Over http, anybody between you and the server \
         can read your key and your work."
    )]
    Exposed,
    #[error("Nothing answered at this address.")]
    Unreachable,
    #[error("The server did not accept this key.")]
    Key,
    #[error("The server answered, but it lists no models.")]
    NoList,
    #[error("No model on this server can use tools, and agents need them.")]
    NoTools,
}

/// The address as the person wrote it: `localhost:8000` will do.
pub fn address(written: &str) -> Result<Url, ServerTrouble> {
    let written = written.trim();
    if written.is_empty() {
        return Err(ServerTrouble::Address);
    }
    let parsed = if written.contains("://") {
        Url::parse(written)
    } else {
        // Only a server nearby is ever without TLS.
        Url::parse(&format!("http://{written}")).map(|mut url| {
            if !nearby(&url) {
                let _ = url.set_scheme("https");
            }
            url
        })
    };
    let mut url = parsed.map_err(|_| ServerTrouble::Address)?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(ServerTrouble::Address);
    }
    if url.scheme() == "http" && !nearby(&url) {
        return Err(ServerTrouble::Exposed);
    }
    url.set_fragment(None);
    // People paste the whole endpoint.
    let path = url.path().trim_end_matches('/');
    let path = path.strip_suffix("/chat/completions").unwrap_or(path);
    let path = path.strip_suffix("/models").unwrap_or(path).to_owned();
    url.set_path(&path);
    Ok(url)
}

/// On this computer, on the same network, or on the person's own VPN.
fn nearby(url: &Url) -> bool {
    let private = |ip: IpAddr| match ip {
        IpAddr::V4(ip) => {
            let [a, b, ..] = ip.octets();
            ip.is_loopback()
                || ip.is_private()
                || ip.is_link_local()
                || (a == 100 && (64..128).contains(&b))
        }
        IpAddr::V6(ip) => {
            ip.is_loopback()
                || ip.is_unique_local()
                || ip.is_unicast_link_local()
        }
    };
    match url.host() {
        Some(Host::Ipv4(ip)) => private(ip.into()),
        Some(Host::Ipv6(ip)) => private(ip.into()),
        Some(Host::Domain(name)) => {
            let name = name.trim_end_matches('.');
            !name.contains('.')
                || [".localhost", ".local", ".lan", ".internal", ".ts.net"]
                    .iter()
                    .any(|end| name.ends_with(end))
        }
        None => false,
    }
}

fn at(url: &Url, path: &str) -> Url {
    let mut url = url.clone();
    let base = url.path().trim_end_matches('/').to_owned();
    url.set_path(&format!("{base}/{path}"));
    url
}

struct Look<'a, D> {
    dialer: &'a D,
    key: Option<&'a str>,
    timeout: Duration,
}

impl<D: Dialer> Look<'_, D> {
    /// The status, and the body when it is JSON. `None`: nobody answered.
    async fn send(&self, request: Request) -> Option<(u16, Value)> {
        let request = match self.key {
            Some(key) => request.bearer(key),
            None => request,
        };
        let sent = http::send(self.dialer, &request);
        let answer = tokio::time::timeout(self.timeout, sent).await;
        let response = answer.ok()?.ok()?;
        let body = serde_json::from_slice(&response.body).unwrap_or_default();
        Some((response.status, body))
    }

    async fn get(&self, url: Url) -> Option<(u16, Value)> {
        self.send(Request::get(url)).await
    }

    async fn ollama(&self, root: &Url, listed: &Value) -> Vec<SoldModel> {
        let names = listed["models"].as_array().into_iter().flatten();
        let names: Vec<String> = names
            .filter_map(|model| model["name"].as_str())
            .take(MAX_MODELS)
            .map(str::to_owned)
            .collect();
        stream::iter(names)
            .map(|name| async move {
                let request = Request::post_json(
                    at(root, "api/show"),
                    &json!({ "model": name }),
                );
                let (_, shown) = self.send(request).await?;
                ollama_model(&name, &shown)
            })
            .buffered(AT_ONCE)
            .filter_map(std::future::ready)
            .collect()
            .await
    }
}

/// `None` for a model that cannot call tools.
fn ollama_model(name: &str, shown: &Value) -> Option<SoldModel> {
    let can = |what: &str| {
        shown["capabilities"]
            .as_array()
            .is_some_and(|all| all.iter().any(|one| one == what))
    };
    if !can("tools") {
        return None;
    }
    let context = shown["model_info"]
        .as_object()
        .into_iter()
        .flatten()
        .find(|(key, _)| key.ends_with(".context_length"))
        .and_then(|(_, value)| value.as_u64());
    let mut model = local(name, context);
    model.images = can("vision");
    if can("thinking") {
        model.reasoning = true;
        model.efforts = vec![
            ReasoningEffort::Low,
            ReasoningEffort::Medium,
            ReasoningEffort::High,
        ];
    }
    Some(model)
}

fn lm_studio_model(row: &Value) -> Option<SoldModel> {
    let kind = row["type"].as_str()?;
    if !matches!(kind, "llm" | "vlm") {
        return None;
    }
    let tools = row["capabilities"]
        .as_array()
        .is_none_or(|all| all.iter().any(|one| one == "tool_use"));
    let context = row["loaded_context_length"]
        .as_u64()
        .or_else(|| row["max_context_length"].as_u64());
    let mut model = local(row["id"].as_str()?, context);
    model.images = kind == "vlm";
    tools.then_some(model)
}

/// A server that only names its models still often says how much they read.
fn listed_model(row: &Value) -> Option<SoldModel> {
    let context = ["context_length", "max_model_len", "context_window"]
        .iter()
        .find_map(|field| row[*field].as_u64());
    let id = row["id"].as_str().filter(|id| !id.trim().is_empty())?;
    let mut model = SoldModel::unknown(id);
    set_context(&mut model, context);
    Some(model)
}

fn local(id: &str, context: Option<u64>) -> SoldModel {
    let mut model = SoldModel::unknown(id);
    set_context(&mut model, context);
    model.schema = true;
    model
}

fn set_context(model: &mut SoldModel, context: Option<u64>) {
    if let Some(context) = context.filter(|tokens| *tokens > 0) {
        model.context = context;
        model.output = (context / 4).clamp(1, 32_000);
    }
}

fn rows(body: &Value, read: fn(&Value) -> Option<SoldModel>) -> Vec<SoldModel> {
    let mut seen = std::collections::HashSet::new();
    body["data"]
        .as_array()
        .or_else(|| body.as_array())
        .into_iter()
        .flatten()
        .filter_map(read)
        .filter(|model| seen.insert(model.id.clone()))
        .take(MAX_MODELS)
        .collect()
}

/// What the server at `url`, as [`address`] gives it, can do for agents.
pub async fn look<D: Dialer>(
    dialer: &D,
    url: &Url,
    key: Option<&str>,
    timeout: Duration,
) -> Result<Server, ServerTrouble> {
    let look = Look {
        dialer,
        key,
        timeout,
    };
    let mut root = url.clone();
    let path = url.path().trim_end_matches('/');
    root.set_path(path.strip_suffix("/v1").unwrap_or(path));
    let found = |kind, url, models: Vec<SoldModel>| {
        if models.is_empty() {
            return Err(ServerTrouble::NoTools);
        }
        Ok(Server { kind, url, models })
    };

    let (status, tags) = look
        .get(at(&root, "api/tags"))
        .await
        .ok_or(ServerTrouble::Unreachable)?;
    if status == 200 && tags["models"].is_array() {
        let models = look.ollama(&root, &tags).await;
        return found(ServerKind::Ollama, at(&root, "v1"), models);
    }
    if let Some((200, body)) = look.get(at(&root, "api/v0/models")).await
        && body["data"].is_array()
    {
        let models = rows(&body, lm_studio_model);
        return found(ServerKind::LmStudio, at(&root, "v1"), models);
    }
    let mut refused = false;
    let mut bases = vec![url.clone()];
    if root == *url {
        bases.push(at(&root, "v1"));
    }
    for base in bases {
        match look.get(at(&base, "models")).await {
            Some((200, body)) => {
                let models = rows(&body, listed_model);
                if !models.is_empty() {
                    return found(ServerKind::Other, base, models);
                }
            }
            Some((401 | 403, _)) => refused = true,
            _ => {}
        }
    }
    Err(if refused {
        ServerTrouble::Key
    } else {
        ServerTrouble::NoList
    })
}

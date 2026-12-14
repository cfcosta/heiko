//! Bounded client contract for `heiko-mcp` contributions (issue #373):
//! sidebar entry, run status line, contributed Inbox approval rows, and MCP
//! tool cards.
//!
//! All projected fields are strictly bounded and sanitized so environment
//! variable values, auth tokens, HTTP headers, and raw private configuration
//! never cross into untrusted Luau clients.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::contract::valid_server_name;

/// Canonical plugin owner identifier for MCP contributions.
pub const PLUGIN_OWNER: &str = "heiko-mcp";

/// Canonical target page for the MCP Servers deep link.
pub const TARGET_SERVERS_PAGE: &str = "servers";

/// Maximum pending repository server approvals projected to the Inbox.
pub const MAX_PENDING: usize = 32;

/// Maximum MCP tool cards projected for a run.
pub const MAX_CARDS: usize = 64;

/// Maximum UTF-8 byte length for a projected tool card preview.
pub const MAX_PREVIEW_BYTES: usize = 2048;

/// Maximum UTF-8 byte length for a sanitized pending entry preview.
pub const MAX_ENTRY_PREVIEW_BYTES: usize = 1024;

/// Maximum argument key-value pairs projected on an in-flight tool card.
pub const MAX_PAIRS: usize = 16;

/// Maximum UTF-8 byte length for a single projected key-value string.
pub const MAX_PAIR_VALUE_BYTES: usize = 256;

pub const LUAU_TYPES: &str = concat!(
    "export type McpStatusTone = \"quiet\" | \"warn\" | \"danger\"\n",
    "export type McpHintTone = \"neutral\" | \"good\" | \"bad\"\n",
    "export type McpHintStamp = {\n",
    "    read label: string,\n",
    "    read tone: McpHintTone,\n",
    "}\n",
    "export type McpBodyKind = \"structured\" | \"text\" | \"partial\" | \"args\" | \"error\"\n",
    "export type McpKeyValue = {\n",
    "    read key: string,\n",
    "    read value: string,\n",
    "}\n",
    "export type McpSidebarEntry = {\n",
    "    read project: string,\n",
    "    read label: string,\n",
    "    read target_page: string,\n",
    "}\n",
    "export type McpStatusLine = {\n",
    "    read owner: string,\n",
    "    read state: string,\n",
    "    read tone: McpStatusTone,\n",
    "}\n",
    "export type McpPendingApproval = {\n",
    "    read item_id: string,\n",
    "    read project: string,\n",
    "    read server: string,\n",
    "    read repo: string,\n",
    "    read transport: string,\n",
    "    read entry_preview: string,\n",
    "    read hash: string,\n",
    "    read prompt: string,\n",
    "}\n",
    "export type McpToolCard = {\n",
    "    read call_id: string,\n",
    "    read server_id: string,\n",
    "    read server: string,\n",
    "    read tool: string,\n",
    "    read subject: string,\n",
    "    read hints: { McpHintStamp },\n",
    "    read body_kind: McpBodyKind,\n",
    "    read preview: string,\n",
    "    read pairs: { McpKeyValue },\n",
    "    read failed: string?,\n",
    "    read truncated: boolean,\n",
    "}\n",
    "export type McpContributions = {\n",
    "    read revision: string,\n",
    "    read project: string?,\n",
    "    read sidebar: McpSidebarEntry?,\n",
    "    read status: McpStatusLine?,\n",
    "    read inbox: { McpPendingApproval },\n",
    "    read cards: { McpToolCard },\n",
    "}\n",
    "export type McpContributionsAction =\n",
    "    | { read kind: \"open_servers\", read project: string }\n",
    "    | { read kind: \"approve_pending\", read project: string, read server: string, read hash: string }\n",
    "    | { read kind: \"defer_pending\", read project: string, read server: string, read hash: string }\n",
    "    | { read kind: \"reconnect_server\", read project: string?, read server: string }\n",
    "    | { read kind: \"sign_in_server\", read project: string?, read server: string }\n",
);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StatusTone {
    Quiet,
    Warn,
    Danger,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HintTone {
    Neutral,
    Good,
    Bad,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HintStamp {
    pub label: String,
    pub tone: HintTone,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BodyKind {
    Structured,
    Text,
    Partial,
    Args,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeyValue {
    pub key: String,
    pub value: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SidebarEntry {
    pub project: String,
    pub label: String,
    pub target_page: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StatusLine {
    pub owner: String,
    pub state: String,
    pub tone: StatusTone,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PendingApproval {
    pub item_id: String,
    pub project: String,
    pub server: String,
    pub repo: String,
    pub transport: String,
    pub entry_preview: String,
    pub hash: String,
    pub prompt: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolCard {
    pub call_id: String,
    pub server_id: String,
    pub server: String,
    pub tool: String,
    pub subject: String,
    pub hints: Vec<HintStamp>,
    pub body_kind: BodyKind,
    pub preview: String,
    pub pairs: Vec<KeyValue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed: Option<String>,
    pub truncated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub revision: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sidebar: Option<SidebarEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<StatusLine>,
    pub inbox: Vec<PendingApproval>,
    pub cards: Vec<ToolCard>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    OpenServers {
        project: String,
    },
    ApprovePending {
        project: String,
        server: String,
        hash: String,
    },
    DeferPending {
        project: String,
        server: String,
        hash: String,
    },
    ReconnectServer {
        #[serde(default)]
        project: Option<String>,
        server: String,
    },
    SignInServer {
        #[serde(default)]
        project: Option<String>,
        server: String,
    },
}

pub type Binding = crate::RevisionBinding<Action>;

impl View {
    pub fn bind(&self, action: Action) -> Option<Binding> {
        let valid = match &action {
            Action::OpenServers { project } => {
                !project.is_empty()
                    && (self.sidebar.as_ref().is_some_and(|entry| {
                        entry.project == *project
                            && entry.target_page == TARGET_SERVERS_PAGE
                    }) || self
                        .inbox
                        .iter()
                        .any(|item| item.project == *project))
            }
            Action::ApprovePending {
                project,
                server,
                hash,
            }
            | Action::DeferPending {
                project,
                server,
                hash,
            } => {
                !project.is_empty()
                    && valid_server_name(server)
                    && !hash.is_empty()
                    && self.inbox.iter().any(|item| {
                        item.project == *project
                            && item.server == *server
                            && item.hash == *hash
                    })
            }
            Action::ReconnectServer { project, server }
            | Action::SignInServer { project, server } => {
                valid_server_name(server)
                    && match project {
                        Some(p) => {
                            !p.is_empty()
                                && self.project.as_deref() == Some(p.as_str())
                        }
                        None => self.project.is_none(),
                    }
                    && (self.status.is_some()
                        || self.cards.iter().any(|card| {
                            card.server == *server
                                && card.server_id.starts_with("configured/")
                        }))
            }
        };
        if !valid {
            return None;
        }
        Some(Binding {
            action,
            revision: self.revision.clone(),
        })
    }

    pub fn admits(&self, binding: &Binding) -> bool {
        self.bind(binding.action.clone()).as_ref() == Some(binding)
    }
}

/// Returns true if a JSON object key or env variable name looks like it may
/// carry secrets, credentials, headers, or private config values.
pub fn is_sensitive_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "env"
            | "headers"
            | "authorization"
            | "auth"
            | "token"
            | "access_token"
            | "refresh_token"
            | "id_token"
            | "secret"
            | "client_secret"
            | "password"
            | "passwd"
            | "api_key"
            | "apikey"
            | "bearer"
            | "cookie"
            | "set-cookie"
            | "credentials"
            | "credential"
            | "private_key"
            | "x-api-key"
    ) || lower.contains("secret")
        || lower.contains("token")
        || lower.contains("password")
        || lower.contains("passwd")
        || lower.contains("api_key")
        || lower.contains("apikey")
        || lower.contains("authorization")
        || lower.contains("credential")
        || lower.contains("private_key")
        || lower.contains("cookie")
        || lower.ends_with("_key")
        || lower.ends_with("-key")
}

/// Strips URL userinfo (`user:pass@`), query strings, and fragments from HTTP
/// URLs, and redacts inline secret assignments in stdio command strings.
pub fn sanitize_transport(transport: &str) -> String {
    let trimmed = transport.trim();
    if let Some((scheme, rest)) = trimmed
        .strip_prefix("https://")
        .map(|r| ("https://", r))
        .or_else(|| trimmed.strip_prefix("http://").map(|r| ("http://", r)))
    {
        let without_query = rest.split(['?', '#']).next().unwrap_or_default();
        let (authority, path) = match without_query.find('/') {
            Some(idx) => (&without_query[..idx], &without_query[idx..]),
            None => (without_query, ""),
        };
        let host = authority
            .rsplit_once('@')
            .map_or(authority, |(_, host)| host);
        return format!("{scheme}{host}{path}");
    }
    redact_inline_secrets(trimmed)
}

/// Redacts inline credential patterns (`Bearer ...`, `Basic ...`,
/// `SECRET_KEY=...`, `--token=...`, `https://user:pass@host?token=...`) in
/// display text.
pub fn redact_inline_secrets(input: &str) -> String {
    let mut out_lines = Vec::new();
    for line in input.lines() {
        let mut tokens = Vec::new();
        let mut skip_next = false;
        for raw_token in line.split_whitespace() {
            if skip_next {
                let lower = raw_token.to_ascii_lowercase();
                tokens.push("[redacted]".to_owned());
                skip_next =
                    matches!(lower.as_str(), "bearer" | "basic" | "token");
                continue;
            }
            let lower = raw_token.to_ascii_lowercase();
            if matches!(lower.as_str(), "bearer" | "basic" | "authorization:") {
                tokens.push(raw_token.to_owned());
                skip_next = true;
                continue;
            }
            if raw_token.starts_with("http://")
                || raw_token.starts_with("https://")
            {
                tokens.push(sanitize_transport(raw_token));
                continue;
            }
            if let Some((lhs, _rhs)) = raw_token.split_once('=') {
                let key = lhs.trim_start_matches('-');
                if is_sensitive_key(key) {
                    tokens.push(format!("{lhs}=[redacted]"));
                    continue;
                }
            }
            if let Some(flag) = raw_token.strip_prefix("--")
                && is_sensitive_key(flag)
            {
                tokens.push(raw_token.to_owned());
                skip_next = true;
                continue;
            }
            tokens.push(raw_token.to_owned());
        }
        out_lines.push(tokens.join(" "));
    }
    out_lines.join("\n")
}

/// Sanitizes arbitrary display text and truncates cleanly at a UTF-8 char
/// boundary, returning `(text, truncated)`.
pub fn sanitize_text(text: &str, max_bytes: usize) -> (String, bool) {
    let cleaned: String = text
        .chars()
        .filter(|c| !c.is_control() || *c == '\n' || *c == '\t')
        .collect();
    let redacted = redact_inline_secrets(&cleaned);
    if redacted.len() <= max_bytes {
        return (redacted, false);
    }
    let cut = redacted.floor_char_boundary(max_bytes);
    (redacted[..cut].to_owned(), true)
}

/// Recursively strips sensitive keys (`env`, `headers`, tokens, secrets,
/// credentials) and redacts inline secrets from a JSON value.
pub fn sanitize_value(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut out = Map::new();
            for (k, v) in map {
                if is_sensitive_key(k) {
                    continue;
                }
                out.insert(k.clone(), sanitize_value(v));
            }
            Value::Object(out)
        }
        Value::Array(items) => {
            Value::Array(items.iter().map(sanitize_value).collect())
        }
        Value::String(s) => Value::String(redact_inline_secrets(s)),
        other => other.clone(),
    }
}

/// Formats a sanitized, bounded preview of a pending repository server entry.
///
/// Strips `env`, `headers`, auth tokens, and any secret-looking fields before
/// serialization so private values never enter the preview.
pub fn sanitize_entry_preview(
    entry: &Value,
    max_bytes: usize,
) -> (String, bool) {
    let safe = sanitize_value(entry);
    let formatted = serde_json::to_string_pretty(&safe).unwrap_or_default();
    sanitize_text(&formatted, max_bytes)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn sample_view() -> View {
        View {
            revision: "rev-1".into(),
            project: Some("proj-a".into()),
            sidebar: Some(SidebarEntry {
                project: "proj-a".into(),
                label: "MCP servers".into(),
                target_page: TARGET_SERVERS_PAGE.into(),
            }),
            status: Some(StatusLine {
                owner: PLUGIN_OWNER.into(),
                state: "2 servers · 1 connected · 1 needs approval".into(),
                tone: StatusTone::Warn,
            }),
            inbox: vec![PendingApproval {
                item_id: "server:docs:abc123".into(),
                project: "proj-a".into(),
                server: "docs".into(),
                repo: "app".into(),
                transport: "npx -y @example/docs".into(),
                entry_preview: "{\n  \"command\": \"npx\"\n}".into(),
                hash: "abc123".into(),
                prompt: "The project's .heiko/mcp.json wants to start docs"
                    .into(),
            }],
            cards: vec![ToolCard {
                call_id: "call-1".into(),
                server_id: "configured/alpha".into(),
                server: "alpha".into(),
                tool: "search".into(),
                subject: "alpha · search".into(),
                hints: vec![HintStamp {
                    label: "read-only".into(),
                    tone: HintTone::Good,
                }],
                body_kind: BodyKind::Structured,
                preview: "{\n  \"hits\": 2\n}".into(),
                pairs: Vec::new(),
                failed: None,
                truncated: false,
            }],
        }
    }

    #[test]
    fn mcp_contributions_binds_exact_targets_and_rejects_mismatches() {
        let view = sample_view();

        let open = view
            .bind(Action::OpenServers {
                project: "proj-a".into(),
            })
            .unwrap();
        assert!(view.admits(&open));
        assert!(
            view.bind(Action::OpenServers {
                project: "proj-other".into(),
            })
            .is_none()
        );

        let approve = view
            .bind(Action::ApprovePending {
                project: "proj-a".into(),
                server: "docs".into(),
                hash: "abc123".into(),
            })
            .unwrap();
        assert!(view.admits(&approve));

        let defer = view
            .bind(Action::DeferPending {
                project: "proj-a".into(),
                server: "docs".into(),
                hash: "abc123".into(),
            })
            .unwrap();
        assert!(view.admits(&defer));

        // Wrong hash or server or project is rejected.
        assert!(
            view.bind(Action::ApprovePending {
                project: "proj-a".into(),
                server: "docs".into(),
                hash: "different-hash".into(),
            })
            .is_none()
        );
        assert!(
            view.bind(Action::ApprovePending {
                project: "proj-b".into(),
                server: "docs".into(),
                hash: "abc123".into(),
            })
            .is_none()
        );

        let reconnect = view
            .bind(Action::ReconnectServer {
                project: Some("proj-a".into()),
                server: "alpha".into(),
            })
            .unwrap();
        assert!(view.admits(&reconnect));

        let sign_in = view
            .bind(Action::SignInServer {
                project: Some("proj-a".into()),
                server: "alpha".into(),
            })
            .unwrap();
        assert!(view.admits(&sign_in));

        // Cross-project or invalid server name rejected.
        assert!(
            view.bind(Action::ReconnectServer {
                project: Some("proj-b".into()),
                server: "alpha".into(),
            })
            .is_none()
        );
        assert!(
            view.bind(Action::ReconnectServer {
                project: Some("proj-a".into()),
                server: "../bad".into(),
            })
            .is_none()
        );

        // Stale revision rejected by admits.
        let mut moved = view.clone();
        moved.revision = "rev-2".into();
        assert!(!moved.admits(&approve));
        assert!(!moved.admits(&reconnect));
    }

    #[test]
    fn mcp_contributions_sanitizes_env_headers_tokens_and_urls() {
        let secret = "sk-canary-env-value-99182";
        let header_secret = "Bearer tok-canary-header-77312";
        let raw_entry = json!({
            "command": "npx",
            "args": ["-y", "@example/mcp", format!("--token={secret}")],
            "url": format!("https://alice:{secret}@mcp.example.invalid/sse?api_key={secret}"),
            "env": {
                "OPENAI_API_KEY": secret,
                "OTHER_SECRET": "do-not-leak"
            },
            "headers": {
                "Authorization": header_secret
            }
        });

        let (preview, truncated) =
            sanitize_entry_preview(&raw_entry, MAX_ENTRY_PREVIEW_BYTES);
        assert!(!truncated);
        assert!(!preview.contains(secret), "env/token leaked: {preview}");
        assert!(
            !preview.contains("tok-canary-header-77312"),
            "header leaked: {preview}"
        );
        assert!(
            !preview.contains("do-not-leak"),
            "env value leaked: {preview}"
        );
        assert!(preview.contains("https://mcp.example.invalid/sse"));

        let transport = sanitize_transport(&format!(
            "https://user:{secret}@mcp.example.invalid/v1?token={secret}#frag"
        ));
        assert_eq!(transport, "https://mcp.example.invalid/v1");

        let (bounded, was_truncated) = sanitize_text(&"a".repeat(120), 64);
        assert!(was_truncated);
        assert_eq!(bounded.len(), 64);
    }

    #[test]
    fn mcp_contributions_action_deserializes_explicit_tags() {
        let parsed: Action = serde_json::from_str(
            r#"{"kind":"approve_pending","project":"p1","server":"docs","hash":"h1"}"#,
        )
        .unwrap();
        assert_eq!(
            parsed,
            Action::ApprovePending {
                project: "p1".into(),
                server: "docs".into(),
                hash: "h1".into(),
            }
        );
    }
}

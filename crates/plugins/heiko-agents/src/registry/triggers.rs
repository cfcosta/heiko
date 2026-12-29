//! Only the host interprets a program's declared connections. The team
//! catalog contains a separate, closed set of presentation fields.

use heiko_clock::{Interval, ScheduleCadence};
use serde::{Deserialize, Serialize};

/// What a poll trigger calls on each interval.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum PollSource {
    /// A tool call, with optional JSON arguments.
    Tool {
        name: String,
        args: Option<serde_json::Value>,
    },
    /// An HTTP request spec, its secrets as markers (`{ "$secret": name }`).
    Http(serde_json::Value),
}

/// A poll has one source and one bounded interval. Only this variant can
/// be scheduled for polling or held in the poll cursor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Poll {
    pub every: Interval,
    pub poll: PollSource,
}

/// A stream declaration and the credentials to resolve when it opens.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stream {
    pub url: String,
    #[serde(default)]
    pub via: StreamVia,
    /// Sent as it opens. Secrets are markers (`{ "$secret": name }`).
    pub headers: Option<serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Resource {
    pub server: String,
    pub uri: String,
}

/// What wakes an agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Rule {
    /// Every interval (`every = "15m"`), or at a local time
    /// (`at = "09:00"`) on some days of the week.
    Schedule(ScheduleCadence),
    /// `/<command> args` in any composer.
    Command {
        command: String,
        hint: Option<String>,
    },
    /// A tool or an HTTP request, every interval, once per new item.
    Poll(Poll),
    /// A stream it keeps open: server-sent events or a websocket. Its
    /// `parse` turns each frame into an event, or into nothing.
    Stream(Stream),
    /// An MCP server's resource, through `resources/subscribe`.
    Mcp(Resource),
    /// Another agent's messages.
    Message,
}

/// What a stream trigger reads.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum StreamVia {
    /// Server-sent events (`text/event-stream`), over HTTP.
    #[default]
    Sse,
    /// A websocket's messages.
    Websocket,
}

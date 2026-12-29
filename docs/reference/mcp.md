# MCP servers (`heiko-mcp`)

The plugin lives in `crates/plugins/heiko-mcp`. The default `host` feature
connects to servers. Clients can build the settings, cards and prompts
without it. See [0018](../decisions/0018-codemode-and-mcp.md) for the
original design.

`heiko-mcp` connects to MCP servers and adds their tools to the agent,
with their resources as three tools and their prompts as composer
commands. HTTP servers that ask sign in with OAuth ("Signing in").
By default the model sees them like any other tool, and Codemode
scripts can call them too. It follows pi's MCP extension
(`coding-agent/src/extensions/mcp`, audited in
[research/pi-codemode.md](../research/pi-codemode.md)). The client is
`rmcp` ([research](../research/codemode-libraries.md)).

## Configuration

### Where servers come from

Heiko reads `mcpServers` from the person's `~/.config/heiko/mcp.json`
and the MCP plugin's settings, in that order. A host can also supply
in-process servers. A later definition replaces an earlier one of the
same name. The editor reserves names already present in the file.
Checkout contents never participate in discovery. Cloning a repository
cannot add a server, change one or request approval.

### Turning servers off

Use **Disable** in MCP servers. The plugin stores the names in
`disabledServers` alongside its own definitions.

```json
{
  "mcpServers": {
    "tasks": { "url": "https://example.org/mcp" }
  },
  "disabledServers": ["tasks"]
}
```

The switch applies to personal sessions and named agents. An entry with
`"enabled": false` must be enabled at its source. Removing a settings entry
also clears its switch. An agent can use only the enabled names explicitly
granted to it. Grants also apply to background tool calls and resource
watches.

### The format

The common `mcpServers` shape:

```json
{
  "mcpServers": {
    "linear": {
      "url": "https://mcp.linear.app/mcp",
      "headers": { "Authorization": "Bearer ${LINEAR_TOKEN}" },
      "description": "Linear issues and projects."
    },
    "git": {
      "command": "uvx",
      "args": ["mcp-server-git"],
      "exposure": "codemode",
      "toolExposure": { "git_push": "hidden" }
    }
  }
}
```

- **Every server:**
  - `exposure`: `direct` (the default), `codemode` or `hidden`;
  - `toolExposure`: tool name or `*` glob to exposure. An exact name
    wins, then the first pattern that matches, in the file's order;
  - `description`: one sentence, for the server list and for search.
    Without one, the first line of the server's `instructions`;
  - `enabled`: default true;
  - `timeout`: seconds per call, default 60. A progress notification
    starts it again.
- **Stdio** (`command`, and `type` absent or `"stdio"`): `command` is
  one executable. `~/` is expanded in `command`, `args` and `cwd`.
  In a personal session, a relative `cwd` requires a selected checkout
  and resolves there. For a named agent, the [host](../../crates/plugins/heiko-mcp/src/half.rs)
  uses the agent’s private home and sandbox launcher even when the run
  has a checkout. The server's `env` applies last. See
  [environment.md](environment.md).
- **HTTP** (`url`, and `type` absent, `"http"` or `"streamable-http"`):
  `url` (http or https), `headers`, and `oauth`, how to sign in
  ("Signing in"), only without an `Authorization` header.
- `type: "sse"` is refused: "SSE servers are not supported; use the
  server's streamable HTTP endpoint".
- `env`, `headers` and `oauth.clientSecret` values expand `${VAR}`
  from heiko's environment. A
  variable that is not set fails that server, naming the variable:
  "the environment variable `X` is not set". `NAME` is a letter or
  `_`, then letters, digits and `_`; any other `${` is left as it is.
  pi's `!command` values are left out.
- **Names** match `^[A-Za-z0-9_-]+$`. Two names that differ only in
  `-` and `_` clash, since they share a namespace.
- An invalid entry is reported on the page and skipped; the others
  still connect. Unknown keys are ignored. A name that clashes with an
  earlier one is skipped: the first in merge order wins.
- pi's `auth.provider` (a `/login` provider's token sent to a server)
  is left out; `auth` is an unknown key.

## Connections

- **Lifetime.** The host keeps connections between sessions. Each named
  agent has its own pool. Personal sessions share connections for servers
  that can run independently of a checkout.
- **Started in the background** when the plugin is built. The plugin
  does not wait for them, except as below.
- **States:** `connecting`, `connected`, `disconnected`, `failed`,
  `needs-auth` ("Signing in"), `closed`, shown on the page with the last
  error.
- **Reconnects** lazily: the next call to a dropped or failed server
  connects again. HTTP connects retry transient errors (408, 429, 5xx
  but 501, network errors) after 250 ms and 1 s. **Tool calls are never
  retried**: they can have side effects. Reading a resource and getting
  a prompt are read-only, so one the connection drops under is sent
  once more, on a new connection. A connect, listing the tools
  included, gives up after 30 s.
- **Protocol:** rmcp's `ClientLifecycleMode::Auto`, 2026-07-28
  preferred, 2025-11-25 as the fallback. `Auto` falls back only for a
  server that does not know `server/discover`; one that knows it but
  offers only 2025-11-25 gets a second connection that initializes.
- **Lists:** `tools/list` with every page. On
  `notifications/tools/list_changed` the server's tools are listed
  again. On 2026-07-28 that notification comes only through
  `subscriptions/listen`, which heiko opens when the server says its tool
  list changes; on 2025-11-25 it is a plain notification. A
  disconnected server keeps its last tools, so a call to one connects
  again. A server whose capabilities offer resources gets its resources
  and resource templates listed too, and one that offers prompts its
  prompts, every page, and again on `resources/list_changed` and
  `prompts/list_changed` (through `subscriptions/listen` on
  2026-07-28). A server without the capability is not asked; a list
  that fails is left empty and does not fail the connect.
- **Lost HTTP sessions.** A server that answers a request in a session
  with 404 gets a new session (rmcp's), and the request is posted
  again. So does one that answers it with an error naming no request
  (`"id"` absent), as the TypeScript SDK's examples answer, with 400, a
  session they do not know, after a restart: the server rejected the
  request without running it, so posting it again runs no tool twice.
  Without this, every call to such a server after its restart waited
  out its timeout.
- **A server that restarted** under a live HTTP connection forgot
  everything heiko told it. heiko takes it as the connection lost and found
  again: when rmcp starts a new session (above), when a stream of
  messages in the session is refused (404 or 400; a ping then finds out),
  or, on 2026-07-28, when a `subscriptions/listen` ends though the
  connection did not, heiko lists the tools, resources and prompts again,
  listens for list changes again, and subscribes every watched resource
  again on the session, so watches go on and their owners do nothing.
  One the server refuses now ends its watches. It starts once no request
  of the session waits for its answer, and calls wait for it to finish,
  so the two never both repair the same thing (a token the server turned
  down is refreshed once).
- **Stdio close:** rmcp's `cancel()`, then the child's process group
  gets SIGTERM and, after 2 s, SIGKILL.
- **Roots.** A shared server has no checkout root. Give a stdio server
  `"cwd": "."` to run it with the selected checkout as its root. Named
  agents use their own private directory.
- **Server logs** (`notifications/message`) and a stdio server's
  stderr go to `tracing`, target `heiko_mcp::server`: heiko has no log of
  its own yet, so the host subscribes to see them, with
  `auth::secrets_filter()` ("Signing in", "Logs").
- **HTTP** uses heiko's TLS: reqwest with rustls, `ring` and the webpki
  roots, as the decider does, with no redirects (so headers never reach another
  host).

## Signing in

OAuth applies to an HTTP server whose entry sends no `Authorization`
header, when heiko has a configuration directory to keep the sign-in in.
It follows pi (`extensions/mcp`, [research](../research/pi-codemode.md))
and the MCP authorization spec; the protocol is rmcp's `auth` module
(discovery, registration, PKCE, refreshing, scopes), and heiko adds the
loopback, the checks on the callback, the grants file and its own HTTP
(rustls, `ring`, the webpki roots).

### The `oauth` block

```json
{
  "url": "https://mcp.example.com/mcp",
  "oauth": {
    "clientId": "registered-beforehand",
    "clientSecret": "${EXAMPLE_SECRET}",
    "callbackPort": 53682,
    "callbackUrl": "http://localhost:53682/callback",
    "scope": "read write",
    "clientName": "heiko on my laptop",
    "authServerMetadataUrl": "https://auth.example.com/.well-known/oauth-authorization-server"
  }
}
```

Every field is optional, and an empty string or `null` is the same as
leaving it out. Without the block, sign-in registers a client and asks
for the scopes the server names.

- `clientId`, `clientSecret`: a client registered beforehand; no
  registration then. A secret needs a client id and expands `${VAR}`;
  it is sent with the token requests (HTTP Basic, or in the body when
  the server takes only that) and never saved in the grants file.
- `callbackUrl`: the redirect URI, plain `http` on a loopback host
  (`127.0.0.0/8`, `localhost` or `[::1]`), with a port, no user, query
  or fragment. `callbackPort` alone is `http://127.0.0.1:<port>/callback`;
  given both, the ports must agree. Without either, any free port on
  127.0.0.1, path `/callback`.
- `scope`: the scopes to ask for, separated by spaces. Without it, those
  the server names: its challenge's `scope`, then its protected
  resource metadata's, then the authorization server's
  `scopes_supported`; `offline_access` is added when the authorization
  server offers it.
- `clientName`: a registered client's name, `heiko` by default.
- `authServerMetadataUrl`: the authorization server's metadata, when
  discovery from the server cannot find it.
- The block is refused with an `Authorization` header, a secret without
  a client, a callback that is not loopback or names no port, a port
  outside 1 to 65535, or a metadata URL that is not http or https.

### When a server asks

- A connect answered 401 (with or without `WWW-Authenticate`), or 403
  with `error="insufficient_scope"`, leaves the connection in
  `needs-auth`, with the challenge and the scope it asked for. Nothing
  opens a browser: the page shows "needs sign-in" and Sign in.
- While it waits, calls, reads and prompts fail at once, "the server
  asks you to sign in: sign in on the MCP servers page", without asking
  the server again. A codemode script's wait does not wait for it.
- A connection keeps the sign-in it connected under (a random id each
  sign-in gets, which refreshes keep). Before each use it reads the
  grants file: when that id changed, because of a sign-in or sign-out
  here or in another process, it connects again. So `needs-auth` ends
  on the next use after someone signs in anywhere.
- A sign-in or sign-out here restarts the connection. One that comes
  while a connect is under way, begun under the grant before, has that
  connect connect again once it ends, dropping what it brought; so a
  connect turned down for having no grant is not the last word.
- What a connection does (settled, connecting, closed) is kept under its
  lock with its session, and its status is published under the same
  lock: a closed connection stays closed, whatever a connect under way
  brings or a call asks.

### Signing in

`auth::begin` and `SignIn::finish`; on the host, `Host::sign_in` behind
the page's Sign in:

1. Listen on the callback address. A client registered before on a port
   the configuration leaves free gets that port again if it is free, so
   the client is reused.
2. Find the authorization server: `authServerMetadataUrl`, else the
   challenge's `resource_metadata` (RFC 9728), the server's well-known
   protected resource metadata, then authorization server metadata
   (RFC 8414 or OpenID), as rmcp does it (same-origin and issuer checks;
   loopback only for a loopback server). A server that publishes none
   gets the 2025-03-26 defaults, `/authorize`, `/token`, `/register`.
3. The client: the configured one; else the one registered before, if
   its redirect URI and issuer are the same; else registration
   (RFC 7591), a public client (`token_endpoint_auth_method: none`,
   `application_type: native`) named `clientName`.
4. The scopes: as above; for more scopes (`insufficient_scope`), those
   granted, then the ones asked for.
5. The authorization URL: `response_type=code`, PKCE S256 (a fresh
   verifier of 43 to 128 unreserved characters), a fresh `state`, and
   `resource` (RFC 8707). The page opens it in the browser.
6. The callback, within 5 minutes: requests to another path get a 404,
   answers whose `state` is missing, given twice or another's get a 400,
   and the wait goes on. With this attempt's `state`, an `error` ends
   the sign-in, else the `code` (and `iss`, checked against the issuer,
   RFC 9207) goes to the token endpoint with the verifier and redirect
   URI. The browser gets a page saying how it went.
7. The grant is saved, every connection that uses it connects again,
   and the page shows it. A failure is an alert. A second Sign in for the
   same grant ends the first.

### Using and refreshing

A connection whose grant is signed in sends `Authorization: Bearer`
with each request (rmcp's `AuthClient`). The access token is refreshed
before a request when it expires within 30 s, and once when the server
answers 401 to it; the request is then sent again. A refresh keeps the
refresh token when the answer has none. A refresh that the server turns
down (`invalid_grant`), or no refresh token, ends in `needs-auth`. A
refresh holds a lock file, so two processes do not refresh one grant at
once.

### Signing out

Sign out (`Host::sign_out`) forgets the grant's tokens, scopes and
sign-in id, keeping its client for the next sign-in, and connects every
connection that used it again; the server then asks again. Tokens are
not revoked at the authorization server.

### The grants file

`~/.config/heiko/mcp-auth.json` (`TokenStore`), owner-only (0600, its
directory 0700 when heiko makes it), written whole through a temporary
file and a rename under `mcp-auth.json.lock`; refreshes hold
`mcp-auth.json.refresh.lock`. One grant per server URL and configured
client id (`GrantKey`):

```json
{
  "grants": [
    {
      "url": "https://mcp.example.com/mcp",
      "clientId": "issued-by-registration",
      "clientSecret": "only one registration issued",
      "redirectUri": "http://127.0.0.1:53682/callback",
      "metadata": { "issuer": "https://auth.example.com", "token_endpoint": "…" },
      "issuer": "https://auth.example.com",
      "tokens": {
        "access_token": "…",
        "token_type": "Bearer",
        "expires_in": 3600,
        "refresh_token": "…"
      },
      "receivedAt": 1790000000,
      "scopes": ["read"],
      "account": "ada@example.com",
      "signedIn": "5b0c…"
    }
  ]
}
```

- `client` (the configured client id) is there for a configured
  client; `resource` when the resource indicator is not the URL.
- `tokens` is the token response as it came; `account` is an ID token's
  `email` (else `preferred_username`, `name`, `sub`), read for the page
  and never trusted.
- No token, secret or code is logged or printed: `Grant`, `OAuthConfig`,
  `Callback` and `SignIn` leave them out of `Debug`, and the page shows
  the account, issuer, scopes, expiry and whether it refreshes.

### Logs

rmcp 3.9's sign-in code logs, at debug level, the authorization code
(`start exchange code for token`) and the whole token response
(`exchange token result`), whose extra fields may hold an ID token, in
the targets `rmcp::transport::auth` and `rmcp::transport::common::auth`
(`auth::SECRET_TARGETS`). Two things keep them out:

- heiko runs the code exchange with no subscriber
  (`WithSubscriber::with_subscriber(NoSubscriber)`), so those lines reach
  none, global or scoped, whatever its filter.
- Every host that sets up a subscriber adds `auth::secrets_filter()`, a
  `tracing_subscriber::filter::Targets` used as a global filter: it lets
  everything through but those targets below info, which no other
  filter, nor a user's `RUST_LOG`, can widen. For an `EnvFilter`, the
  same as directives is `auth::LOG_DIRECTIVES`
  (`rmcp::transport::auth=info,rmcp::transport::common::auth=info`),
  added last. heiko sets up no subscriber today (not heiko-ui, not the
  examples, not the tests but the one below); one that is added must
  carry the filter.

```rust
use tracing_subscriber::layer::SubscriberExt as _;
let subscriber = tracing_subscriber::registry()
    .with(heiko_mcp_host::auth::secrets_filter())
    .with(tracing_subscriber::fmt::layer());
```

Checked when rmcp moves: its new debug lines in those targets, and any
other target that prints a code or a token.

## Tools

### Names

`mcp__<server>__<tool>`, every character outside `[A-Za-z0-9_]`
replaced by `_`. A name over 64 characters, or one that collides with
another, is cut and gets `_` and the first 8 hex digits of
`sha256(server \0 tool)`; every tool in a collision gets one, so the
result does not depend on order. A server's namespace is
`mcp__<server with - as _>`.

### Exposure

| Exposure   | Declared to the model     | Callable from Codemode |
| ---------- | ------------------------- | ---------------------- |
| `direct`   | yes, from the run's start | yes                    |
| `codemode` | no                        | yes                    |
| `hidden`   | no                        | no                     |

- **Direct tools are per run.** `Plugin::start` adds them with
  `RunPlan::add_tool`, after waiting up to 10 s for servers that have
  direct tools and are still connecting. A server that answers later,
  or a tool it adds mid-run, is declared from the next run on. A run's
  tools never change once it starts.
- **Codemode tools** are `Nested`: the loop resolves them by name at
  call time from the plugin's tool source, so a script reaches a server
  that connected after the run started. Before a codemode call runs, it
  waits for the servers its script names (`mcp__<server>`), or for all
  of them when it uses `search_tools`, `describe_namespace` or
  `ALL_TOOLS`, up to the call's timeout.
- **Withdrawn tools** fail with "Tool mcp__x__y is no longer offered by
  server x".
- **The wait is Codemode's.** heiko-mcp's tool source implements
  `ToolSource::ready`: it waits for the named servers (by namespace or
  name), or all, to finish connecting, and connects a named one that
  dropped or failed. Codemode decides which servers a script names.

### Definitions

- **Description:** the tool's description, else its title, else
  `MCP tool <tool> from server <server>`. The server's `instructions`
  never go into a description.
- **Parameters:** the tool's `inputSchema`, with `type: "object"` and
  `properties: {}` added if missing. Validation is heiko-agent's.
- **Output schema:** a `CallToolResult` wrapper,
  `{ content, structuredContent?: <the tool's outputSchema>, isError }`,
  so Codemode renders `CallToolResult<T>`.
- **Annotations:** the MCP hints (`readOnlyHint`, `destructiveHint`,
  `idempotentHint`, `openWorldHint`) are kept for the constitution and
  the interface: `McpTool::annotations()` (and `McpPlugin::tool(name)`
  to find the tool), and every call's `details`,
  `{ server, tool, annotations, structuredContent? }`, the last when the
  result has one of at most 20 KB as JSON, for the call's card.
- **Execution mode:** `Parallel`.
- **Progress** notifications become `ToolUpdate`s: the message and
  `(progress/total)` as text, `{ progress, total, message }` as
  details. Every notification the server sent before its result
  reaches the run, in order, before the call ends: heiko routes progress
  as the transport receives it, because rmcp hands notifications to
  their handler in tasks of their own that may run after the result.
  Updates after the result are dropped.
- **Cancel:** the run's token cancels the request
  (`notifications/cancelled`). The server may still finish it.

### Results

- **For the model:**
  - text blocks as text, images as images;
  - a resource link as
    `[Resource <uri> "<title>" (<mime>, <size>): <description>. Read it with read_mcp_resource (server "<server>")]`,
    the title its `title`, else its `name`, each part but the hint
    left out when missing;
  - an embedded text resource as its text; an embedded binary one
    saved to a 0600 file `$TMPDIR/heiko-mcp-<hex>.<ext>`, as
    `[Resource <uri> (<mime>) saved to <path>]`; audio the same way;
  - with no content blocks, `structuredContent` as pretty JSON;
  - text over 5,000 tokens (about 20 KB, four characters a token, all
    text blocks together) merged into one block and cut in the middle,
    half kept from each end, at character boundaries, in Codemode's
    format (`heiko_agent::output`), the full text written to
    `$TMPDIR/heiko-mcp-<hex>.txt`; images follow it;
  - `isError` makes the call fail; with no text, it says
    `MCP tool <server>/<tool> returned an error`.
- **For scripts:** `ToolOutput::structured` holds the whole
  `CallToolResult` (`content`, `structuredContent`, `isError`), never
  cut. An `isError` result carries it too, so a script gets it back
  instead of an error.

## Resources

As pi and Codex expose them: three tools of the plugin's, not of a
server's.

| Tool                          | Arguments         | For the model                   | For scripts                    |
| ----------------------------- | ----------------- | ------------------------------- | ------------------------------ |
| `list_mcp_resources`          | `{ server? }`     | `{ resources }` as pretty JSON  | `{ resources: [...] }`         |
| `list_mcp_resource_templates` | `{ server? }`     | `{ resourceTemplates }` as JSON | `{ resourceTemplates: [...] }` |
| `read_mcp_resource`           | `{ server, uri }` | the contents                    | `{ server, uri, contents }`    |

- **Exposure:** the widest among the servers, on and not hidden, whose
  capabilities offer resources (`resources::exposure`): declared from
  the run's start (added in `start`) when one of them is `direct`,
  `Nested` when the widest is `codemode`, absent when there is none.
  The servers' `toolExposure` does not count.
- **Listing** gives the lists last listed, each item with its `server`
  first, then the resource's `uri`, `name`, `title`, `description`,
  `mimeType` and `size` (a template's `uriTemplate` instead of `uri`),
  all servers' or `server`'s. It first waits for the servers to finish
  connecting, and connects a named one that dropped or failed. An
  unknown server fails, naming those that offer resources; a named one
  that does not offer them, or is not connected, fails saying so. The
  text is cut at 5,000 tokens as a call's is.
- **Reading** sends `resources/read`, tried twice as above. Its
  contents: text as text; an `image/*` blob as an image; any other blob
  saved to a 0600 file in the spill directory, as
  `[Resource <uri> (<mime>) saved to <path>]`; the text cut at 5,000 tokens.
  Scripts get the contents whole.
- **MCP apps** are left out everywhere: a resource or template whose
  URI starts `ui://` or whose type is `text/html;profile=mcp-app` (case
  and spaces aside) is not listed, its contents are dropped from a
  read, and reading a `ui://` URI fails. heiko shows no MCP apps.

### Subscriptions

An agent's `mcp` trigger (ADR 0037) watches one resource:
`Connection::watch_resource(uri)` gives a `ResourceWatch` whose
`changed()` says each time the server says the resource changed.

- **Only where the server says so:** a server whose capabilities do not
  set `resources.subscribe` (or offer no resources) fails the watch with
  `WatchError::Unsupported`, which says a poll can read it instead.
- **How:** on 2026-07-28 each subscribed resource is a
  `subscriptions/listen` of its own, its filter's `resourceSubscriptions`
  naming the URI; a server that does not take the URI back in its
  acknowledgment fails it. On 2025-11-25 it is `resources/subscribe`,
  and `notifications/resources/updated` reaches the client's handler.
- **Shared:** watches of one resource on one connection share one
  subscription; the last one to drop cancels the listen or sends
  `resources/unsubscribe`. A subscribe to the same resource waits for
  that unsubscribe's answer first, so it cannot reach the server
  first and be undone.
- **Tried again on a change:** `ResourceSource::changed` (the
  `OutsideResources` service's `changed`) waits until the server's
  connection changes, so a watch refused as unsupported is tried again
  when the server connects again or says what it offers changed.
- **Through a restart:** an HTTP server that restarted under a live
  connection gets every watched resource subscribed again ("Connections",
  "A server that restarted"); its watches go on, and each says `changed()`
  once it is, since a change before it reached no one. A watcher that
  compares what it reads, as an agent's trigger does, fires only if the
  resource really changed.
- **Tied to the session:** a session that ends ends its watches
  (`changed()` is `false`). Watching again connects again and
  subscribes on the new session; the watcher reads the resource again,
  since a change may have come in between.
- Outside any run, host halves reach watches and reads through the
  `OutsideResources` service (`heiko-ui-plugin`), which heiko-mcp
  offers.

## Prompts

A server's prompts are the composer's commands, not the model's tools.

- **Names:** `/mcp__<server>__<prompt>`, named as tools are ("Names"),
  so they fit in 64 characters and never collide.
- **Arguments:** `key=value`, separated by whitespace. A value may be
  quoted, whole or in part, with `"..."` (where `\` takes the next
  character as it is) or `'...'` (as it is). The menu shows them as
  `name=… [style=…]`, required ones first.
- **Checks** before `prompts/get`: an argument the prompt does not take,
  one given twice, or a required one missing fails with the command's
  usage: "/mcp__git__commit needs the argument `changes`. Usage:
  /mcp__git__commit changes=<changes> [style=<style>]". The window
  checks them as the user runs the command, and the host again.
- **The messages** become the text a person sends, one after another
  with a blank line between, whatever their role: text as it is, an
  embedded text resource as its text, a resource link as a call's
  result shows it, and images, audio and binary resources named in
  brackets (`[Image (image/png)]`). The text fills the composer, for
  the person to read and send.
- The composer lists prompts from connected shared servers.

## The server list

At `start`, the plugin puts an `<mcp_servers>` block in
`plan.context`, at most 4,096 characters:

```
<mcp_servers>
MCP servers connected to this agent. Their direct tools are declared to you. Call the tools of `codemode` servers from codemode scripts: find them with `search_tools(query, { namespace = name })` and read a server's instructions and tool names with `describe_namespace(name)`.
- mcp__linear (direct): Linear issues and projects.
- mcp__git (codemode): Git operations on the repository.
</mcp_servers>
```

Each description is at most 250 characters, on one line, shortened
with `…`; servers that do not fit are dropped with `- … N more servers;
find their tools with search_tools()`. A server's description is its
entry's, else the first line of its instructions; without either the
line ends at the exposure. Every enabled server that is not `hidden`
is listed, connected or not. The block is fixed for the run. pi
appends a new block when servers change mid-session; heiko shows the
change from the next run.

## The interface

`McpUi` (`src/ui/`) is the plugin with its UI. heiko-ui registers it
before heiko-codemode, whose `start` lists the run's tools after heiko-mcp
added the direct ones.

### On the host

`Host::personal` accepts an optional checkout and its command grant.
Definitions with a relative working directory resolve in that checkout.
Other personal connections are shared. `Host::for_agent` accepts
`ServerAccess` from the host. Each named agent receives a separate pool,
including for background work. Local servers for that agent start in its
private home through Bubblewrap. If the sandbox is unavailable, those
servers fail to start. The host does not substitute a personal launcher.

Connections with the same definition and command grant can outlive a
chat. An edited definition gets a new connection on subsequent use.
Existing sessions retain the connections they opened. Changing an
agent's launcher prevents the next request from borrowing an old pool.

### MCP servers

Open **MCP servers** or open the plugin from **Plugins**. The page lists
the source, status, available tools, resources and prompts. Opening it
does not select a checkout or dial a server. Use **Connect** to start
shared servers and **Reconnect** to retry a connection. Sign-in controls
appear for servers that support them.

Use **Add a server** and enter its name and a JSON entry. **Save** parses
the entry and **Confirm save** sends that draft. Changing either input
returns the editor to a draft. A failed settings write leaves the inputs
intact for **Retry save**. **Edit** and **Remove** apply only to definitions
stored in settings. Both check the entry the person saw before saving.
If a different client has changed it, reopen the latest entry.

## Crate layout

The `config` module holds `McpConfig`, `Settings` and `Sources::resolve`.
The `ui` module owns `McpUi`, the `Servers` view and its `Act` commands.
The `host` feature adds connections and transport support.

The host integrates `McpHost` through its UI plugin. To add the same
protocol to a standalone agent, build a `McpPlugin` inside a Tokio
runtime.

```rust
let mcp = McpPlugin::builder()
    .user_dir(config_dir)        // ~/.config/heiko
    .repo(repository)            // working directory and roots
    .settings(settings)          // definitions and disabled names
    .build();                    // starts connecting; needs a runtime
let agent = Agent::new(llm).plugin(mcp.clone());
mcp.connections();               // states, errors, tools
mcp.config_errors();
mcp.tool("mcp__linear__list_issues"); // with its annotations
mcp.resource_tools();            // list_mcp_resources, ... if any
mcp.prompts();                   // each with its command
mcp.get_prompt("mcp__git__commit", "changes=x", &cancel).await;
mcp.reconnect("linear");
mcp.shutdown().await;            // also on drop, in the background
```

`user_dir` is also where `mcp-auth.json` keeps sign-ins; without it,
OAuth does not apply and a 401 fails the server. The builder also takes
`env` (for `${VAR}`), `home` (for `~/`),
`startup_wait`, `spill_dir`, and `server(ServerConfig)`, which adds a
server after the files and settings: an in-process one through
`Transport::Stream(Dial)`, which no file can name.

## Against real servers

`crates/plugins/heiko-mcp/examples/live.rs` checks heiko-mcp and
heiko-codemode
against real MCP servers. Node, uv and git come from nixpkgs:

```sh
nix shell nixpkgs#nodejs nixpkgs#uv nixpkgs#git -c \
  cargo run -p heiko-mcp --example live -- [--model gpt-5.6-luna]
```

It writes a temporary `mcp.json` and repository (never the user's
files) and starts:

- `everything`: `npx -y @modelcontextprotocol/server-everything stdio`,
  `direct`;
- `everything_http`: the same server's streamable HTTP mode on a free
  port, `codemode`;
- `git`: `uvx mcp-server-git` over the temporary repository,
  `codemode`;
- `fetch`: `uvx mcp-server-fetch`, `codemode`, against a page the
  example serves on localhost.

It prints `ok` or `FAIL` for each check and exits with the number
failed. The checks: every server connects, with the protocol it agreed
on; tools, resources, templates and prompts are listed, and
`list_changed` lists tools and resources the server adds later; calls
with text, structured content, images, errors, progress and roots;
cancelling a call ends it at once and the connection serves the next;
reading resources and templates; prompts as commands, with arguments and
their usage error; what the model reads of resource links, embedded
resources, images, structured content and the resource tools; every
real tool's Luau signature parses; Codemode scripts calling four tools
on three servers in `parallel`, `search_tools` and `describe_namespace`
on the real catalog, an `isError` result returned and an image passed
on; a killed stdio server and a restarted HTTP server reached again on
the next call; and closing the plugin ends every server process. With
`--model`, it runs the agent on the signed-in ChatGPT account (heiko's
`~/.config/heiko/chatgpt`) for at most 6 turns, and checks the model made
a direct MCP call and a codemode script that called MCP tools (about
$0.002 with `gpt-5.6-luna`).

As run on 2026-10-01, against server-everything 2026.8.31 (TypeScript
SDK 1.30.1), mcp-server-git and mcp-server-fetch 2026.8.18 (Python SDK
1.30.0): every server speaks 2025-11-25, so each connect goes through
rmcp's fallback from `server/discover` to `initialize`.

## Deviations

From the design above, as first written:

- The host shares personal connections and isolates named agents.
  Relative working directories require an explicit root. Server
  definitions are read on use. Heiko does not watch the settings file.
- **Details carry the structured result**, at most 20 KB of it as
  JSON, for the card: heiko-ui keeps a call's text and details, not its
  structured output.
- **A legacy fallback rmcp lacks:** a second connection with
  `initialize` for servers that know `server/discover` but offer only
  2025-11-25.
- **HTTP status from text.** rmcp hands a failed HTTP response on as
  `HTTP <status>: <body>` only, so the retry rule reads the status from
  it. It must be checked when rmcp moves.
- **Logs go to `tracing`**, not a log file: heiko has none yet.
- **Connect timeout** of 30 s, which the design did not have.
- **Programmatic servers** (`McpPluginBuilder::server`,
  `Transport::Stream`), for embedding and tests.
- **A named failed server reconnects** in `ready`; `start` reconnects
  nothing, and `McpPlugin::reconnect` is for the page.
- **Audio** is saved to a file like a binary resource; the design
  named only text, images and resources.
- **Names** are distinct unless two SHA-256 prefixes of 8 hex digits
  collide, which the rule does not resolve.
- **Resources are listed from the connection's lists**, kept up to date
  by `list_changed`, not paged live with a cursor as Codex's tools are;
  the tools take no `cursor`.
- **Prompts fill the composer** rather than being sent: their text comes
  from a server, so the person reads it first.
- **Signing in waits for the user.** pi signs in from its `/mcp`
  command; heiko never opens a browser on its own, and a run's call to a
  server that waits fails at once.
- **A registered client is reused** only on its port and with the same
  issuer; otherwise sign-in registers again.
- **The resource indicator** other than the server's URL is known to
  rmcp only through discovery, so a connection to such a server runs
  discovery again before using its grant.
- **No revocation** on sign-out: the tokens are forgotten, not revoked.

## Tests

- **Config, as properties:** parsing and printing a config round-trips;
  merging is last-wins by name; names that differ only in `-` and `_`
  clash; `${VAR}` expansion leaves text without `${` unchanged; the
  exposure of a tool follows exact name, then first glob.
- **Names, as properties:** every name matches `^[A-Za-z0-9_]{1,64}$`;
  distinct (server, tool) pairs get distinct names; the names do not
  depend on the order tools are listed.
- **Results, as properties:** the cut is `heiko_agent::output`'s, whose
  tests keep a prefix and a suffix within the budget and the whole text
  in the spill file; text under it is unchanged.
- **Against a server:** an in-process rmcp server (rmcp's `server`
  feature in dev-dependencies) over a duplex stream, on 2026-07-28 and
  on 2025-11-25: listing every page, calling, structured content,
  `isError`, progress, cancel, `list_changed`, a server that drops and
  reconnects, a call that is not retried. As a property: however many
  progress notifications a server sends right before its result, on
  calls side by side, each call gets all of its own, in order, before
  it returns. Watched from another thread over 200 connects, a
  connection that reads as connected already counts its tools in its
  generation, so a run that waited never sees the tool list from
  before. Over a child process, the
  test binary run as a stdio server: a call, and closing ends the
  server and a process it started. A local HTTP server answering 503
  gets three tries; one answering 404, one.
- **The lifecycle, as a state machine** (`tests/lifecycle_model.rs`):
  against a model of the in-process server, over a duplex stream on the
  paused clock and over streamable HTTP (rmcp's server under hyper, on a
  loopback port), on both protocols: heiko connects, the server drops,
  restarts (over HTTP forgetting its sessions, then answering 404 or the
  TypeScript SDK's 400), heiko starts the session again, also while a
  connect is under way (it connects again), heiko closes the connection,
  sometimes while a connect is under way (it stays closed, a call
  dials nothing, and it is then opened anew), the server
  changes its tools and resources, calls run side by side with progress,
  and resources are watched, unwatched and watched again at once. After
  each step: a waiter that sees `Connected` reads the new tool list
  through the plugin; heiko's lists are the server's; the resources heiko
  subscribes are the server's; every call returns once, its progress all
  before its result, in order; and the connection's watchers saw every
  change. It found that heiko did not hear of an HTTP server's restart,
  so the restarted server's list changes and the watches taken before
  it were lost; the shrunk cases are kept, on both protocols.
- **Resources and prompts** (`tests/resources.rs`, `tests/prompts.rs`):
  as properties, the resource tools' exposure is the widest among the
  servers that offer resources, for any servers in any order; MCP apps
  are recognized whatever their case and spacing; `key=value`
  arguments, quoted or not, read back as written; a prompt's arguments
  are accepted exactly when none is unknown or given twice and every
  required one is there. Against the in-process server, on both
  protocols: every page of resources, templates and prompts, MCP apps'
  left out; reading text, an image and other binary; `list_changed`
  for resources and prompts; a read the connection drops under, sent
  once more; a server without the capabilities; prompts with arguments.
- **Signing in** (`tests/auth.rs`, `tests/oauth.rs`): as properties,
  every verifier of 43 to 128 unreserved characters is valid and its
  challenge is the unpadded base64url SHA-256, and any other string is
  no verifier; the callback gives the code back exactly for this
  attempt's `state`, given once, on its path, and is a mismatch for any
  other, a missing or a doubled one, even with an `error`; whatever is
  put in, signed out of and removed from the grants file, in any order,
  it holds what a map would, reads back the same, is 0600, and no
  grant's `Debug` shows a token or secret; a callback URL is accepted
  exactly when it is plain http on a loopback host with a port and no
  query, and its redirect URI keeps host, port and path; config
  round-trips with `oauth` blocks. Against a local authorization server
  and the in-process MCP server behind a bearer check, over a small
  tokio HTTP responder, the browser a GET that follows the redirect to
  the loopback: a 401 waits in `needs-auth` without asking anyone, and
  sign-in discovers, registers, exchanges with PKCE (every verifier
  checked) and connects on the next use; a token about to expire is
  refreshed first; one turned down is refreshed and the call sent
  again; a sign-out in another process waits again and the next sign-in
  reuses the client; `insufficient_scope` asks for the granted scopes
  and the new one; a configured client skips registration, sends its
  expanded secret and uses `authServerMetadataUrl`; the callback ignores
  other states and paths; the host's page shows the sign-in and its
  actions sign in and out; under a global subscriber that takes every
  level of every target, a sign-in, a refresh and calls leave no code,
  token, ID token, verifier or secret in anything it is given, though
  rmcp's sign-in debug lines reach it, and a layer behind
  `secrets_filter` gets none of them below info; and the filter clamps
  exactly those targets. The page's tree shows a server waiting and
  one signed in, its buttons, carried out through `on_action`, ask the
  host, and the host's answer opens the browser.
- **The server list, as a property:** at most 4,096 characters,
  descriptions at most 250, kept servers in order, the overflow count
  right.
- **The pools** (`tests/pool.rs`): as a property, for any old and new
  servers, `diff` keeps the unchanged servers on in both, connects the
  added and changed ones on now, and lets go of the removed, changed
  and turned-off ones that were on, and the pool keeps exactly the
  connections it says it keeps. Against in-process servers: changing
  one entry dials that server again and no other, while the old
  connection stays with whoever holds it; two repositories and the
  user's servers alone share one connection to a user server, dialed
  once. Tests assert that repository files cannot inject or override a
  server, relative working directories use separate checkout connections
  and private agent pools observe changes to grants. Listing a new
  definition must leave it disconnected.
- **Settings and editor.** Generated action sequences check the persisted
  definitions and switches against an independent model. Tests cover
  changed entries, prompt commands, authentication, disabled servers,
  resource watches and redacted errors. The rendered journeys in
  `crates/heiko/tests/mcp.rs` submit edits and recover from a failed write.
- **In the loop**, with `ScriptedModel`: direct tools are declared and
  called by the model; codemode tools are not declared and a tool calls
  them through the loop (Codemode's scripts are its own crate's
  tests); hidden tools are neither; a server that connects mid-run
  shows from the next run; a withdrawn tool fails with its message; the
  model lists and reads a direct server's resources; with only
  codemode servers the resource tools are `Nested`; without a server
  that offers resources, or only hidden ones, there are none.

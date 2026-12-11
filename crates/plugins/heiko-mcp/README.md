# heiko-mcp

The interface half of heiko's MCP plugin. It holds the `mcpServers`
configuration format, the names MCP tools get, servers' prompts as
composer commands, the Servers page and MCP tools' cards. It does not
connect to servers: that is `heiko-mcp-host`'s job. So a phone can draw
the page and the cards without linking the MCP client.

## What it provides

| Item                   | What it is                                                       |
| ---------------------- | ---------------------------------------------------------------- |
| `McpUi`                | The `UiPlugin`: Servers page, tool cards, sidebar row, commands  |
| `ui::inbox_items`      | A project's servers that ask to start, as items of its inbox     |
| `NAME`                 | The plugin's name, `heiko-mcp`                                   |
| `config`               | The `mcpServers` format, its checks, and where servers come from |
| `config::McpConfig`    | One file's servers: `parse`, `from_value`, `to_json`             |
| `config::ServerConfig` | One validated entry, with its `Transport` and `Exposure`         |
| `config::Sources`      | Every server heiko would run, merged, with errors and approvals  |
| `config::Settings`     | The page's servers, approvals, servers left for later and off    |
| `names`                | `mcp__<server>__<tool>` names: `tool_names`, `namespace`         |
| `prompts`              | Prompts as `/mcp__<server>__<prompt> key=value` commands         |
| `info`                 | What a server lists: tool `Annotations`, resources, prompts      |
| `ui::Servers`          | The page's data: `ServerRow`, `ToolRow`, `PendingRow`, ...       |
| `ui::Act`              | What a page action asks the host                                 |
| `demo`                 | Sample servers for heiko-ui's demo (feature `demo`)              |

Servers come from three places, merged in this order: the user's
`~/.config/heiko/mcp.json` (`config::USER_FILE`), the plugin's settings,
and the `.heiko/mcp.json` (`config::REPO_FILE`) of each repository of
the project. A repository's servers wait for the user's approval, given
per project.

A server that waits is an item of its project's inbox (ADR 0075): its
command, its entry whole, and two answers. Approve approves the entry
shown. Not now leaves it for later (`Act::Later`, saved under
`laterServers`): it is not approved, it leaves the inbox, and it stays
on the Servers page with its Approve. It asks again when its entry
changes. The sidebar's row is the way to the page, with no count.

## How it fits

This is the interface half (decisions 0017 and 0030). Its partner is
`heiko-mcp-host`, which connects to the servers, adds their tools to each
run, signs in with OAuth and answers the page's actions. It re-exports
`NAME` and reads `config`, `info` and `names` from here.

It builds on `heiko-ui-plugin` and `heiko-ui-kit-rune`, and draws with Rune. It
has no heiko-agent or rmcp dependency.

Used by:

- `heiko-mcp-host`, the host half;
- `heiko-plugins`, which registers `McpUi` before `CodemodeUi`, so the
  direct tools heiko-mcp adds in `start` get Luau signatures;
- `heiko-demo`, with the `demo` feature.

## Usage

Reading a config file's text:

```rust
use heiko_mcp::config::McpConfig;

let (config, errors) = McpConfig::parse(
    r#"{ "mcpServers": { "git": {
        "command": "uvx",
        "args": ["mcp-server-git"],
        "exposure": "codemode"
    } } }"#,
);
assert!(errors.is_empty());
assert_eq!(config.servers[0].name, "git");
```

An invalid entry is reported in `errors` and skipped; the others are
kept.

## Features

| Feature | What it adds                                                        |
| ------- | ------------------------------------------------------------------- |
| `demo`  | `demo::servers`, the servers heiko-ui's demo shows. Off by default. |

## Testing

```sh
cargo nextest run --release -p heiko-mcp
```

`tests/config.rs` and `tests/names.rs` are Hegel property tests: config
printing and parsing round-trips, merging is last-wins by name, `${VAR}`
expansion, tool exposure by exact name then first glob, and tool names
that are valid, distinct and independent of listing order. The
workspace's `hegel.toml` sets the case counts. Nothing needs network or
credentials.

## Further reading

- [MCP servers reference](../../../docs/reference/mcp.md)
- [0018: MCP servers and Codemode, as two plugins](../../../docs/decisions/0018-codemode-and-mcp.md)
- [0017: Plugins bring their own UI](../../../docs/decisions/0017-plugins-bring-their-ui.md)
- [0029: Every plugin's settings in a pane of their own](../../../docs/decisions/0029-every-plugins-settings-in-a-pane.md)
- [0030: Host halves are crates](../../../docs/decisions/0030-host-halves-are-crates.md)

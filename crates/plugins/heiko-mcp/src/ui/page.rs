//! The Servers page, one of a project's pages, as the board
//! `docs/design/0075/mcp.html` draws it: its head for the top bar, the
//! files the servers are read from, the repository servers that ask to
//! start, entries that were skipped, and each server as a row: its
//! state's icon, its name and how it is reached, what can be done, its
//! tools and whether it is on; and the editor for the servers the page
//! adds. A view tree (ADR 0045), the same on a computer and a phone.

use heiko_ui_data::format::counted;
use heiko_ui_plugin::{
    ViewCx,
    tree::{ButtonSize, Kind, Node, Segment, State, Tone},
};
use serde_json::{Value, json};

pub use super::model::{
    ACT,
    ADD,
    CANCEL,
    CANCEL_REMOVE,
    DETAILS,
    EDIT,
    EDITOR,
    ENABLE,
    ENTRY_INPUT,
    Editor,
    Held,
    NAME_INPUT,
    OPEN,
    REMOVE,
    REMOVING,
    Removal,
    SAVE,
    checked,
    editor_input,
    editor_key,
    hints,
    locked,
    on_action,
    reach,
    save_status_key,
    scope_label,
    servers_of,
    shorten_path,
    sign_in_line,
    state_label,
    transport_kind,
};
use super::{
    Act,
    Defined,
    McpUi,
    PendingRow,
    ServerRow,
    Servers,
    ToolRow,
    model::{capabilities_summary, first_line, has_more, origin, repo_label},
};

/// The most tools a server shows by name; the rest are counted, and
/// its details show them all.
pub const CHIPS: usize = 12;

/// The page: its head, the files, the repository servers that ask to
/// start, entries that were skipped, each server with its tools, and
/// the editor while open.
pub fn render(view: &mut ViewCx<'_, McpUi>) -> Node {
    draw(view)
}

/// Its settings pane: the servers, everywhere or in the project in
/// scope, as the page has them, inside the host's pane.
pub fn settings_pane(view: &mut ViewCx<'_, McpUi>) -> Node {
    draw(view)
}

fn draw(view: &ViewCx<'_, McpUi>) -> Node {
    let (project, servers) = servers_of(view);
    tree(project.as_deref(), servers, &Held::of(view))
}

/// The page's tree, for the servers of `project` (its id) or the user's
/// alone: one tree, on a computer and on a phone, whose rows wrap.
pub fn tree(project: Option<&str>, servers: &Servers, held: &Held) -> Node {
    let mut page = Vec::new();
    let has_any = !servers.servers.is_empty() || !servers.pending.is_empty();
    if has_any {
        page.push(summary_bar(project, servers));
    }
    if !servers.errors.is_empty() {
        page.push(Node::Card {
            children: servers.errors.iter().map(Node::problem).collect(),
        });
    }
    if !servers.pending.is_empty() {
        page.push(Node::heading("Pending approval"));
        page.extend(servers.pending.iter().map(|row| pending(project, row)));
    }
    if !has_any {
        page.push(empty_state());
    } else if !servers.servers.is_empty() {
        for server in &servers.servers {
            let removing = held.removing.as_ref();
            let open = held.open.contains(&server.name);
            page.push(server_node(project, server, removing, open));
        }
    }
    if let Some(files) = config_files_section(servers) {
        page.extend(files);
    }
    if let Some(editor) = &held.editor {
        page.push(editor_card(
            held.editor_project.as_deref().or(project),
            editor,
            held,
        ));
    }
    Node::stack(page)
}

/// An action on a server's row.
fn row_button(label: &str, action: &str, args: Value) -> Node {
    Node::ghost_button(label, ButtonSize::Small, action, args)
}

/// What asking the host half for `act` sends.
fn sent(act: &Act) -> Value {
    serde_json::to_value(act).unwrap_or(Value::Null)
}

/// Top summary and action bar. The page shell already renders the
/// `"MCP servers"` title, so this bar surfaces live counts and actions
/// without repeating the heading.
fn summary_bar(project: Option<&str>, servers: &Servers) -> Node {
    let mut items = Vec::new();
    if !servers.servers.is_empty() {
        let count_text = if servers.started {
            format!(
                "{}/{} connected",
                servers.connected(),
                servers.servers.len()
            )
        } else {
            counted(servers.servers.len(), "server")
        };
        items.push(Node::num(count_text));
        let total_tools: usize =
            servers.servers.iter().map(|s| s.tools.len()).sum();
        if total_tools > 0 {
            items.push(Node::num(counted(total_tools, "tool")));
        }
        let failed = servers.failed();
        if failed > 0 {
            items.push(Node::Toned {
                text: format!("{failed} failed"),
                tone: Tone::Bad,
                mono: false,
            });
        }
        let sign_in = servers.needs_sign_in();
        if sign_in > 0 {
            let text = if sign_in == 1 {
                "1 needs sign-in".to_owned()
            } else {
                format!("{sign_in} need sign-in")
            };
            items.push(Node::Toned {
                text,
                tone: Tone::Warn,
                mono: false,
            });
        }
    }
    if !servers.pending.is_empty() {
        items.push(Node::Toned {
            text: format!("{} pending approval", servers.pending.len()),
            tone: Tone::Warn,
            mono: false,
        });
    }
    items.push(Node::Spacer);
    if !servers.started && !servers.servers.is_empty() {
        items.push(Node::button(
            "Connect now",
            Kind::Plain,
            ButtonSize::default(),
            ACT,
            sent(&Act::Reconnect {
                project: project.map(str::to_owned),
                server: None,
            }),
        ));
    }
    items.push(Node::Button {
        label: "Add a server".into(),
        action: ADD.into(),
        args: Value::Null,
        kind: Kind::Plain,
        icon: Some("plus".into()),
        size: ButtonSize::default(),
        wide: false,
    });
    Node::row(items)
}

/// Empty state card shown when no servers are configured or pending.
fn empty_state() -> Node {
    Node::Card {
        children: vec![
            Node::row([
                Node::Icon {
                    name: "plug".into(),
                    tone: Tone::Neutral,
                },
                Node::rich("**No MCP servers configured**"),
            ]),
            Node::text(
                "Connect local commands or remote HTTP endpoints to expose \
                 their tools, resources, and prompts to runs.",
            ),
            Node::row([
                Node::Button {
                    label: "Add a server".into(),
                    action: ADD.into(),
                    args: Value::Null,
                    kind: Kind::Primary,
                    icon: Some("plus".into()),
                    size: ButtonSize::Medium,
                    wide: false,
                },
                Node::quiet("Or edit ~/.config/heiko/mcp.json"),
            ]),
        ],
    }
}

/// Dedicated section listing each watched config file on its own row.
fn config_files_section(servers: &Servers) -> Option<Vec<Node>> {
    let mut rows = Vec::new();
    if let Some(path) = &servers.user_file {
        rows.push(Node::Change {
            id: Some("global".into()),
            title: shorten_path(path),
            mono: true,
            named: true,
            trailing: vec![],
            to: None,
            action: None,
            args: Value::Null,
        });
    }
    for path in &servers.repo_files {
        rows.push(Node::Change {
            id: Some(repo_label(path)),
            title: shorten_path(path),
            mono: true,
            named: true,
            trailing: vec![],
            to: None,
            action: None,
            args: Value::Null,
        });
    }
    if rows.is_empty() {
        return None;
    }
    Some(vec![
        Node::heading("Config files"),
        Node::Card { children: rows },
    ])
}

/// The editor of a server the page adds, over the page: its name, and
/// its entry as the files write it. A click outside it cancels.
fn editor_card(project: Option<&str>, editor: &Editor, held: &Held) -> Node {
    let title = match &editor.editing {
        Some(_) => "Edit server",
        None => "Add server",
    };
    let mut body = vec![
        Node::rich(
            "The entry as mcp.json writes it: `command` and `args` for \
             a program, or `url` and `headers` for HTTP; `exposure`, \
             `toolExposure`, `description`, `timeout`. `${VAR}` reads \
             heiko's environment.",
        ),
        match &editor.editing {
            Some(editing) => Node::mono(editing.clone()),
            None => Node::Input {
                id: editor_input(NAME_INPUT, project),
                placeholder: Some("linear".into()),
                multiline: false,
                submit: None,
                keep: false,
                secret: false,
                local: true,
                focus: None,
            },
        },
        Node::Input {
            id: editor_input(ENTRY_INPUT, project),
            placeholder: Some(
                "{ \"command\": \"uvx\", \"args\": [\"mcp-server-git\"] }"
                    .into(),
            ),
            multiline: true,
            submit: None,
            keep: false,
            secret: false,
            local: true,
            focus: None,
        },
    ];
    if let Some(why) = editor.problem.as_ref().or(held.save_error.as_ref()) {
        body.push(Node::problem(why));
    }
    body.push(Node::row([
        Node::ghost_button(
            "Cancel",
            ButtonSize::default(),
            CANCEL,
            Value::Null,
        ),
        if held.saving {
            Node::text("Saving…")
        } else {
            Node::primary_button(
                if held.save_error.is_some() {
                    "Retry save"
                } else {
                    "Save"
                },
                ButtonSize::default(),
                SAVE,
                Value::Null,
            )
        },
    ]));
    Node::Modal {
        title: title.into(),
        children: body,
        dismiss: Some(CANCEL.into()),
    }
}

/// Connection status text and semantic tone for a server card.
pub fn status_badge(server: &ServerRow) -> (&'static str, Tone) {
    if !server.enabled || server.state.as_deref() == Some("disabled") {
        return ("Disabled", Tone::Neutral);
    }
    match server.state.as_deref() {
        Some("connected") => ("Connected", Tone::Good),
        Some("connecting") => ("Connecting", Tone::Info),
        Some("failed") => ("Failed", Tone::Bad),
        Some(super::NEEDS_AUTH) => ("Needs sign-in", Tone::Warn),
        Some("disconnected") | Some("closed") => ("Disconnected", Tone::Warn),
        _ => ("Not started", Tone::Neutral),
    }
}

/// A repository server that asks to start: its name, repo scope,
/// transport, full entry JSON, and Approve action.
fn pending(project: Option<&str>, row: &PendingRow) -> Node {
    let mut head = vec![
        Node::Status {
            state: State::Ask,
            count: None,
            label: Some("Pending approval".into()),
        },
        Node::rich(format!("**{}**", row.name)),
    ];
    if !row.repo.is_empty() {
        head.push(pill(&row.repo));
    }
    head.push(Node::Spacer);
    head.push(Node::Pill {
        text: transport_kind(&row.transport).into(),
        mono: true,
    });

    let mut answer = vec![
        Node::quiet(
            "The project's .heiko/mcp.json starts it. It asks again if the \
             entry changes.",
        ),
        Node::Spacer,
    ];
    if let Some(project) = project {
        answer.push(Node::primary_button(
            "Approve",
            ButtonSize::Medium,
            ACT,
            sent(&Act::Approve {
                project: project.to_owned(),
                server: row.name.clone(),
                hash: row.hash.clone(),
            }),
        ));
    }
    let mut children = vec![Node::row(head)];
    if !row.transport.is_empty() {
        children.push(Node::mono(row.transport.clone()));
    }
    children.push(Node::Code {
        lang: None,
        text: super::entry_text(&row.entry),
        first_line: None,
    });
    children.push(Node::row(answer));
    Node::Card { children }
}

/// A server's state as its icon says it: connected, at work, failed,
/// asking for a sign-in, or not started.
pub fn state_of(state: Option<&str>) -> State {
    match state {
        Some("connected") => State::Met,
        Some("connecting") => State::Working,
        Some("failed") => State::Stopped,
        Some(super::NEEDS_AUTH) => State::Ask,
        _ => State::Idle,
    }
}

/// What can be done to a server, at its card's top right: connect it
/// again, edit or remove it, sign in or out. Signing in stands out.
fn server_actions(
    project: Option<&str>,
    server: &ServerRow,
    removing: Option<&Removal>,
) -> Vec<Node> {
    let (project, name) = (project.map(str::to_owned), server.name.clone());
    let waiting = server.state.as_deref() == Some(super::NEEDS_AUTH);
    let signed_in = server.auth.as_ref().is_some_and(|auth| auth.signed_in);
    let mut actions = Vec::new();
    if server.state.is_some() && server.enabled {
        actions.push(row_button(
            "Reconnect",
            ACT,
            sent(&Act::Reconnect {
                project: project.clone(),
                server: Some(name.clone()),
            }),
        ));
    }
    if server.defined == Defined::Settings {
        actions.push(row_button(
            "Edit",
            EDIT,
            json!({
                "name": name,
                "entry": server.entry.clone().unwrap_or(Value::Null),
            }),
        ));
        if let Some(target) = Removal::of(server) {
            let confirmed = removing == Some(&target);
            actions.push(row_button(
                if confirmed { "Remove it" } else { "Remove" },
                REMOVE,
                json!({ "name": name, "expected": target.expected, "confirmed": confirmed }),
            ));
            if confirmed {
                actions.push(row_button(
                    "Cancel removal",
                    CANCEL_REMOVE,
                    Value::Null,
                ));
            }
        }
    }
    if signed_in {
        actions.push(row_button(
            "Sign out",
            ACT,
            sent(&Act::SignOut {
                project: project.clone(),
                server: name.clone(),
            }),
        ));
    }
    if waiting && server.auth.is_some() {
        actions.push(Node::primary_button(
            if signed_in {
                "Sign in again"
            } else {
                "Sign in"
            },
            ButtonSize::Small,
            ACT,
            sent(&Act::SignIn {
                project,
                server: name,
            }),
        ));
    }
    actions
}

/// One configured server card: status, name, scope and exposure pills,
/// actions, transport line, optional description/sign-in/error,
/// collapsible tools and capabilities, and enable/disable footer.
fn server_node(
    project: Option<&str>,
    server: &ServerRow,
    removing: Option<&Removal>,
    open: bool,
) -> Node {
    let (status_text, status_tone) = status_badge(server);
    let mut head = vec![
        Node::Status {
            state: state_of(server.state.as_deref()),
            count: None,
            label: Some(status_text.into()),
        },
        Node::rich(format!("**{}**", server.name)),
        Node::Toned {
            text: status_text.into(),
            tone: status_tone,
            mono: false,
        },
        pill(scope_label(server)),
    ];
    if !server.exposure.is_empty() {
        head.push(pill(&server.exposure));
    }
    head.push(Node::Spacer);
    head.extend(server_actions(project, server, removing));

    let mut children = vec![Node::row(head)];
    if !server.transport.is_empty() {
        children.push(Node::row([
            Node::Pill {
                text: transport_kind(&server.transport).into(),
                mono: true,
            },
            Node::mono(server.transport.clone()),
        ]));
    }
    if let Some(description) = &server.description {
        children.push(Node::text(description.clone()));
    }
    if let Some(line) = sign_in_line(server) {
        children.push(Node::num(line));
    }
    if let Some(error) = &server.error {
        children.push(Node::toned_mono(error.clone(), Tone::Bad));
    }
    if !server.tools.is_empty() || has_more(server) {
        children.push(Node::Section {
            id: format!("mcp-server-{}", server.name),
            title: capabilities_summary(server),
            open,
            small: true,
            lead: vec![],
            children: details(server),
        });
    }
    let mut footer = vec![Node::num(origin(server))];
    footer.extend(toggle(project, server));
    children.push(Node::row(footer));

    Node::Card { children }
}

/// What turns `server` on or off at the page's level, or why it
/// cannot: where it reaches, then its two segments, the one that holds
/// raised. They stand at the end of the row they are put in.
fn toggle(project: Option<&str>, server: &ServerRow) -> Vec<Node> {
    if let Some(why) = locked(server, project.is_some()) {
        return vec![Node::Spacer, Node::quiet(why)];
    }
    let choice = |label: &str, value: bool| Segment {
        label: label.into(),
        value: Value::Bool(value),
    };
    vec![
        Node::Spacer,
        Node::quiet(reach(server, project)),
        Node::Segments {
            choices: vec![choice("Off", false), choice("On", true)],
            picked: Value::Bool(server.enabled),
            action: ENABLE.into(),
            args: json!({ "project": project, "name": server.name }),
        },
    ]
}

/// A hint, or an exposure: a word in an outline.
pub fn pill(text: &str) -> Node {
    Node::Pill {
        text: text.into(),
        mono: false,
    }
}

/// The most rows of each list a server's details show; the rest are
/// counted.
pub const LIST_ROWS: usize = 20;

/// A server's details: its tools table (name, description, exposure,
/// hints, called-as), then its resources, resource templates and prompts.
fn details(server: &ServerRow) -> Vec<Node> {
    let mut details = Vec::new();
    if !server.tools.is_empty() {
        if has_more(server) {
            details.push(Node::heading("Tools"));
        }
        details.push(Node::Table {
            head: vec![
                "Tool".into(),
                "Exposure".into(),
                "Hints".into(),
                "Called as".into(),
            ],
            rows: server.tools.iter().map(tool_row).collect(),
            widths: vec![1.5, 1., 1.5, 2.],
        });
    }
    details.extend(offers(server));
    details
}

/// One of a server's tools: its name and description, exposure, hints,
/// and the name tools call it by.
fn tool_row(tool: &ToolRow) -> Vec<Node> {
    let mut named = vec![Node::mono(tool.tool.clone())];
    if let Some(description) = &tool.description {
        named.push(Node::text(first_line(description)));
    }
    vec![
        Node::stack(named),
        pill(&tool.exposure),
        Node::row(hints(&tool.annotations).into_iter().map(pill)),
        Node::mono(tool.name.clone().unwrap_or_default()),
    ]
}

/// A server's resources, resource templates and prompts: the first
/// [`LIST_ROWS`] of each.
fn offers(server: &ServerRow) -> Vec<Node> {
    let mut offers = Vec::new();
    if !server.resources.is_empty() {
        let rows = server.resources.iter().map(|resource| {
            let mut about = vec![
                resource
                    .title
                    .clone()
                    .unwrap_or_else(|| resource.name.clone()),
            ];
            if let Some(mime) = &resource.mime_type {
                about.push(mime.clone());
            }
            listed_row(
                resource.uri.clone(),
                about.join(" · "),
                resource.description.as_deref(),
            )
        });
        offers.extend(listed("Resources", server.resources.len(), rows));
    }
    if !server.templates.is_empty() {
        let rows = server.templates.iter().map(|template| {
            listed_row(
                template.uri_template.clone(),
                template
                    .title
                    .clone()
                    .unwrap_or_else(|| template.name.clone()),
                template.description.as_deref(),
            )
        });
        offers.extend(listed(
            "Resource templates",
            server.templates.len(),
            rows,
        ));
    }
    if !server.prompts.is_empty() {
        let rows = server.prompts.iter().map(|prompt| {
            listed_row(
                format!("/{}", prompt.command),
                crate::prompts::arguments_hint(&prompt.info()),
                prompt.description.as_deref().or(prompt.title.as_deref()),
            )
        });
        offers.extend(listed("Prompts", server.prompts.len(), rows));
    }
    offers
}

/// A list under its heading, cut at [`LIST_ROWS`], with how many more
/// there are.
fn listed(
    title: &str,
    count: usize,
    rows: impl Iterator<Item = Node>,
) -> Vec<Node> {
    let mut list = vec![
        Node::heading(title),
        Node::List {
            items: rows.take(LIST_ROWS).collect(),
        },
    ];
    if count > LIST_ROWS {
        list.push(Node::num(format!("{} more", count - LIST_ROWS)));
    }
    list
}

/// One resource, template or prompt: what names it, what is said of it
/// beside, and its description's first line.
fn listed_row(name: String, beside: String, description: Option<&str>) -> Node {
    let mut line = vec![Node::mono(name)];
    if !beside.is_empty() {
        line.push(Node::mono(beside));
    }
    let mut row = vec![Node::row(line)];
    if let Some(description) = description {
        row.push(Node::text(first_line(description)));
    }
    Node::stack(row)
}

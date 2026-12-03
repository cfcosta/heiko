//! The Servers page, one of a project's pages, as the board
//! `docs/design/0075/mcp.html` draws it: its head for the top bar, the
//! files the servers are read from, the repository servers that ask to
//! start, entries that were skipped, and each server as a row: its
//! state's icon, its name and how it is reached, what can be done, its
//! tools and whether it is on; and the editor for the servers the page
//! adds. A view tree (ADR 0045), the same on a computer and a phone.

use std::collections::BTreeSet;

use heiko_ui_plugin::{
    Handle,
    ViewCx,
    tree::{ButtonSize, Kind, Node, Segment, State, Tone, draft_key},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{
    Act,
    Defined,
    McpUi,
    Off,
    PendingRow,
    Reply,
    ServerRow,
    Servers,
    ToolRow,
    server_entry,
};
use crate::info::Annotations;

/// The UI state key of the editor while it is open: an [`Editor`].
pub const EDITOR: &str = "editor";
/// The UI state key of the server whose removal waits for a second
/// click.
pub const REMOVING: &str = "removing";
/// The UI state key of the servers whose details show: their names.
pub const OPEN: &str = "open";
/// The editor's inputs: a new server's name, and its entry. Their
/// drafts are kept under [`draft_key`].
pub const NAME_INPUT: &str = "mcp-name";
pub const ENTRY_INPUT: &str = "mcp-entry";

/// Carries out the [`Act`] its arguments hold.
pub const ACT: &str = "act";
/// Turns a server on or off, as its two segments send it: `{ project,
/// name, value }`.
pub const ENABLE: &str = "enable";
/// Opens the editor on a new server.
pub const ADD: &str = "add";
/// Opens the editor on a settings server: `{ name, entry }`.
pub const EDIT: &str = "edit";
/// Closes the editor and forgets a removal asked.
pub const CANCEL: &str = "cancel";
/// Saves the server written: `{ editing, name, entry }`.
pub const SAVE: &str = "save";
/// Asks to remove a server, or removes it once asked: `{ name,
/// confirmed }`.
pub const REMOVE: &str = "remove";
/// Shows a server's details, or hides them: `{ name }`.
pub const DETAILS: &str = "details";

/// A server being added or edited.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Editor {
    /// The server being edited, or `None` for a new one.
    pub editing: Option<String>,
    /// Why Save did nothing, once pressed.
    pub problem: Option<String>,
}

/// What the host answered a prompt: its messages fill the composer; a
/// failure says why and puts the command back to fix.
pub(super) fn answered(handle: &Handle, reply: Reply) {
    match reply {
        Reply::Prompt { text } => handle.composer(text),
        Reply::PromptFailed { error, command } => {
            handle.alert("The prompt could not be had", error);
            handle.composer(command);
        }
        // The browser signs in; the host waits for it to come back.
        Reply::SignIn { url, .. } => handle.open_url(url),
    }
}

/// What the page keeps in the window's UI state: the editor, the
/// removal asked, the servers whose details show, and the editor's
/// drafts.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Held {
    pub editor: Option<Editor>,
    pub removing: Option<String>,
    pub open: BTreeSet<String>,
    pub name: String,
    pub entry: String,
}

impl Held {
    pub fn of(view: &ViewCx<'_, McpUi>) -> Self {
        let draft = |input: &str| {
            view.ui_value(&draft_key(input))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        Self {
            editor: view
                .ui_value(EDITOR)
                .and_then(|value| serde_json::from_value(value.clone()).ok()),
            removing: view
                .ui_value(REMOVING)
                .and_then(Value::as_str)
                .map(str::to_owned),
            open: view
                .ui_value(OPEN)
                .and_then(|value| serde_json::from_value(value.clone()).ok())
                .unwrap_or_default(),
            name: draft(NAME_INPUT),
            entry: draft(ENTRY_INPUT),
        }
    }
}

/// What saving the server written sends, when it reads as a server the
/// page may add: a new name the user's file does not have
/// (`user_names`) and an entry that parses. Otherwise why not. The host
/// checks again.
pub fn checked(
    editing: Option<&str>,
    name: &str,
    entry: &str,
    user_names: &BTreeSet<String>,
) -> Result<Act, String> {
    let name = editing.unwrap_or(name).trim().to_owned();
    if editing.is_none() && user_names.contains(&name) {
        return Err(format!(
            "Your file mcp.json has a server named `{name}`: edit it there, \
             or pick another name."
        ));
    }
    let entry: Value = serde_json::from_str(entry)
        .map_err(|error| format!("The entry is not JSON: {error}"))?;
    server_entry(&name, &entry)?;
    Ok(match editing {
        Some(_) => Act::Edit { name, entry },
        None => Act::Add { name, entry },
    })
}

/// What the page's buttons and switches do, in `view`: a new server
/// may not take a name of the user's file, as the page shows them now.
pub fn on_action(action: &str, args: &Value, view: &mut ViewCx<'_, McpUi>) {
    let handle = &view.handle;
    let text =
        |key: &str| args.get(key).and_then(Value::as_str).map(str::to_owned);
    match action {
        ACT => {
            if let Ok(act) = serde_json::from_value::<Act>(args.clone()) {
                handle.act(act);
            }
        }
        ENABLE => {
            let (Some(name), Some(enabled)) =
                (text("name"), args.get("value").and_then(Value::as_bool))
            else {
                return;
            };
            handle.act(Act::Enable {
                project: text("project"),
                name,
                enabled,
            });
        }
        ADD => open(handle, Editor::default(), String::new()),
        EDIT => {
            let entry = args.get("entry").unwrap_or(&Value::Null);
            let entry = serde_json::to_string_pretty(entry).unwrap_or_default();
            let editor = Editor {
                editing: text("name"),
                problem: None,
            };
            open(handle, editor, entry);
        }
        CANCEL => {
            handle.set_ui(EDITOR, None);
            handle.set_ui(REMOVING, None);
        }
        SAVE => {
            let editing = text("editing");
            let (_, servers) = servers_of(view);
            match checked(
                editing.as_deref(),
                &text("name").unwrap_or_default(),
                &text("entry").unwrap_or_default(),
                &servers.user_names,
            ) {
                Ok(act) => {
                    handle.act(act);
                    handle.set_ui(EDITOR, None);
                }
                Err(problem) => {
                    let editor = Editor {
                        editing,
                        problem: Some(problem),
                    };
                    handle.set_ui(EDITOR, serde_json::to_value(editor).ok());
                }
            }
        }
        REMOVE => {
            let Some(name) = text("name") else {
                return;
            };
            if args.get("confirmed").and_then(Value::as_bool) == Some(true) {
                handle.set_ui(REMOVING, None);
                handle.act(Act::Remove { name });
            } else {
                handle.set_ui(REMOVING, Some(Value::String(name)));
            }
        }
        DETAILS => {
            let Some(name) = text("name") else {
                return;
            };
            let mut open = Held::of(view).open;
            if !open.remove(&name) {
                open.insert(name);
            }
            handle.set_ui(OPEN, (!open.is_empty()).then(|| json!(open)));
        }
        _ => {}
    }
}

/// Opens `editor`, its name empty and its entry `entry`.
fn open(handle: &Handle, editor: Editor, entry: String) {
    handle.set_ui(EDITOR, serde_json::to_value(editor).ok());
    handle.set_ui(draft_key(NAME_INPUT), None);
    handle.set_ui(
        draft_key(ENTRY_INPUT),
        (!entry.is_empty()).then_some(Value::String(entry)),
    );
}

/// The servers the page shows: those of the project whose id is in
/// `project`, or the user's alone when it names none, or one not
/// listed.
pub fn servers_of<'a>(
    view: &'a ViewCx<'_, McpUi>,
) -> (Option<String>, &'a Servers) {
    // A settings pane names the project as its scope (ADR 0029).
    match view
        .param("project")
        .or_else(|| view.scope())
        .filter(|project| !project.is_empty())
        .and_then(|project| {
            Some((project.to_owned(), view.project(project)?))
        }) {
        Some((project, servers)) => (Some(project), servers),
        None => (None, view.data),
    }
}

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
    let mut page = vec![header(project, servers)];
    let files = servers
        .user_file
        .iter()
        .chain(&servers.repo_files)
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ");
    if !files.is_empty() {
        page.push(num(files));
    }
    page.extend(servers.pending.iter().map(|row| pending(project, row)));
    page.extend(servers.errors.iter().map(|error| problem(error)));
    if servers.servers.is_empty() {
        page.push(Node::Empty {
            text:
                "No servers yet. Add one here, or in ~/.config/heiko/mcp.json."
                    .into(),
        });
    }
    for server in &servers.servers {
        let removing = held.removing.as_deref() == Some(server.name.as_str());
        let open = held.open.contains(&server.name);
        page.push(server_node(project, server, removing, open));
    }
    if let Some(editor) = &held.editor {
        page.push(editor_card(editor, held));
    }
    Node::stack(page)
}

/// A state's icon, named `label` for who cannot see it.
fn status(state: State, label: &str) -> Node {
    Node::Status {
        state,
        count: None,
        label: Some(label.into()),
    }
}

/// What went wrong, after the icon that says something did.
fn problem(text: &str) -> Node {
    Node::row([status(State::Stopped, "Failed"), Node::text(text)])
}

/// A number, or a name, that is data.
fn num(text: impl Into<String>) -> Node {
    Node::Num { text: text.into() }
}

/// A line that matters less than its neighbors.
fn quiet(text: impl Into<String>) -> Node {
    Node::Toned {
        text: text.into(),
        tone: Tone::Neutral,
        mono: false,
    }
}

fn mono(text: impl Into<String>) -> Node {
    Node::Mono { text: text.into() }
}

fn button(
    label: &str,
    kind: Kind,
    size: ButtonSize,
    action: &str,
    args: Value,
) -> Node {
    Node::Button {
        label: label.into(),
        action: action.into(),
        args,
        kind,
        icon: None,
        size,
        wide: false,
    }
}

/// An action on a server's row.
fn row_button(label: &str, action: &str, args: Value) -> Node {
    button(label, Kind::Ghost, ButtonSize::Small, action, args)
}

/// What asking the host half for `act` sends.
fn sent(act: &Act) -> Value {
    serde_json::to_value(act).unwrap_or(Value::Null)
}

/// `1 server`, `2 servers`: `one` or `many` after a count.
fn counted(count: usize, one: &str, many: &str) -> String {
    match count {
        1 => format!("1 {one}"),
        n => format!("{n} {many}"),
    }
}

/// The page's head, for the top bar: its title, and what can be done:
/// add a server, or connect them before a run does. Each server's icon
/// says its state, so the head counts none.
fn header(project: Option<&str>, servers: &Servers) -> Node {
    let mut actions = vec![Node::Button {
        label: "Add a server".into(),
        action: ADD.into(),
        args: Value::Null,
        kind: Kind::Plain,
        icon: Some("plus".into()),
        size: ButtonSize::default(),
        wide: false,
    }];
    if !servers.started && !servers.servers.is_empty() {
        actions.push(button(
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
    Node::Header {
        title: "MCP servers".into(),
        meta: vec![],
        actions,
    }
}

/// The editor of a server the page adds, over the page: its name, and
/// its entry as the files write it. A click outside it cancels.
fn editor_card(editor: &Editor, held: &Held) -> Node {
    let title = match &editor.editing {
        Some(_) => "Edit server",
        None => "Add server",
    };
    let mut body = vec![
        Node::Rich {
            text: "The entry as mcp.json writes it: `command` and `args` for \
                   a program, or `url` and `headers` for HTTP; `exposure`, \
                   `toolExposure`, `description`, `timeout`. `${VAR}` reads \
                   heiko's environment."
                .into(),
        },
        match &editor.editing {
            Some(editing) => mono(editing.clone()),
            None => Node::Input {
                id: NAME_INPUT.into(),
                placeholder: Some("linear".into()),
                multiline: false,
                submit: None,
                keep: false,
                secret: false,
                focus: None,
            },
        },
        Node::Input {
            id: ENTRY_INPUT.into(),
            placeholder: Some(
                "{ \"command\": \"uvx\", \"args\": [\"mcp-server-git\"] }"
                    .into(),
            ),
            multiline: true,
            submit: None,
            keep: false,
            secret: false,
            focus: None,
        },
    ];
    if let Some(why) = &editor.problem {
        body.push(problem(why));
    }
    body.push(Node::row([
        button(
            "Cancel",
            Kind::Ghost,
            ButtonSize::default(),
            CANCEL,
            Value::Null,
        ),
        button(
            "Save",
            Kind::Primary,
            ButtonSize::default(),
            SAVE,
            json!({
                "editing": editor.editing,
                "name": held.name,
                "entry": held.entry,
            }),
        ),
    ]));
    Node::Modal {
        title: title.into(),
        children: body,
        dismiss: Some(CANCEL.into()),
    }
}

/// A repository server that asks to start, a server's row as the
/// others are: its whole entry, then whose file starts it and, in a
/// project, the way to approve it. Approving runs what the entry says.
fn pending(project: Option<&str>, row: &PendingRow) -> Node {
    let mut answer = vec![
        quiet(format!(
            "{}'s .heiko/mcp.json starts it. It asks again if the entry \
             changes.",
            row.repo
        )),
        Node::Spacer,
    ];
    if let Some(project) = project {
        answer.push(button(
            "Approve",
            Kind::Primary,
            ButtonSize::Large,
            ACT,
            sent(&Act::Approve {
                project: project.to_owned(),
                server: row.name.clone(),
                hash: row.hash.clone(),
            }),
        ));
    }
    Node::Server {
        state: State::Ask,
        name: row.name.clone(),
        command: row.transport.clone(),
        actions: vec![],
        children: vec![
            Node::Code {
                lang: Some("json".into()),
                text: serde_json::to_string_pretty(&row.entry)
                    .unwrap_or_default(),
                first_line: None,
            },
            Node::row(answer),
        ],
    }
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

/// A state as the page says it.
pub fn state_label(state: &str) -> &str {
    match state {
        super::NEEDS_AUTH => "needs sign-in",
        other => other,
    }
}

/// Who is signed in, where, with which scopes; or what the server wants.
pub fn sign_in_line(server: &ServerRow) -> Option<String> {
    let auth = server.auth.as_ref()?;
    if !auth.signed_in {
        return auth
            .wants_scope
            .as_ref()
            .map(|scope| format!("Asks for {scope}"));
    }
    let mut parts = vec![match &auth.account {
        Some(account) => format!("Signed in as {account}"),
        None => "Signed in".to_owned(),
    }];
    if let Some(issuer) = &auth.issuer {
        parts[0].push_str(&format!(" at {issuer}"));
    }
    if !auth.scopes.is_empty() {
        parts.push(format!("scopes {}", auth.scopes.join(" ")));
    }
    if let Some(scope) = &auth.wants_scope {
        parts.push(format!("asks for {scope}"));
    }
    if auth.refreshes {
        parts.push("refreshes".to_owned());
    }
    Some(parts.join(" · "))
}

/// Where a server comes from and how its tools reach runs:
/// `settings · codemode · shared`.
fn origin(server: &ServerRow) -> String {
    let mut parts = vec![server.defined.label(), server.exposure.as_str()];
    if server.shared {
        parts.push("shared");
    }
    if per_repo(server) {
        parts.push("per repository");
    }
    parts.join(" · ")
}

/// What can be done to a server, at its row's end: see its details,
/// connect it again, edit or remove it, sign in or out. Signing in is
/// the one that stands out.
fn server_actions(
    project: Option<&str>,
    server: &ServerRow,
    removing: bool,
    open: bool,
) -> Vec<Node> {
    let (project, name) = (project.map(str::to_owned), server.name.clone());
    let waiting = server.state.as_deref() == Some(super::NEEDS_AUTH);
    let signed_in = server.auth.as_ref().is_some_and(|auth| auth.signed_in);
    let mut actions = Vec::new();
    if !server.tools.is_empty() || has_more(server) {
        actions.push(row_button(
            if open { "Hide details" } else { "Details" },
            DETAILS,
            json!({ "name": name }),
        ));
    }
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
        actions.push(row_button(
            if removing { "Remove it" } else { "Remove" },
            REMOVE,
            json!({ "name": name, "confirmed": removing }),
        ));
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
        actions.push(button(
            if signed_in {
                "Sign in again"
            } else {
                "Sign in"
            },
            Kind::Primary,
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

/// One server (the board's `.srv`): its state's icon, its name and how
/// it is reached, and what can be done; under them its description,
/// sign-in and last error, then a row of its tools with, at its end,
/// whether it is on; and, when `open`, its details (where it comes
/// from, its tools whole, resources and prompts).
fn server_node(
    project: Option<&str>,
    server: &ServerRow,
    removing: bool,
    open: bool,
) -> Node {
    let mut children = Vec::new();
    if let Some(description) = &server.description {
        children.push(Node::text(description.clone()));
    }
    if let Some(line) = sign_in_line(server) {
        children.push(num(line));
    }
    if let Some(error) = &server.error {
        children.push(Node::Toned {
            text: error.clone(),
            tone: Tone::Bad,
            mono: true,
        });
    }
    // Its tools, and at the row's end whether it is on.
    let mut last = tool_names(server);
    last.extend(toggle(project, server));
    children.push(Node::row(last));
    if open {
        children.extend(details(server));
    }
    Node::Server {
        state: state_of(server.state.as_deref()),
        name: server.name.clone(),
        command: server.transport.clone(),
        actions: server_actions(project, server, removing, open),
        children,
    }
}

/// A server's first [`CHIPS`] tools, a chip each, and the rest counted.
fn tool_names(server: &ServerRow) -> Vec<Node> {
    let more = server.tools.len().saturating_sub(CHIPS);
    let mut names: Vec<Node> = server
        .tools
        .iter()
        .take(CHIPS)
        .map(|tool| Node::Tool {
            name: tool.tool.clone(),
        })
        .collect();
    if more > 0 {
        names.push(num(format!("+{more}")));
    }
    names
}

/// Whether `server` is one of the user's that is on and runs once per
/// repository: its `cwd` is relative, or a project turned it off for
/// itself alone.
fn per_repo(server: &ServerRow) -> bool {
    !server.shared && server.defined != Defined::Repo && server.enabled
}

/// Why the page cannot turn `server` on here, when it cannot: its
/// entry turns it off, or, in a project, it is one of the user's
/// servers turned off for every project.
pub fn locked(server: &ServerRow, in_project: bool) -> Option<&'static str> {
    match server.off {
        Some(Off::Entry) => Some("off in its entry"),
        Some(Off::Everywhere) if in_project => Some("off in every project"),
        _ => None,
    }
}

/// What turning `server` on or off says, and where: in `project`, or
/// for every project on the page of the user's servers.
pub fn reach(server: &ServerRow, project: Option<&str>) -> &'static str {
    match (project, server.defined) {
        (None, _) => "Every project",
        (Some(_), Defined::Repo) => "This project",
        (Some(_), _) => "This project only",
    }
}

/// What turns `server` on or off at the page's level, or why it
/// cannot: where it reaches, then its two segments, the one that holds
/// raised. They stand at the end of the row they are put in.
fn toggle(project: Option<&str>, server: &ServerRow) -> Vec<Node> {
    if let Some(why) = locked(server, project.is_some()) {
        return vec![Node::Spacer, quiet(why)];
    }
    let choice = |label: &str, value: bool| Segment {
        label: label.into(),
        value: Value::Bool(value),
    };
    vec![
        Node::Spacer,
        quiet(reach(server, project)),
        Node::Segments {
            choices: vec![choice("Off", false), choice("On", true)],
            picked: Value::Bool(server.enabled),
            action: ENABLE.into(),
            args: json!({ "project": project, "name": server.name }),
        },
    ]
}

/// What a tool's hints say, as pills: read-only, destructive,
/// idempotent, open world. A hint the tool did not give says nothing.
pub fn hints(annotations: &Annotations) -> Vec<&'static str> {
    let mut hints = Vec::new();
    if annotations.read_only == Some(true) {
        hints.push("read-only");
    }
    if annotations.destructive == Some(true) {
        hints.push("destructive");
    }
    if annotations.idempotent == Some(true) {
        hints.push("idempotent");
    }
    if annotations.open_world == Some(true) {
        hints.push("open world");
    }
    hints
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

/// Whether the server offers resources, templates or prompts.
fn has_more(server: &ServerRow) -> bool {
    !server.resources.is_empty()
        || !server.templates.is_empty()
        || !server.prompts.is_empty()
}

/// A description's first line.
fn first_line(text: &str) -> String {
    text.lines().next().unwrap_or_default().to_owned()
}

/// A server's details: where it comes from and how much it has, its
/// tools whole, then its resources, resource templates and prompts.
fn details(server: &ServerRow) -> Vec<Node> {
    let mut counts = vec![
        num(origin(server)),
        num(counted(server.tools.len(), "tool", "tools")),
    ];
    let mut count = |count: usize, one: &str, many: &str| {
        if count > 0 {
            counts.push(num(counted(count, one, many)));
        }
    };
    count(server.resources.len(), "resource", "resources");
    count(server.templates.len(), "template", "templates");
    count(server.prompts.len(), "prompt", "prompts");
    let mut details = vec![Node::row(counts)];
    if !server.tools.is_empty() {
        details.push(Node::Heading {
            text: "Tools".into(),
        });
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
    let mut named = vec![mono(tool.tool.clone())];
    if let Some(description) = &tool.description {
        named.push(Node::text(first_line(description)));
    }
    vec![
        Node::stack(named),
        pill(&tool.exposure),
        Node::row(hints(&tool.annotations).into_iter().map(pill)),
        mono(tool.name.clone().unwrap_or_default()),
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
        Node::Heading { text: title.into() },
        Node::List {
            items: rows.take(LIST_ROWS).collect(),
        },
    ];
    if count > LIST_ROWS {
        list.push(num(format!("{} more", count - LIST_ROWS)));
    }
    list
}

/// One resource, template or prompt: what names it, what is said of it
/// beside, and its description's first line.
fn listed_row(name: String, beside: String, description: Option<&str>) -> Node {
    let mut line = vec![mono(name)];
    if !beside.is_empty() {
        line.push(mono(beside));
    }
    let mut row = vec![Node::row(line)];
    if let Some(description) = description {
        row.push(Node::text(first_line(description)));
    }
    Node::stack(row)
}

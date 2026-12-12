//! The Servers page, one of a project's pages, as the board
//! `docs/design/0075/mcp.html` draws it: its head for the top bar, the
//! files the servers are read from, the repository servers that ask to
//! start, entries that were skipped, and each server as a row: its
//! state's icon, its name and how it is reached, what can be done, its
//! tools and whether it is on; and the editor for the servers the page
//! adds. A view tree (ADR 0045), the same on a computer and a phone.

use std::collections::BTreeSet;

use heiko_ui_data::format::counted;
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
use crate::{config::entry_hash, info::Annotations};

/// The UI state key of the editor while it is open: an [`Editor`].
pub const EDITOR: &str = "editor";
/// The window-local key of the pending removal.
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
/// Arms or confirms removal of one server definition.
pub const REMOVE: &str = "remove";
pub const CANCEL_REMOVE: &str = "cancel-remove";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Removal {
    pub name: String,
    pub expected: String,
}

impl Removal {
    fn of(server: &ServerRow) -> Option<Self> {
        let entry = server
            .entry
            .as_ref()
            .filter(|_| server.defined == Defined::Settings)?;
        Some(Self {
            name: server.name.clone(),
            expected: entry_hash(entry),
        })
    }
}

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

fn editor_scope<'a>(view: &'a ViewCx<'_, McpUi>) -> Option<&'a str> {
    view.param("project")
        .or_else(|| view.scope())
        .filter(|scope| !scope.is_empty())
}

fn scope_key(key: &str, project: Option<&str>) -> String {
    match project {
        Some(project) => format!("{key}.project.{project}"),
        None => format!("{key}.global"),
    }
}

pub fn editor_key(project: Option<&str>) -> String {
    scope_key(EDITOR, project)
}

pub fn editor_input(input: &str, project: Option<&str>) -> String {
    scope_key(input, project)
}

pub fn save_status_key(project: Option<&str>) -> String {
    scope_key("editor-save", project)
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
    pub removing: Option<Removal>,
    pub open: BTreeSet<String>,
    pub name: String,
    pub entry: String,
    pub saving: bool,
    pub save_error: Option<String>,
    pub editor_project: Option<String>,
}

impl Held {
    pub fn of(view: &ViewCx<'_, McpUi>) -> Self {
        let project = editor_scope(view);
        let draft = |input: &str| {
            view.ui_value(&draft_key(&editor_input(input, project)))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        let status = view.ui_value(&save_status_key(project));
        Self {
            editor: view
                .ui_value(&editor_key(project))
                .and_then(|value| serde_json::from_value(value.clone()).ok()),
            removing: view
                .transient_ui_value(&scope_key(REMOVING, project))
                .and_then(|value| serde_json::from_value(value.clone()).ok()),
            open: view
                .ui_value(OPEN)
                .and_then(|value| serde_json::from_value(value.clone()).ok())
                .unwrap_or_default(),
            name: draft(NAME_INPUT),
            entry: draft(ENTRY_INPUT),
            saving: status
                .and_then(|value| value["pending"].as_bool())
                .unwrap_or(false),
            editor_project: project.map(str::to_owned),
            save_error: status
                .and_then(|value| value["error"].as_str())
                .map(str::to_owned),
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
            if let Ok(act) = serde_json::from_value::<Act>(args.clone())
                && !matches!(act, Act::Remove { .. })
            {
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
        ADD | EDIT => {
            let project = editor_scope(view);
            let held = Held::of(view);
            if held.editor.is_some() {
                return;
            }
            let (editor, entry) = if action == EDIT {
                let entry = super::entry_text(
                    args.get("entry").unwrap_or(&Value::Null),
                );
                (
                    Editor {
                        editing: text("name"),
                        problem: None,
                    },
                    entry,
                )
            } else {
                (Editor::default(), String::new())
            };
            handle.set_transient_ui(scope_key(REMOVING, project), None);
            open(handle, project, editor, entry);
        }
        CANCEL => {
            let project = editor_scope(view);
            handle.set_local_ui(editor_key(project), None);
            for input in [NAME_INPUT, ENTRY_INPUT] {
                handle.set_local_ui(
                    draft_key(&editor_input(input, project)),
                    None,
                );
            }
            if !Held::of(view).saving {
                handle.set_local_ui(save_status_key(project), None);
            }
            handle.set_transient_ui(scope_key(REMOVING, project), None);
        }
        SAVE => {
            let held = Held::of(view);
            if held.saving {
                return;
            }
            let Some(mut editor) = held.editor else {
                return;
            };
            let (_, servers) = servers_of(view);
            let project = editor_scope(view);
            let key = editor_key(project);
            match checked(
                editor.editing.as_deref(),
                &held.name,
                &held.entry,
                &servers.user_names,
            ) {
                Ok(act) => {
                    if editor.problem.take().is_some() {
                        handle.set_local_ui(
                            &key,
                            serde_json::to_value(editor).ok(),
                        );
                    }
                    handle.save_ui(
                        act,
                        key,
                        [NAME_INPUT, ENTRY_INPUT]
                            .into_iter()
                            .map(|input| {
                                draft_key(&editor_input(input, project))
                            })
                            .collect(),
                        save_status_key(project),
                    );
                }
                Err(problem) => {
                    editor.problem = Some(problem);
                    handle.set_local_ui(key, serde_json::to_value(editor).ok());
                }
            }
        }
        CANCEL_REMOVE => {
            handle.set_transient_ui(
                scope_key(REMOVING, editor_scope(view)),
                None,
            );
        }
        REMOVE => {
            let key = scope_key(REMOVING, editor_scope(view));
            let held = Held::of(view);
            let Ok(target) = serde_json::from_value::<Removal>(args.clone())
            else {
                return;
            };
            let (_, servers) = servers_of(view);
            let current = servers
                .servers
                .iter()
                .filter(|row| row.name == target.name)
                .find_map(Removal::of);
            if held.editor.is_some() || current.as_ref() != Some(&target) {
                handle.set_transient_ui(key, None);
                return;
            }
            if args.get("confirmed").and_then(Value::as_bool) == Some(true) {
                handle.set_transient_ui(key, None);
                if held.removing.as_ref() == Some(&target) {
                    handle.act(Act::Remove {
                        name: target.name,
                        expected: target.expected,
                    });
                }
            } else {
                handle.set_transient_ui(key, serde_json::to_value(target).ok());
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
fn open(handle: &Handle, project: Option<&str>, editor: Editor, entry: String) {
    handle.set_local_ui(editor_key(project), serde_json::to_value(editor).ok());
    handle.set_local_ui(
        draft_key(&editor_input(NAME_INPUT, project)),
        Some(Value::String(String::new())),
    );
    handle.set_local_ui(
        draft_key(&editor_input(ENTRY_INPUT, project)),
        Some(Value::String(entry)),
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
        .and_then(|project| Some((project.to_owned(), view.project(project)?)))
    {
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

/// Shortens `/home/<user>/...` or `/Users/<user>/...` to `~/...` purely
/// and deterministically without reading host environment variables.
pub fn shorten_path(path: &str) -> String {
    for prefix in ["/home/", "/Users/"] {
        if let Some(rest) = path.strip_prefix(prefix) {
            return match rest.split_once('/') {
                Some((_, tail)) if !tail.is_empty() => format!("~/{tail}"),
                _ => "~".to_owned(),
            };
        }
    }
    path.to_owned()
}

/// Extracts the repository directory name from a `.heiko/mcp.json` path.
fn repo_label(path: &str) -> String {
    let trimmed = path
        .strip_suffix("/.heiko/mcp.json")
        .or_else(|| path.strip_suffix("\\.heiko\\mcp.json"));
    if let Some(dir) = trimmed
        && let Some(name) = dir.rsplit(['/', '\\']).next()
        && !name.is_empty()
    {
        return name.to_owned();
    }
    "repo".to_owned()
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

/// Classifies a server transport string as `"http"` or `"stdio"`.
pub fn transport_kind(transport: &str) -> &'static str {
    if transport.starts_with("http://") || transport.starts_with("https://") {
        "http"
    } else {
        "stdio"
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

/// Scope pill label for a server: its repository name or `"global"`.
pub fn scope_label(server: &ServerRow) -> &str {
    if let Some(repo) = server.repo.as_deref().filter(|r| !r.is_empty()) {
        repo
    } else if server.defined == Defined::Repo {
        "repo"
    } else {
        "global"
    }
}

/// Summary label for a server's collapsible tools/capabilities section.
fn capabilities_summary(server: &ServerRow) -> String {
    let mut parts = Vec::new();
    if !server.tools.is_empty() {
        parts.push(counted(server.tools.len(), "tool"));
    }
    if !server.resources.is_empty() {
        parts.push(counted(server.resources.len(), "resource"));
    }
    if !server.templates.is_empty() {
        parts.push(counted(server.templates.len(), "template"));
    }
    if !server.prompts.is_empty() {
        parts.push(counted(server.prompts.len(), "prompt"));
    }
    parts.join(" · ")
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

/// Where a server comes from and whether its connection is shared:
/// `settings · shared` or `user file · per repository`.
fn origin(server: &ServerRow) -> String {
    let mut parts = vec![server.defined.label()];
    if server.shared {
        parts.push("shared");
    }
    if per_repo(server) {
        parts.push("per repository");
    }
    parts.join(" · ")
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

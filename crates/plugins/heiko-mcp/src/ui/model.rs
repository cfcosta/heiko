//! Pure UI model and state logic for `heiko-mcp`, separated from `Node`
//! and `Step` layout rendering (`page` and `card`).

use std::collections::BTreeSet;

use heiko_ui_data::format::counted;
use heiko_ui_plugin::{CallData, Handle, ViewCx, tree::draft_key};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{
    Act,
    Defined,
    McpUi,
    Off,
    Reply,
    ServerRow,
    Servers,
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
/// Shows a server's details, or hides them: `{ name }`.
pub const DETAILS: &str = "details";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Removal {
    pub name: String,
    pub expected: String,
}

impl Removal {
    pub(super) fn of(server: &ServerRow) -> Option<Self> {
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
pub(super) fn repo_label(path: &str) -> String {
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

/// Classifies a server transport string as `"http"` or `"stdio"`.
pub fn transport_kind(transport: &str) -> &'static str {
    if transport.starts_with("http://") || transport.starts_with("https://") {
        "http"
    } else {
        "stdio"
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
pub(super) fn capabilities_summary(server: &ServerRow) -> String {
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
pub(super) fn origin(server: &ServerRow) -> String {
    let mut parts = vec![server.defined.label()];
    if server.shared {
        parts.push("shared");
    }
    if per_repo(server) {
        parts.push("per repository");
    }
    parts.join(" · ")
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

/// Whether the server offers resources, templates or prompts.
pub(super) fn has_more(server: &ServerRow) -> bool {
    !server.resources.is_empty()
        || !server.templates.is_empty()
        || !server.prompts.is_empty()
}

/// A description's first line.
pub(super) fn first_line(text: &str) -> String {
    text.lines().next().unwrap_or_default().to_owned()
}

/// What a card shows of a call to an MCP tool.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Shown {
    pub server: Option<String>,
    pub tool: Option<String>,
    pub annotations: Annotations,
    /// The result's structured content, pretty.
    pub structured: Option<String>,
    /// The result's text, when it has no structured content.
    pub text: Option<String>,
    /// The first line of the result, when the call failed.
    pub failed: Option<String>,
}

/// What the card of `data` shows: from the result's details once the
/// call ended, else from what the project's servers list
/// (`listed`: server, tool and hints), so a call going on names its
/// server too.
pub fn shown(
    data: &CallData,
    listed: Option<(String, String, Annotations)>,
) -> Shown {
    let details = data.result.as_ref().and_then(|r| r.details.as_ref());
    let field = |key: &str| {
        details
            .and_then(|details| details.get(key))
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    let (listed_server, listed_tool, listed_hints) = match listed {
        Some((server, tool, hints)) => (Some(server), Some(tool), Some(hints)),
        None => (None, None, None),
    };
    let annotations = details
        .and_then(|details| details.get("annotations"))
        .and_then(|value| serde_json::from_value(value.clone()).ok())
        .or(listed_hints)
        .unwrap_or_default();
    let structured = details
        .and_then(|details| details.get("structuredContent"))
        .map(|value| serde_json::to_string_pretty(value).unwrap_or_default());
    let result = data.result.as_ref();
    Shown {
        server: field("server").or(listed_server),
        tool: field("tool").or(listed_tool),
        annotations,
        text: result
            .filter(|_| structured.is_none())
            .map(|result| result.text.clone())
            .filter(|text| !text.is_empty()),
        structured,
        failed: result.filter(|result| result.error).map(|result| {
            result.text.lines().next().unwrap_or_default().to_owned()
        }),
    }
}

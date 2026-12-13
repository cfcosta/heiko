//! Action routing for Luau plugin trees, kernel actions, and management pages.

use heiko_agent::tool::RunId;
use heiko_ui_plugin::{Handle, RunInfo, ViewCx, tree::draft_key};
use serde_json::{Value, json};

use super::{
    COMMAND,
    LuauPluginsUi,
    State,
    embed::{PAGE_PARAM, PROJECT_PARAM},
    pages::{app_page_link, project_page_link},
};
use crate::{Act, Declaration};

/// The page's own actions: write a plugin, allow a waiting version
/// (`{ plugin }`), toggle enabled (`{ plugin, enabled }`), fork or revert a
/// built-in (`{ plugin }`), open a chat (`{ run }`), show an entry's
/// settings for a scope (`{ entry, value }`, a project's id or empty).
pub(super) const WRITE: &str = "write";
pub(super) const ALLOW: &str = "allow";
pub(super) const SET_ENABLED: &str = "set-enabled";
pub(super) const FORK_BUILT_IN: &str = "fork-built-in";
pub(super) const REVERT_BUILT_IN: &str = "revert-built-in";
pub(super) const OPEN_RUN: &str = "open-run";
pub(super) const SCOPE_TO: &str = "scope-to";

/// Carries out `plugin`'s own `action` with `args`, on its state in
/// `run`; outside a run there is no state to act on.
/// An input's `submit` that sends the composer, as Enter there would.
pub(super) const SUBMIT: &str = "heiko.submit";

/// What a Luau tree's action starting with `heiko.` asks of the interface,
/// on `run`, the run the tree is drawn in or its page shows: whether it
/// was one. When `plugin` is `Some((declaration, built_in))`, privileged
/// actions are checked against the plugin's declared capabilities.
pub(super) fn kernel_action(
    action: &str,
    args: &Value,
    run: Option<&RunId>,
    plugin: Option<(&Declaration, bool)>,
    handle: &Handle,
) -> bool {
    let Some(kernel) = action.strip_prefix("heiko.") else {
        return false;
    };
    if let Some((declaration, built_in)) = plugin
        && let Err(reason) =
            crate::allows_interface_action(declaration, built_in, kernel, args)
    {
        handle.note(reason);
        return true;
    }
    let text = |key: &str| args[key].as_str().unwrap_or_default().to_owned();
    match kernel {
        // To the run going on, cutting in.
        "steer" => {
            if let Some(run) = run {
                handle.steer(run, text("text"));
            }
        }
        // The next message: to the run, or as a new one.
        "send" => handle.send(run, text("text")),
        "composer" => handle.composer(text("text")),
        // What the input `id` holds, as if the person had typed `text`:
        // a draft to edit, such as a plan put back in its editor.
        "draft" => {
            let said = text("text");
            // Its inputs' drafts are kept under the plugin's name, as
            // its trees draw them.
            let id = match plugin {
                Some((declaration, _)) => {
                    format!("{}/{}", declaration.name, text("id"))
                }
                None => text("id"),
            };
            handle.set_ui(
                draft_key(&id),
                (!said.is_empty()).then(|| said.into()),
            );
        }
        // In the project's repository `repo` names, or its first.
        "start" => {
            match args["repo"].as_str().filter(|repo| !repo.is_empty()) {
                Some(repo) => {
                    handle.start_in(text("project"), repo, text("text"));
                }
                None => handle.start(text("project"), text("text")),
            }
        }
        "alert" => handle.alert(text("title"), text("message")),
        "details" => handle.run_details(),
        "pane" => handle.open_pane(),
        // A sign-in's code to paste, the page to paste it on, and setup's
        // step done (ADR 0050, gap E).
        "copy" => {
            handle.copy(text("text"));
            // And the page to paste it on, when it says one.
            let url = text("url");
            if crate::https_host(&url).is_some() {
                handle.open_url(url);
            }
        }
        "open_url" => {
            let url = text("url");
            if crate::https_host(&url).is_some() {
                handle.open_url(url);
            }
        }
        "setup_done" => handle.setup_done(),
        "open_run" => handle.open_run(&RunId(text("run").into())),
        // Stops the run, as its Stop button does.
        "cancel" => {
            if let Some(run) = run {
                handle.cancel(run);
            }
        }
        // Enter in an input of a command's popover: what it says stays
        // its draft, which Enter would clear, and the composer is sent.
        submit if submit.starts_with("submit/") => {
            let id = &submit["submit/".len()..];
            let said = text("text");
            handle
                .set_ui(draft_key(id), (!said.is_empty()).then(|| said.into()));
            handle.request(heiko_ui_plugin::Request::Submit);
        }
        other => handle
            .note(format!("`heiko.{other}` is not one of heiko's actions")),
    }
    true
}

/// `heiko.open`, which opens one of `plugin`'s own pages: `{ page, params,
/// project }`, of the project whose id `project` is or of the app
/// without one (ADR 0050, gap L). Whether `action` was it.
pub(super) fn open_own(
    plugin: &str,
    action: &str,
    args: &Value,
    handle: &Handle,
) -> bool {
    if action != "heiko.open" {
        return false;
    }
    let page = args["page"].as_str().unwrap_or_default();
    let mut link = match args[PROJECT_PARAM]
        .as_str()
        .filter(|project| !project.is_empty())
    {
        Some(project) => project_page_link(plugin, page, project),
        None => app_page_link(plugin, page),
    };
    if let Some(params) = args["params"].as_object() {
        for (name, value) in params {
            if name == PAGE_PARAM || name == PROJECT_PARAM {
                continue;
            }
            let value = match value {
                Value::String(text) => text.clone(),
                other => other.to_string(),
            };
            link = link.param(name.clone(), value);
        }
    }
    handle.navigate(link);
    true
}

pub(super) fn luau_action(
    plugin: &str,
    action: &str,
    args: &Value,
    run: Option<(String, Option<RunAt>, State)>,
    view: &ViewCx<'_, LuauPluginsUi>,
) {
    let Some((run, at, state)) = run else {
        return;
    };
    let at = at.unwrap_or_default();
    let state = state
        .plugins
        .get(plugin)
        .map_or_else(|| json!({}), |part| part.state.clone());
    let live = view
        .run
        .filter(|info| info.id.0.as_ref() == run)
        .map_or_else(
            || {
                view.runs()
                    .iter()
                    .any(|(info, _)| info.id.0.as_ref() == run && info.live)
            },
            |info| info.live,
        );
    // What the inputs its `drafts` names hold, unless the action carries
    // its own: a form in its run's views reads them as `args.drafts`.
    let mut args = args.clone();
    if let Some(fields) = args.as_object_mut()
        && !fields.contains_key("drafts")
    {
        let drafts = super::pages::page_drafts(plugin, view);
        if !drafts.is_empty() {
            fields.insert("drafts".into(), json!(drafts));
        }
    }
    view.handle.act(Act::Action {
        plugin: plugin.to_owned(),
        action: action.to_owned(),
        args,
        run,
        project: at.project,
        repos: at.repos,
        state,
        settings: view.settings.plugins.get(plugin).cloned(),
        live,
        decide: heiko_decide::keyed(view),
    });
}

/// Where a run an action is carried out on works: its project's id, and
/// its repositories' ids, its home first.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct RunAt {
    pub project: Option<String>,
    pub repos: Vec<String>,
}

impl RunAt {
    pub(super) fn of(run: &RunInfo) -> Self {
        Self {
            project: Some(run.project.0.clone()),
            repos: run.repos.iter().map(|repo| repo.0.to_string()).collect(),
        }
    }
}

/// The newest run that drew a page for `plugin`, its state there, and
/// the page.
pub(super) fn page_run(
    plugin: &str,
    view: &ViewCx<'_, LuauPluginsUi>,
) -> Option<(RunInfo, State, Value)> {
    view.runs().into_iter().find_map(|(run, state)| {
        let page = state.plugins.get(plugin)?.view.get("page")?.clone();
        (!page.is_null()).then_some((run, state, page))
    })
}

/// Canonicalizes `path` and verifies it resides inside one of `roots`.
pub(super) fn reveal_path(
    path: &std::path::Path,
    roots: &[String],
) -> Option<std::path::PathBuf> {
    if path
        .components()
        .any(|part| part == std::path::Component::ParentDir)
    {
        return None;
    }
    let canonical = std::fs::canonicalize(path).ok()?;
    let inside = roots.iter().any(|root| {
        std::fs::canonicalize(root)
            .map(|canon_root| canonical.starts_with(&canon_root))
            .unwrap_or(false)
    });
    inside.then_some(canonical)
}

/// `heiko.reveal` of `plugin`'s page of the app: shows `args.path` in the
/// file manager, when its canonical target is inside a folder the plugin's
/// `uses.files` names.
pub(super) fn reveal(
    plugin: &str,
    args: &Value,
    view: &mut ViewCx<'_, LuauPluginsUi>,
) {
    let Some(path) = args["path"].as_str() else {
        return;
    };
    let Some(roots) = view
        .data
        .plugins
        .iter()
        .find(|entry| entry.name == plugin)
        .and_then(|entry| entry.app.as_ref())
        .map(|app| app.roots.as_slice())
    else {
        return;
    };
    if let Some(canonical) = reveal_path(std::path::Path::new(path), roots) {
        view.handle.reveal(&canonical);
    }
}

/// Carries out one of the page's own actions.
pub(super) fn page_action(handle: &Handle, action: &str, args: &Value) {
    match action {
        WRITE => handle.composer(format!("/{COMMAND} ")),
        ALLOW => {
            if let (Some(plugin), Some(digest)) =
                (args["plugin"].as_str(), args["digest"].as_str())
                && !digest.is_empty()
            {
                let grown = args["grown"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|word| word.as_str().map(str::to_owned))
                    .collect();
                handle.act(Act::Allow {
                    plugin: plugin.to_owned(),
                    digest: digest.to_owned(),
                    grown,
                });
            }
        }
        SET_ENABLED => {
            if let (Some(plugin), Some(enabled)) =
                (args["plugin"].as_str(), args["enabled"].as_bool())
            {
                handle.act(Act::SetEnabled {
                    plugin: plugin.to_owned(),
                    enabled,
                });
            }
        }
        FORK_BUILT_IN => {
            if let Some(plugin) = args["plugin"].as_str() {
                handle.act(Act::ForkBuiltIn {
                    plugin: plugin.to_owned(),
                });
            }
        }
        REVERT_BUILT_IN => {
            if let Some(plugin) = args["plugin"].as_str() {
                handle.act(Act::RevertBuiltIn {
                    plugin: plugin.to_owned(),
                });
            }
        }
        OPEN_RUN => {
            if let Some(run) = args["run"].as_str() {
                handle.open_run(&RunId(run.into()));
            }
        }
        SCOPE_TO => {
            if let Some(entry) = args["entry"].as_str() {
                let link = super::pages::entry_link(entry);
                let project =
                    args["value"].as_str().filter(|id| !id.is_empty());
                handle.navigate(match project {
                    Some(project) => {
                        link.param(heiko_ui_plugin::SCOPE, project)
                    }
                    None => link,
                });
            }
        }
        _ => {}
    }
}

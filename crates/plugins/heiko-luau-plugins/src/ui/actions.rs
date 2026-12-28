//! Action routing for Luau plugin trees, kernel actions, and management pages.

use heiko_agent::tool::RunId;
use heiko_ui_plugin::{Handle, ViewCx, tree::draft_key};
use serde_json::{Value, json};

use super::{
    COMMAND,
    LuauPluginsUi,
    pages::{app_page_link, project_page_link},
};
use crate::{Act, Declaration};

/// The page's own actions: write a plugin, toggle enabled
/// (`{ plugin, enabled }`), fork or revert a built-in (`{ plugin }`), open a
/// chat (`{ run }`), show an entry's settings for a scope (`{ entry, value }`,
/// a project's id or empty).
pub(super) const WRITE: &str = "write";
pub(super) const SET_ENABLED: &str = "set-enabled";
pub(super) const FORK_BUILT_IN: &str = "fork-built-in";
pub(super) const REVERT_BUILT_IN: &str = "revert-built-in";
pub(super) const OPEN_RUN: &str = "open-run";
pub(super) const SCOPE_TO: &str = "scope-to";

/// Carries out `plugin`'s own `action` with `args`, on its state in
/// `run`; outside a run there is no state to act on.
/// An input's `submit` that sends the composer, as Enter there would.
pub(super) const SUBMIT: &str = "heiko.submit";

/// Synthetic submit controls already carry an input key from the rendered tree.
pub(super) fn kernel_action(
    action: &str,
    args: &Value,
    run: Option<&RunId>,
    (declaration, built_in): (&Declaration, bool),
    handle: &Handle,
) -> bool {
    let Some(kernel) = action.strip_prefix("heiko.") else {
        return false;
    };
    if let Some(id) = kernel.strip_prefix("submit/") {
        let text = args["text"].as_str().unwrap_or_default();
        handle.set_ui(draft_key(id), (!text.is_empty()).then(|| text.into()));
        handle.request(heiko_ui_plugin::Request::Submit);
    } else {
        match crate::InterfaceAction::parse(declaration, built_in, kernel, args)
        {
            Ok(effect) => effect.apply(&declaration.name, run, handle),
            Err(reason) => handle.note(reason),
        }
    }
    true
}

impl crate::InterfaceAction {
    pub(super) fn apply(
        self,
        plugin: &str,
        run: Option<&RunId>,
        handle: &Handle,
    ) {
        match self {
            Self::Steer(text) => {
                if let Some(run) = run {
                    handle.send(Some(run), text);
                }
            }
            Self::Send(text) => handle.send(run, text),
            Self::Composer(text) => handle.composer(text),
            Self::Draft { id, text } => {
                handle.set_ui(
                    draft_key(&format!("{plugin}/{id}")),
                    (!text.is_empty()).then(|| text.into()),
                );
            }
            Self::Alert { title, message } => handle.alert(title, message),
            Self::Details => handle.run_details(),
            Self::Pane => handle.open_pane(),
            Self::Copy { text, url } => {
                handle.copy(text);
                if let Some(url) = url {
                    handle.open_url(url);
                }
            }
            Self::OpenUrl(url) => handle.open_url(url),
            Self::SetupDone => handle.setup_done(),
            Self::OpenRun(run) => handle.open_run(&run),
            Self::Cancel => {
                if let Some(run) = run {
                    handle.cancel(run);
                }
            }
            Self::Open {
                page,
                project,
                params,
            } => {
                let mut link = match project {
                    Some(project) => project_page_link(plugin, &page, &project),
                    None => app_page_link(plugin, &page),
                };
                for (name, value) in params {
                    link = link.param(name, value);
                }
                handle.navigate(link);
            }
        }
    }
}

pub(super) fn luau_action(
    plugin: &str,
    action: &str,
    args: &Value,
    run: Option<RunId>,
    view: &ViewCx<'_, LuauPluginsUi>,
) {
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
    });
}

/// The most recent session that drew this page.
pub(super) fn page_run(
    plugin: &str,
    view: &ViewCx<'_, LuauPluginsUi>,
) -> Option<RunId> {
    view.runs().into_iter().find_map(|(run, state)| {
        let page = state.plugins.get(plugin)?.view.get("page")?;
        (!page.is_null()).then_some(run.id)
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
        .and_then(|entry| entry.app())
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

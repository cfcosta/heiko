//! Action routing for Luau plugin trees, and kernel actions.

use heiko_agent::tool::RunId;
use heiko_ui_plugin::{Handle, Scope, ViewCx, tree::draft_key};
use serde_json::{Value, json};

use super::{
    LuauPluginsUi,
    PROJECT_PARAM,
    PageParams,
    embed::{LUAU, LUAU_APP, LUAU_OWNER},
};
use crate::{Act, Declaration};

/// An input's `submit` that sends the composer, as Enter there would.
enum Target<'a> {
    Chat(Option<&'a RunId>),
    Page(Scope),
}

pub(super) struct Click<'a> {
    target: Target<'a>,
    package: crate::ActivePackage<'a>,
    action: &'a str,
}

impl<'a> Click<'a> {
    pub(super) fn parse(
        action: &'a str,
        view: &ViewCx<'a, LuauPluginsUi>,
    ) -> Option<Self> {
        let (target, path) = if let Some(path) = action.strip_prefix(LUAU) {
            (Target::Chat(view.run.map(|run| &run.id)), path)
        } else if let Some(path) = action.strip_prefix(LUAU_APP) {
            (Target::Page(Scope::App), path)
        } else {
            let path = action.strip_prefix(LUAU_OWNER)?;
            let owner = view.param(PROJECT_PARAM)?.parse().ok()?;
            (Target::Page(Scope::Owner(owner)), path)
        };
        let (name, action) = path.split_once('/')?;
        let package = view.data.package(name)?;
        (!action.is_empty()).then_some(Self {
            target,
            package,
            action,
        })
    }

    pub(super) fn send(self, args: &Value, view: &ViewCx<'_, LuauPluginsUi>) {
        let Self {
            target,
            package,
            action,
        } = self;
        let run = match target {
            Target::Chat(run) => run,
            Target::Page(Scope::App) if action == "heiko.reveal" => {
                if let Some(app) = package.app {
                    reveal(args, &app.roots, &view.handle);
                }
                return;
            }
            Target::Page(_) => None,
        };
        let caps = (
            package.declaration,
            matches!(package.origin, crate::PluginOrigin::BuiltIn { .. }),
        );
        if kernel_action(action, args, run, caps, &view.handle) {
            return;
        }
        match target {
            Target::Chat(Some(id)) => {
                luau_action(package, action, args, Some(id.clone()), view)
            }
            Target::Chat(None) => {}
            Target::Page(scope) => {
                let mut args = args.clone();
                if matches!(scope, Scope::Owner(_))
                    && let Some(fields) = args.as_object_mut()
                {
                    fields.entry("params").or_insert_with(|| {
                        json!(PageParams::from(view.params.clone()))
                    });
                }
                let call = Act::PageAction {
                    plugin: package.name.to_owned(),
                    scope,
                    action: action.to_owned(),
                    args,
                };
                match scope {
                    Scope::App => view.handle.act(call),
                    Scope::Owner(_) => view.handle.act_for_action(call),
                }
            }
        }
    }
}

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
        if let Some((plugin, field)) = id.split_once('/')
            && plugin == declaration.name
            && !field.is_empty()
            && let Some(text) = args["text"].as_str()
        {
            handle
                .set_ui(draft_key(id), (!text.is_empty()).then(|| text.into()));
            handle.request(heiko_ui_plugin::Request::Submit);
        }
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
                scope,
                params,
            } => handle.navigate(params.link(plugin, &page, scope)),
        }
    }
}

pub(super) fn luau_action(
    package: crate::ActivePackage<'_>,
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
        let drafts = super::pages::page_drafts(package, view);
        if !drafts.is_empty() {
            fields.insert("drafts".into(), json!(drafts));
        }
    }
    view.handle.act(Act::Action {
        plugin: package.name.to_owned(),
        action: action.to_owned(),
        args,
        run,
    });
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
fn reveal(args: &Value, roots: &[String], handle: &Handle) {
    if let Some(path) = args["path"].as_str()
        && let Some(canonical) = reveal_path(std::path::Path::new(path), roots)
    {
        handle.reveal(&canonical);
    }
}

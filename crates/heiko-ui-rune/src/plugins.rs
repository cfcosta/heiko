//! Plugin contribution evaluation, tree rendering, and action dispatch for
//! Heiko's Rune frontend over [`HeadlessWorkspace`] and
//! [`heiko_ui_tree_rune::Draw`].

use std::{
    cell::RefCell,
    collections::BTreeMap,
    rc::Rc,
    time::{SystemTime, UNIX_EPOCH},
};

use heiko_ui_client::operation::OperationId;
use heiko_ui_data::theme::Palette;
use heiko_ui_kit_rune::theme::{Theme, Type, text_style};
use heiko_ui_plugin::{
    CardInfo,
    Env,
    ErasedPlugin,
    Handle,
    Link,
    PluginValue,
    Point,
    PointCx,
    ProjectId,
    Request,
    RunInfo,
    points::{self, AtSetup, SetupView},
    tree::{Act, Node},
};
use heiko_ui_state::{
    models::{Effort, ModelChoice},
    plugins::{Origin, intern, registry},
    route::Route,
    setup::SetupStep,
    view::RunView,
    workspace::{WorkspaceEvent, headless::PluginSetupStep},
};
use heiko_ui_tree_rune::{Draw, InputSpec};
use rune::{El, TextEdit, edit_access, text_input};
use serde_json::Value;

use crate::state::{DesktopAction, RuneShellState};

/// Key of a plugin input's local edit buffer in
/// [`RuneShellState::plugin_inputs`]. Secret inputs live under a `secret:`
/// namespace so [`with_plugin`] never projects them into the plugin's
/// `ui_state`, and remote Class A deltas for the plain key never reach them.
pub fn plugin_input_key(plugin: &str, key: &str, secret: bool) -> String {
    if secret {
        format!("{plugin}:secret:{key}")
    } else {
        format!("{plugin}:{key}")
    }
}

/// The `ui_state` key a buffered plugin input projects to, if any: only
/// non-secret `.draft` inputs of `plugin`.
fn projected_draft_key<'a>(
    plugin: &str,
    field_key: &'a str,
) -> Option<&'a str> {
    field_key
        .strip_prefix(plugin)
        .and_then(|rest| rest.strip_prefix(':'))
        .filter(|key| key.ends_with(".draft") && !key.starts_with("secret:"))
}

fn now_nanos() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0)
}

/// Evaluates `f` with a plugin [`Env`] built from `state`'s underlying
/// [`HeadlessWorkspace`], returning both `f`'s result and any queued plugin
/// [`Request`]s.
pub fn with_plugin<R>(
    state: &RuneShellState,
    plugin: &dyn ErasedPlugin,
    run: Option<&RunView>,
    params: &BTreeMap<String, String>,
    f: impl FnOnce(&dyn ErasedPlugin, Env<'_>) -> R,
) -> (R, Vec<(&'static str, Request)>) {
    let requests: Rc<RefCell<Vec<(&'static str, Request)>>> = Rc::default();
    let sink_buf = Rc::clone(&requests);
    let handle = Handle::new(
        plugin.name(),
        Rc::new(move |who, req| {
            sink_buf.borrow_mut().push((who, req));
        }),
    );
    let out = with_plugin_handle(state, plugin, run, params, handle, f);
    let drained = requests.borrow_mut().drain(..).collect();
    (out, drained)
}

fn with_plugin_handle<R>(
    state: &RuneShellState,
    plugin: &dyn ErasedPlugin,
    run: Option<&RunView>,
    params: &BTreeMap<String, String>,
    handle: Handle,
    f: impl FnOnce(&dyn ErasedPlugin, Env<'_>) -> R,
) -> R {
    let compact = state.is_compact();
    let width = state.screen_width();
    state.with_workspace(|ws| {
        let name = plugin.name();
        let info = run.map(RunView::info);
        let (no_state, no_data, no_settings): (
            PluginValue,
            PluginValue,
            PluginValue,
        ) = Default::default();
        let run_state = run.and_then(|r| r.plugin_states.get(name));
        let data = ws.synced.catalog.plugin_data.get(name).unwrap_or(&no_data);
        let scope = params.get(heiko_ui_plugin::SCOPE).map(String::as_str);
        let settings = ws
            .synced
            .catalog
            .settings_in(name, scope)
            .unwrap_or(&no_settings);
        let projects: BTreeMap<String, &PluginValue> = ws
            .synced
            .catalog
            .projects
            .iter()
            .filter(|project| !project.hidden)
            .filter_map(|project| {
                Some((project.id.0.clone(), project.plugins.get(name)?))
            })
            .collect();
        let runs = || -> Vec<(RunInfo, PluginValue)> {
            ws.synced
                .runs
                .iter()
                .map(|r| {
                    (
                        r.info(),
                        r.plugin_states.get(name).cloned().unwrap_or_default(),
                    )
                })
                .collect()
        };
        let cards = |id: &heiko_agent::tool::RunId| -> Vec<CardInfo> {
            ws.synced
                .runs
                .iter()
                .find(|r| &r.id == id)
                .map(RunView::cards)
                .unwrap_or_default()
        };
        let mut ui_state = ws.synced.ui_state.of(name).clone();
        if let Some(local) = state.local_plugin_ui.get(name) {
            ui_state.extend(local.clone());
        }
        for (field_key, edit) in &state.plugin_inputs {
            if let Some(key) = projected_draft_key(name, field_key) {
                ui_state
                    .insert(key.to_owned(), Value::String(edit.text.clone()));
            }
        }
        let mut transient_ui = state
            .transient_plugin_ui
            .get(name)
            .cloned()
            .unwrap_or_default();
        if let Some(page_ui) = state.page_plugin_ui.get(name) {
            transient_ui.extend(page_ui.clone());
        }
        let env = Env {
            state: run_state.or(run.map(|_| &no_state)),
            data,
            settings,
            projects: &projects,
            run: info.as_ref(),
            params,
            compact,
            width,
            handle,
            runs: &runs,
            cards: &cards,
            others: &ws.synced.catalog.plugin_data,
            ui_state: &ui_state,
            transient_ui: &transient_ui,
        };
        f(plugin, env)
    })
}

/// Evaluates all registered plugins that contribute at `point` for context `at`,
/// sorted by contribution order then registry order.
pub fn contributions_by<Cx: PointCx, Out: 'static>(
    state: &RuneShellState,
    point: Point<Cx, Out>,
    at: &Cx,
) -> Vec<(&'static str, Out)> {
    let run_id = at.run().map(|r| r.id.clone());
    let run_view = run_id.as_ref().and_then(|id| {
        state.with_workspace(|ws| {
            ws.synced.runs.iter().find(|r| &r.id == id).cloned()
        })
    });
    let empty_params = BTreeMap::new();
    let mut entries: Vec<(i32, usize, &'static str, Out)> = Vec::new();
    for (reg_idx, plugin) in registry().plugins().enumerate() {
        let name = plugin.name();
        let (raw, _reqs) = with_plugin(
            state,
            plugin.as_ref(),
            run_view.as_ref(),
            &empty_params,
            |p, env| p.contribute(point.name, at, env),
        );
        for (order, boxed) in raw {
            if let Ok(typed) = boxed.downcast::<Out>() {
                entries.push((order, reg_idx, name, *typed));
            }
        }
    }
    entries.sort_by_key(|(order, reg_idx, _, _)| (*order, *reg_idx));
    entries
        .into_iter()
        .map(|(_, _, name, out)| (name, out))
        .collect()
}

/// All `points::SETUP` plugin contributions for the current workspace setup.
pub fn plugin_setup_steps(
    state: &RuneShellState,
) -> Vec<(SetupStep, SetupView)> {
    let picked = state.with_workspace(|ws| ws.setup.picked());
    let at = AtSetup { repos: picked };
    contributions_by(state, points::SETUP, &at)
        .into_iter()
        .map(|(plugin, view)| {
            let step = SetupStep::Plugin {
                plugin,
                step: view.step,
            };
            (step, view)
        })
        .collect()
}

/// Metadata-only projection of [`plugin_setup_steps`] for [`HeadlessWorkspace`]
/// onboarding transitions.
pub fn plugin_setup_meta(state: &RuneShellState) -> Vec<PluginSetupStep> {
    plugin_setup_steps(state)
        .into_iter()
        .map(|(step, view)| PluginSetupStep {
            step,
            title: view.title,
            at: view.at,
            disabled: view.disabled.is_some(),
        })
        .collect()
}

/// Renders a plugin [`Node`] tree into a Rune [`El`] with live `UiState`,
/// action dispatch, and interactive text inputs wired to [`RuneShellState`].
pub fn plugin_tree(
    state: &RuneShellState,
    plugin: &'static str,
    id: &str,
    node: &Node,
    origin: Origin,
    width: f32,
) -> El {
    plugin_tree_with_modals(state, plugin, id, node, origin, width, None)
}

pub(crate) fn plugin_tree_with_modals(
    state: &RuneShellState,
    plugin: &'static str,
    id: &str,
    node: &Node,
    origin: Origin,
    width: f32,
    mount: Option<&dyn Fn(El)>,
) -> El {
    draw_plugin_tree(state, plugin, id, node, origin, width, mount, None)
}

pub(crate) struct TreeScope {
    pub permits: Rc<dyn Fn(&RuneShellState) -> bool>,
    pub fetch_prefix: String,
    pub setup_scope: Option<String>,
}

pub(crate) fn plugin_tree_scoped(
    state: &RuneShellState,
    plugin: &'static str,
    id: &str,
    node: &Node,
    origin: Origin,
    width: f32,
    mount: Option<&dyn Fn(El)>,
    scope: TreeScope,
) -> El {
    draw_plugin_tree(state, plugin, id, node, origin, width, mount, Some(scope))
}

fn draw_plugin_tree(
    state: &RuneShellState,
    plugin: &'static str,
    id: &str,
    node: &Node,
    origin: Origin,
    width: f32,
    mount: Option<&dyn Fn(El)>,
    scope: Option<TreeScope>,
) -> El {
    let palette = &Palette::HEIKO;
    let mut ui_snapshot =
        state.with_workspace(|ws| ws.synced.ui_state.of(plugin).clone());
    if let Some(local) = state.local_plugin_ui.get(plugin) {
        ui_snapshot.extend(local.clone());
    }
    let compact = state.is_compact();
    let window = if state.phone_preview {
        (390.0, 844.0)
    } else {
        state.window_size
    };
    let permits = scope.as_ref().map(|scope| scope.permits.clone());
    let setup_scope =
        scope.as_ref().and_then(|scope| scope.setup_scope.clone());
    let on_act = {
        let origin = origin.clone();
        let permits = permits.clone();
        let setup_scope = setup_scope.clone();
        Rc::new(move |s: &mut RuneShellState, act: Act| {
            if permits.as_ref().is_none_or(|allows| allows(s)) {
                let before = s.pending_workspace_events.len();
                match act {
                    Act::Navigate(link) => {
                        apply_plugin_request(
                            s,
                            plugin,
                            Request::Navigate(link),
                        );
                    }
                    Act::Ui { key, value } => {
                        apply_plugin_request(
                            s,
                            plugin,
                            Request::Ui { key, value },
                        );
                    }
                    Act::Plugin { action, args } => {
                        dispatch_plugin_action(
                            s, plugin, &action, &args, &origin,
                        );
                    }
                }
                stamp_setup_actions(s, before, plugin, setup_scope.as_deref());
            }
        })
    };
    let t = Theme::heiko();
    let input_hook = |spec: InputSpec<RuneShellState>| -> El {
        let secret = spec.secret;
        let shared = !secret && !spec.local;
        let mut field_key = plugin_input_key(plugin, &spec.key, secret);
        if secret && let Some(setup_scope) = setup_scope.as_ref() {
            field_key.insert_str(0, setup_scope);
        }
        let fallback_edit = if secret {
            TextEdit::new("").secure()
        } else {
            TextEdit::new(spec.draft.clone())
        };
        let edit_ref = state
            .plugin_inputs
            .get(&field_key)
            .unwrap_or(&fallback_edit);
        let seed = if secret {
            String::new()
        } else {
            spec.draft.clone()
        };
        let edit_key = field_key.clone();
        let plugin_for_edit = plugin.to_owned();
        let draft_key_for_edit = spec.key.clone();
        let on_submit = spec.on_submit.clone();
        let may_edit = permits.clone();
        let mut ti = text_input(edit_ref, text_style(Type::BODY))
            .key(format!("plugin-input-{plugin}-{}", spec.key))
            .color(t.text)
            .placeholder(spec.placeholder.clone(), t.dim)
            .w_full()
            .min_w(0.0)
            .on_edit(edit_access(move |s: &mut RuneShellState| {
                if may_edit.as_ref().is_some_and(|allows| !allows(s)) {
                    return s.client_editors.ignore();
                }
                if shared {
                    s.synced_plugin_inputs
                        .entry(edit_key.clone())
                        .or_insert_with(|| {
                            (
                                plugin_for_edit.clone(),
                                draft_key_for_edit.clone(),
                            )
                        });
                }
                s.plugin_inputs.entry(edit_key.clone()).or_insert_with(|| {
                    if secret {
                        TextEdit::new("").secure()
                    } else {
                        TextEdit::new(seed.clone())
                    }
                })
            }));

        if shared {
            let plugin_for_change = plugin.to_owned();
            let draft_key_for_change = spec.key.clone();
            let may_change = permits.clone();
            ti = ti.on_input_change(move |s: &mut RuneShellState, _tx| {
                if may_change.as_ref().is_some_and(|allows| !allows(s)) {
                    return;
                }
                s.sync_plugin_input_to_workspace(
                    &plugin_for_change,
                    &draft_key_for_change,
                );
            });
        }
        if !spec.multiline {
            ti = ti.single_line();
        }
        if let Some(submit_fn) = on_submit {
            let key = field_key.clone();
            let fallback_draft = if secret {
                String::new()
            } else {
                spec.draft.clone()
            };
            let plugin_for_submit = plugin.to_owned();
            let draft_key_for_submit = spec.key.clone();
            let keep = spec.keep;
            let may_submit = permits.clone();
            ti = ti.on_submit(move |s: &mut RuneShellState, _tx| {
                if may_submit.as_ref().is_some_and(|allows| !allows(s)) {
                    return;
                }
                let submitted = s
                    .plugin_inputs
                    .get(&key)
                    .map(|e| e.text.trim().to_owned())
                    .unwrap_or_else(|| fallback_draft.trim().to_owned());
                if !submitted.is_empty() {
                    if !keep {
                        if let Some(ed) = s.plugin_inputs.get_mut(&key) {
                            ed.clear();
                        }
                        if shared {
                            s.clear_plugin_input_draft_in_workspace(
                                &plugin_for_submit,
                                &draft_key_for_submit,
                            );
                        }
                    }
                    submit_fn(s, submitted);
                }
            });
        }
        ti
    };

    let fetched_trees = std::sync::Arc::clone(&state.fetched_trees);
    let pending_fetches = std::sync::Arc::clone(&state.pending_fetches);
    let fetch_prefix =
        scope.map(|scope| scope.fetch_prefix).unwrap_or_default();
    let fetch_hook = move |key: &str,
                           fetch: &Value|
          -> Option<Result<std::sync::Arc<Node>, String>> {
        let key = format!("{fetch_prefix}{key}");
        let cache_key = (plugin.to_owned(), key.clone());
        let mut cache = fetched_trees
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(entry) = cache.get(&cache_key) {
            return entry.clone();
        }
        cache.insert(cache_key, None);
        if let Ok(mut pending) = pending_fetches.lock() {
            pending.push((plugin.to_owned(), key, fetch.clone()));
        }
        None
    };

    let mut draw = Draw::<RuneShellState>::new(palette, id)
        .width(width)
        .window(window)
        .modal_boundary(if state.phone_preview {
            "phone-preview-frame"
        } else {
            "shell-root"
        })
        .compact(compact)
        .ui(&ui_snapshot)
        .on_act(on_act)
        .on_input(&input_hook)
        .fetches(&fetch_hook);
    if let Some(mount) = mount {
        draw = draw.mount_modal(mount);
    }
    draw.draw(node)
}

/// Evaluates `points` returning [`Node`] and renders every contribution.
pub fn drawn_point<Cx: PointCx>(
    state: &RuneShellState,
    point: Point<Cx, Node>,
    at: &Cx,
    width: f32,
) -> Vec<El> {
    let origin = Origin::at(at);
    let key = at.key();
    contributions_by(state, point, at)
        .into_iter()
        .enumerate()
        .map(|(n, (plugin, node))| {
            let id = format!("{plugin}-{}-{key}-{n}", point.name);
            plugin_tree(state, plugin, &id, &node, origin.clone(), width)
        })
        .collect()
}

/// Invokes a plugin's `on_action` locally and carries out every [`Request`] it
/// emits.
pub fn dispatch_plugin_action(
    state: &mut RuneShellState,
    plugin: &'static str,
    action: &str,
    args: &Value,
    origin: &Origin,
) {
    let Some(erased) = registry().get(plugin) else {
        return;
    };
    let run = action_run(state, origin);
    let ((), requests) = with_plugin(
        state,
        erased.as_ref(),
        run.as_ref(),
        &origin.params,
        |p, env| {
            p.on_action(action, args, env);
        },
    );
    for (by, req) in requests {
        apply_plugin_request(state, by, req);
    }
}

fn action_run(state: &RuneShellState, origin: &Origin) -> Option<RunView> {
    origin.run.as_ref().and_then(|id| {
        state.with_workspace(|ws| {
            ws.synced.runs.iter().find(|run| &run.id == id).cloned()
        })
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ActionRefusal {
    Unavailable,
    NoPrimaryAction,
    Ambiguous,
}

enum Captured {
    Untracked(&'static str, Request),
    Primary(&'static str, Value),
}

/// Dispatches the handler's explicit primary effect with the originating
/// form's native ID. Other requests keep their ordinary semantics and order.
pub(crate) fn dispatch_tracked_plugin_action(
    state: &mut RuneShellState,
    plugin: &'static str,
    action: &str,
    args: &Value,
    origin: &Origin,
    id: OperationId,
) -> Result<OperationId, ActionRefusal> {
    let erased = registry().get(plugin).ok_or(ActionRefusal::Unavailable)?;
    let run = action_run(state, origin);
    let requests: Rc<RefCell<Vec<Captured>>> = Rc::default();
    let ordinary = Rc::clone(&requests);
    let primary = Rc::clone(&requests);
    let handle = Handle::new(
        erased.name(),
        Rc::new(move |who, request| {
            ordinary
                .borrow_mut()
                .push(Captured::Untracked(who, request));
        }),
    )
    .with_action_sink(Rc::new(move |who, action| {
        primary.borrow_mut().push(Captured::Primary(who, action));
    }));
    with_plugin_handle(
        state,
        erased.as_ref(),
        run.as_ref(),
        &origin.params,
        handle,
        |plugin, env| {
            plugin.on_action(action, args, env);
        },
    );
    let requests = requests.take();
    let primary = requests
        .iter()
        .filter(|request| matches!(request, Captured::Primary(..)))
        .count();
    for request in requests {
        match request {
            Captured::Untracked(who, request) => {
                apply_plugin_request(state, who, request)
            }
            Captured::Primary(who, action) if primary == 1 => {
                queue_plugin_action(state, who, action, Some(id))
            }
            Captured::Primary(..) => {}
        }
    }
    match primary {
        0 => Err(ActionRefusal::NoPrimaryAction),
        1 => Ok(id),
        _ => Err(ActionRefusal::Ambiguous),
    }
}

fn queue_plugin_action(
    state: &mut RuneShellState,
    plugin: &str,
    action: Value,
    request: Option<OperationId>,
) {
    state
        .pending_workspace_events
        .push(WorkspaceEvent::PluginAct {
            plugin: plugin.to_owned(),
            action,
            asker: None,
            setup_scope: None,
            request: request.map(|id| id.to_string()),
        });
}

/// Delivers an asynchronous [`HostUpdate::PluginReply`] to the plugin's
/// `reply` handler and carries out every [`Request`] it emits (such as
/// copying a GitHub device code, opening an OAuth URL, or advancing setup).
pub(crate) fn dispatch_plugin_reply(
    state: &mut RuneShellState,
    plugin: &str,
    reply: Value,
    setup_scope: Option<&str>,
) {
    let Some(erased) = registry().get(plugin) else {
        return;
    };
    let requests: Rc<RefCell<Vec<(&'static str, Request)>>> = Rc::default();
    let sink_buf = Rc::clone(&requests);
    let handle = Handle::new(
        erased.name(),
        Rc::new(move |who, req| {
            sink_buf.borrow_mut().push((who, req));
        }),
    );
    erased.reply(reply, &handle);
    let drained: Vec<(&'static str, Request)> =
        requests.borrow_mut().drain(..).collect();
    let before = state.pending_workspace_events.len();
    for (by, req) in drained {
        apply_plugin_request(state, by, req);
    }
    stamp_setup_actions(state, before, plugin, setup_scope);
}

fn stamp_setup_actions(
    state: &mut RuneShellState,
    from: usize,
    provider: &str,
    scope: Option<&str>,
) {
    let Some(scope) = scope else {
        return;
    };
    for event in state.pending_workspace_events.iter_mut().skip(from) {
        if let WorkspaceEvent::PluginAct {
            setup_scope,
            plugin,
            ..
        } = event
            && plugin == provider
        {
            *setup_scope = Some(scope.to_owned());
        }
    }
}

/// Runs the active page's event handler with its current view data.
pub(crate) fn update_active_plugin_page(
    state: &mut RuneShellState,
    update: &heiko_ui_state::update::HostUpdate,
) {
    use heiko_ui_plugin::view::PageUpdate;
    use heiko_ui_state::update::HostUpdate;
    let (event, source) = match update {
        HostUpdate::Catalog(_)
        | HostUpdate::Run(_)
        | HostUpdate::Snapshot(_)
        | HostUpdate::History(_) => (PageUpdate::DataChanged, None),
        HostUpdate::PluginActionFinished {
            plugin,
            request,
            error,
        } => (
            PageUpdate::ActionFinished {
                request,
                error: error.as_deref(),
            },
            Some(plugin),
        ),
        _ => return,
    };
    let Route::Plugin {
        plugin,
        page,
        params,
    } = state.with_workspace(|ws| ws.route().clone())
    else {
        return;
    };
    if source.is_some_and(|source| source != &plugin) {
        return;
    }
    let Some(erased) = registry().get(&plugin) else {
        return;
    };
    let (_, requests) =
        with_plugin(state, erased.as_ref(), None, &params, |p, env| {
            p.page_updated(&page, event, env);
        });
    for (plugin, request) in requests {
        apply_plugin_request(state, plugin, request);
    }
}

#[derive(Clone)]
pub(crate) struct PendingPluginSave {
    request: String,
    drafts: Vec<(String, Option<Value>)>,
    status: String,
    abandoned: bool,
}

fn local_draft(
    state: &RuneShellState,
    plugin: &str,
    key: &str,
) -> Option<Value> {
    state
        .plugin_inputs
        .get(&plugin_input_key(plugin, key, false))
        .map(|edit| Value::String(edit.text.clone()))
        .or_else(|| state.local_plugin_ui.get(plugin)?.get(key).cloned())
}

fn set_local_ui(
    state: &mut RuneShellState,
    plugin: &'static str,
    key: String,
    value: Option<Value>,
) {
    if value.is_none()
        && let Some(save) = state.plugin_saves.get_mut(&(plugin, key.clone()))
    {
        save.abandoned = true;
    }
    state
        .plugin_inputs
        .remove(&plugin_input_key(plugin, &key, false));
    state
        .local_plugin_ui
        .entry(plugin)
        .or_default()
        .insert(key, value.unwrap_or(Value::Null));
}

pub(crate) fn finish_plugin_save(
    state: &mut RuneShellState,
    plugin: &str,
    request: &str,
    error: Option<&str>,
) {
    let Some(key) = state.plugin_saves.iter().find_map(|(key, save)| {
        (key.0 == plugin && save.request == request).then(|| key.clone())
    }) else {
        return;
    };
    let save = state
        .plugin_saves
        .remove(&key)
        .expect("matching plugin save");
    let (plugin, editor) = key;
    let status = (!save.abandoned)
        .then_some(error)
        .flatten()
        .map(|error| serde_json::json!({"error": error}));
    set_local_ui(state, plugin, save.status, status);
    if error.is_none()
        && !save.abandoned
        && save.drafts.iter().all(|(key, submitted)| {
            &local_draft(state, plugin, key) == submitted
        })
    {
        set_local_ui(state, plugin, editor, None);
        for (key, _) in save.drafts {
            set_local_ui(state, plugin, key, None);
        }
    }
}

/// Carries out one plugin [`Request`] on `state` and queues any resulting
/// [`WorkspaceEvent`]s for the host.
pub fn apply_plugin_request(
    state: &mut RuneShellState,
    plugin: &'static str,
    request: Request,
) {
    let now = now_nanos();
    match request {
        Request::Act(action) => {
            queue_plugin_action(state, plugin, action, None)
        }
        Request::TrackAction { action, key, data } => {
            let request = uuid::Uuid::new_v4().to_string();
            apply_plugin_request(
                state,
                plugin,
                Request::PageUi {
                    key,
                    value: Some(
                        serde_json::json!({"request": request, "data": data}),
                    ),
                },
            );
            state
                .pending_workspace_events
                .push(WorkspaceEvent::PluginAct {
                    plugin: plugin.to_owned(),
                    action,
                    asker: None,
                    setup_scope: None,
                    request: Some(request),
                });
        }
        Request::LocalUi { key, value } => {
            set_local_ui(state, plugin, key, value)
        }
        Request::PageUi { key, value } => {
            if let Some(value) = value {
                let scope = state.with_workspace(|ws| {
                    (ws.route().clone(), ws.active_project_id())
                });
                state.transient_plugin_scope = Some(scope);
                state
                    .page_plugin_ui
                    .entry(plugin)
                    .or_default()
                    .insert(key, value);
            } else if let Some(values) = state.page_plugin_ui.get_mut(plugin) {
                values.remove(&key);
                if values.is_empty() {
                    state.page_plugin_ui.remove(plugin);
                }
            }
        }
        Request::TransientUi { key, value } => {
            if let Some(value) = value {
                let (scope, settings) = state.with_workspace(|ws| {
                    (
                        (ws.route().clone(), ws.active_project_id()),
                        ws.synced.catalog.settings_in(plugin, None).cloned(),
                    )
                });
                state.transient_plugin_scope = Some(scope);
                state.transient_plugin_settings.insert(plugin, settings);
                state
                    .transient_plugin_ui
                    .entry(plugin)
                    .or_default()
                    .insert(key, value);
            } else if let Some(values) =
                state.transient_plugin_ui.get_mut(plugin)
            {
                values.remove(&key);
                if values.is_empty() {
                    state.transient_plugin_ui.remove(plugin);
                    state.transient_plugin_settings.remove(plugin);
                }
            }
        }
        Request::SaveUi {
            action,
            editor,
            drafts,
            status,
        } => {
            let key = (plugin, editor);
            if state.plugin_saves.contains_key(&key) {
                return;
            }
            let request = uuid::Uuid::new_v4().to_string();
            let drafts = drafts
                .into_iter()
                .map(|key| {
                    let value = local_draft(state, plugin, &key);
                    (key, value)
                })
                .collect();
            set_local_ui(
                state,
                plugin,
                status.clone(),
                Some(serde_json::json!({"pending": true})),
            );
            state.plugin_saves.insert(
                key,
                PendingPluginSave {
                    request: request.clone(),
                    drafts,
                    status,
                    abandoned: false,
                },
            );
            state
                .pending_workspace_events
                .push(WorkspaceEvent::PluginAct {
                    plugin: plugin.to_owned(),
                    action,
                    asker: None,
                    setup_scope: None,
                    request: Some(request),
                });
        }
        Request::Navigate(link) => {
            let route = link_to_route(state, plugin, link);
            state.navigate_workspace(route);
        }
        Request::Ui { key, value } => {
            state
                .plugin_inputs
                .remove(&plugin_input_key(plugin, &key, false));
            state
                .plugin_inputs
                .remove(&plugin_input_key(plugin, &key, true));
            let now = heiko_ui_state::class_a::now_nanos();
            state.update_workspace(|ws| {
                ((), vec![ws.set_plugin_ui(plugin, key, value, now)])
            });
        }
        Request::Settings { project, value } => {
            state.pending_workspace_events.push(
                WorkspaceEvent::PluginSettings {
                    plugin: plugin.to_owned(),
                    project,
                    settings: value,
                },
            );
        }
        Request::Record { run, body } => {
            state
                .pending_workspace_events
                .push(WorkspaceEvent::PluginRecord {
                    run,
                    plugin: plugin.to_owned(),
                    body,
                    class_a: None,
                });
        }
        Request::Steer { run, text } => {
            state.update_workspace(|ws| {
                ws.steer(run.clone(), text.clone());
                let model = default_model_for_ws(ws);
                (
                    (),
                    vec![WorkspaceEvent::Say {
                        run,
                        text,
                        model,
                        images: Vec::new(),
                        request: None,
                        class_a: None,
                    }],
                )
            });
        }
        Request::Send { run, text } => {
            state.update_workspace(|ws| {
                let model = default_model_for_ws(ws);
                let ev = match run {
                    Some(run) => WorkspaceEvent::Say {
                        run,
                        text,
                        model,
                        images: Vec::new(),
                        request: None,
                        class_a: None,
                    },
                    None => WorkspaceEvent::NewRun {
                        prompt: text,
                        model,
                        project: ws.project.clone().unwrap_or_default(),
                        images: Vec::new(),
                        issue: None,
                        request: None,
                    },
                };
                ((), vec![ev])
            });
        }
        Request::Start {
            project,
            repo: _,
            text,
        } => {
            state.update_workspace(|ws| {
                let model = default_model_for_ws(ws);
                (
                    (),
                    vec![WorkspaceEvent::NewRun {
                        prompt: text,
                        model,
                        project: ProjectId::from(project),
                        images: Vec::new(),
                        issue: None,
                        request: None,
                    }],
                )
            });
        }
        Request::Composer(text) => {
            state.put_plugin_composer_text(text);
        }
        Request::RunDetails => {
            state.inspector_open = true;
        }
        Request::OpenRun(run) => {
            state.navigate_workspace(Route::Run(run));
        }
        Request::OpenUrl(url) => {
            state.push_desktop_action(DesktopAction::OpenUrl(url));
        }
        Request::Reveal(path) => {
            // Never invoke platform file-manager APIs directly in headless
            // mode; record the typed action so the desktop host can handle it.
            state.push_desktop_action(DesktopAction::RevealPath(path));
        }
        Request::Open(path) => {
            state.push_desktop_action(DesktopAction::OpenPath(path));
        }
        Request::Cancel(run) => {
            state
                .pending_workspace_events
                .push(WorkspaceEvent::Cancel { run });
        }
        Request::SetupDone => {
            let steps = plugin_setup_meta(state);
            state.update_workspace(|ws| {
                let events = ws.plugin_setup_step_done(plugin, &steps);
                ((), events)
            });
        }
        Request::Fetch { key, action } => {
            state
                .pending_workspace_events
                .push(WorkspaceEvent::PluginFetch {
                    plugin: plugin.to_owned(),
                    key,
                    action,
                });
        }
        Request::Copy(text) => {
            if !text.is_empty() {
                state.pending_clipboard.push(text);
            }
        }
        Request::Refresh => {
            if let Ok(mut cache) = state.fetched_trees.lock() {
                cache.retain(|(p, _), _| p != plugin);
            }
            if let Ok(mut pending) = state.pending_fetches.lock() {
                pending.retain(|(p, _, _)| p != plugin);
            }
        }
        Request::Alert { .. }
        | Request::OpenPane
        | Request::Submit
        | Request::Note(_) => {
            let _ = now;
        }
    }
}

fn default_model_for_ws(
    ws: &heiko_ui_state::workspace::headless::HeadlessWorkspace,
) -> ModelChoice {
    let agent = if ws.synced.catalog.agent.is_empty() {
        "coder"
    } else {
        ws.synced.catalog.agent.as_str()
    };
    let choice = ws.synced.catalog.models.default_for(agent);
    if choice.model.is_empty() {
        ModelChoice::new(
            ws.synced
                .catalog
                .models
                .options
                .first()
                .map(|o| o.id.clone())
                .unwrap_or_default(),
            Effort::Medium,
        )
    } else {
        choice
    }
}

/// Converts a plugin [`Link`] into a workspace [`Route`], filling empty
/// `project`/`run` parameters from the current workspace context.
pub fn link_to_route(
    state: &RuneShellState,
    from_plugin: &str,
    mut link: Link,
) -> Route {
    let plugin = link.plugin.take().unwrap_or_else(|| from_plugin.to_owned());
    let plugin = intern(&plugin).to_owned();
    if let Some(proj) = link.params.get_mut("project")
        && proj.is_empty()
        && let Some(active) = state.with_workspace(|ws| ws.project.clone())
    {
        *proj = active.0;
    }
    if let Some(run_p) = link.params.get_mut("run")
        && run_p.is_empty()
        && let Some(active) =
            state.with_workspace(|ws| ws.route().run().cloned())
    {
        *run_p = active.0.to_string();
    }
    Route::Plugin {
        plugin,
        page: link.page,
        params: link.params,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_bridge_consumers_draw_and_dispatch_under_the_plugin_owner() {
        use heiko_ui_plugin::{
            Manifest,
            Registry,
            UiEvent,
            UiPlugin,
            UiState,
            ViewCx,
            tree::{ButtonSize, Kind, open_key},
        };
        use heiko_ui_state::update::HostUpdate;
        use rune::{Env, Runtime};
        use serde_json::json;

        const DERIVED_OWNER: &str = "demo";
        struct Panel(&'static str);
        impl UiPlugin for Panel {
            type State = ();
            type Data = ();
            type ProjectData = ();
            type Settings = ();

            fn name(&self) -> &'static str {
                self.0
            }
            fn declaration(&self) -> heiko_ui_plugin::Declaration {
                heiko_ui_plugin::Declaration::default()
            }
            fn manifest(&self) -> Manifest<Self> {
                Manifest::new()
            }
            fn on_action(
                &self,
                action: &str,
                args: &Value,
                view: &mut ViewCx<'_, Self>,
            ) {
                view.handle.act(json!({"action": action, "args": args}));
            }
        }
        heiko_ui_state::plugins::install_if_unset(|| {
            Registry::new()
                .with(Panel(DERIVED_OWNER))
                .with(Panel("unrelated-panel"))
        });

        let render = |state: &RuneShellState,
                      _: &mut rune::Cx<RuneShellState>| {
            let node = Node::row([
                Node::text("Plugin panel"),
                Node::Section {
                    id: "sec-1".into(),
                    title: "Details".into(),
                    open: false,
                    small: false,
                    lead: Vec::new(),
                    children: vec![
                        Node::text("Expanded body"),
                        Node::button(
                            "Run check",
                            Kind::Primary,
                            ButtonSize::Small,
                            "run_check",
                            json!({"target":"all"}),
                        ),
                    ],
                },
            ]);
            plugin_tree_with_modals(
                state,
                DERIVED_OWNER,
                "demo-sec",
                &node,
                Origin::default(),
                600.0,
                None,
            )
        };
        let mut state = RuneShellState::new_workspace(1200.0);
        let mut ui_state = UiState::default();
        ui_state.apply(&UiEvent {
            plugin: DERIVED_OWNER.into(),
            key: open_key("sec-1"),
            value: Some(json!(true)),
        });
        ui_state.apply(&UiEvent {
            plugin: "unrelated-panel".into(),
            key: open_key("sec-1"),
            value: Some(json!(false)),
        });
        state.apply_host_update(&HostUpdate::UiState(ui_state), 10);
        assert_eq!(
            state.with_workspace(|ws| ws
                .synced
                .ui_state
                .of(DERIVED_OWNER)
                .get(&open_key("sec-1"))
                .cloned()),
            Some(json!(true))
        );

        let mut runtime =
            Runtime::new(state, render, (800.0, 600.0), Env::new(true, 1.0));
        runtime.frame(0.0);
        runtime.settle_all();
        let nodes = runtime.elements();
        for text in ["Plugin panel", "Expanded body", "Run check"] {
            assert!(
                nodes
                    .iter()
                    .any(|element| element.text.as_deref() == Some(text)),
                "missing {text}"
            );
        }
        let trigger = nodes
            .iter()
            .find(|element| element.text.as_deref() == Some("Run check"))
            .unwrap();
        runtime
            .try_click(trigger.key.as_deref().unwrap_or(&trigger.path))
            .unwrap();
        runtime.frame(1.0 / 60.0);
        let events = runtime.state.take_workspace_events();
        assert!(
            matches!(events.as_slice(), [WorkspaceEvent::PluginAct { plugin, action, .. }]
            if plugin == DERIVED_OWNER && action == &json!({"action":"run_check","args":{"target":"all"}})),
            "{events:?}"
        );
    }

    #[hegel::test(test_cases = 16)]
    fn plugin_composer_keeps_project_drafts_and_submits_the_slash_command(
        tc: hegel::TestCase,
    ) {
        use hegel::generators as gs;
        use heiko_agent::tool::RunId;
        use heiko_ui_state::{
            catalog::{Catalog, Project},
            update::HostUpdate,
        };
        use rune::{Key, KeyEvent, Mods};

        use crate::{RuneScreenRunner, ShellAction, ShellRoute};

        let in_chat = tc.draw(gs::booleans());
        let existing_draft = tc.draw(gs::booleans());
        let other_project = tc.draw(gs::booleans());
        let compact = tc.draw(gs::booleans());
        let (project, other) = if other_project {
            ("beta", "alpha")
        } else {
            ("alpha", "beta")
        };
        let viewport = if compact {
            (390.0, 844.0)
        } else {
            (1440.0, 900.0)
        };
        let mut state = RuneShellState::new_workspace(viewport.0);
        state.apply_host_update(
            &HostUpdate::catalog(Catalog {
                projects: vec![
                    Project::new("alpha", "Alpha", []),
                    Project::new("beta", "Beta", []),
                ],
                ..Catalog::default()
            }),
            1,
        );
        for (id, text) in [
            (other, "Unrelated draft"),
            (project, if existing_draft { "Existing draft" } else { "" }),
        ] {
            state.apply(ShellAction::SelectProject(id.to_owned()));
            state.navigate_workspace(Route::NewRun);
            state.set_composer_text(text);
        }
        let plugin_route = Route::Plugin {
            plugin: "heiko-luau-plugins".into(),
            page: "yours".into(),
            params: BTreeMap::new(),
        };
        let chat_id = RunId("test-chat".into());
        if in_chat {
            let mut run =
                RunView::new(chat_id.clone(), "Test chat", "coder", "model");
            run.project = project.into();
            state.apply_host_update(&HostUpdate::Run(Box::new(run)), 2);
            state.navigate_workspace(Route::Run(chat_id));
            state.set_composer_text("Old chat draft");
        } else {
            state.navigate_workspace(plugin_route.clone());
        }
        let root_source = r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(_, _, _, children)
    return children.composer or children["native/new-run-composer"] or children["native/run-footer"] or ui.stack({})
end }
"#;
        let root = heiko_ui_client_luau::root::Root::load(
            heiko_ui_client_luau::Program::v1(
                heiko_ui_client::PackageId::new("plugin-composer-test-root"),
                [("client".into(), root_source.into())].into(),
            ),
            "client".into(),
        )
        .unwrap();
        state.install_local_root(root).unwrap();
        let mut runner = RuneScreenRunner::new(state, viewport);
        if in_chat {
            runner.click("composer-input").unwrap();
        }
        let activate = |runner: &mut RuneScreenRunner| {
            let state = runner.state_mut();
            state.take_workspace_events();

            apply_plugin_request(
                state,
                "heiko-luau-plugins",
                Request::Composer("/plugin ".to_owned()),
            );
            assert!(
                state
                    .take_workspace_events()
                    .iter()
                    .all(|event| matches!(event, WorkspaceEvent::Ui { .. }))
            );
            runner.invalidate();
            runner.settle();
        };
        activate(&mut runner);
        let existing = if !in_chat && existing_draft {
            "Existing draft"
        } else {
            ""
        };
        let expected = format!("/plugin {existing}");
        let destination = if in_chat {
            ShellRoute::Run("test-chat".into())
        } else {
            ShellRoute::NewRun
        };
        assert_eq!(runner.state().route, destination);
        assert_eq!(runner.state().selected_project.as_deref(), Some(project));
        assert_eq!(runner.state().composer_text(), expected);
        if !in_chat {
            runner.state_mut().navigate_workspace(plugin_route);
            if compact {
                runner.resize(1440.0, 900.0);
            } else {
                runner.resize(390.0, 844.0);
            }
            activate(&mut runner);
            assert_eq!(runner.state().composer_text(), expected);
        }
        runner.send_key(KeyEvent {
            key: Key::Text(" details".into()),
            mods: Mods::default(),
        });
        assert_eq!(
            runner.state().composer_text(),
            format!("{expected} details")
        );

        runner.state_mut().apply(ShellAction::SubmitPrompt);

        let submitted: Vec<_> = runner
            .state_mut()
            .take_workspace_events()
            .into_iter()
            .filter(|event| {
                matches!(
                    event,
                    WorkspaceEvent::Say { .. } | WorkspaceEvent::NewRun { .. }
                )
            })
            .collect();
        let prompt = format!("{expected} details");
        match submitted.as_slice() {
            [
                WorkspaceEvent::Say {
                    run,
                    text,
                    request: Some(_),
                    ..
                },
            ] if in_chat => {
                assert_eq!(run.0.as_ref(), "test-chat");
                assert_eq!(text, &prompt);
            }
            [
                WorkspaceEvent::NewRun {
                    project: target,
                    prompt: text,
                    request: Some(_),
                    ..
                },
            ] if !in_chat => {
                assert_eq!(target.as_str(), project);
                assert_eq!(text, &prompt);
            }
            _ => panic!("unexpected plugin composer submission {submitted:?}"),
        }
        for (id, text) in [
            (
                project,
                if in_chat && existing_draft {
                    "Existing draft"
                } else {
                    ""
                },
            ),
            (other, "Unrelated draft"),
        ] {
            runner
                .state_mut()
                .apply(ShellAction::SelectProject(id.to_owned()));
            runner.state_mut().navigate_workspace(Route::NewRun);
            assert_eq!(runner.state().composer_text(), text);
        }
    }

    #[test]
    fn secret_plugin_input_never_projects_into_ui_state() {
        let plain = plugin_input_key("heiko-constitution", "rule.draft", false);
        let secret =
            plugin_input_key("heiko-constitution", "api_key.draft", true);
        assert_eq!(plain, "heiko-constitution:rule.draft");
        assert_eq!(secret, "heiko-constitution:secret:api_key.draft");
        assert_eq!(
            projected_draft_key("heiko-constitution", &plain),
            Some("rule.draft")
        );
        assert_eq!(projected_draft_key("heiko-constitution", &secret), None);
        assert_eq!(projected_draft_key("heiko-constitution-x", &plain), None);
        assert_eq!(
            projected_draft_key(
                "heiko-constitution",
                "heiko-constitution:rule"
            ),
            None
        );
    }

    #[test]
    fn copy_and_desktop_action_requests_queue_for_host_and_clipboard() {
        use std::path::PathBuf;

        let mut state = RuneShellState::new_workspace(1280.0);
        apply_plugin_request(
            &mut state,
            "heiko-luau-plugins",
            Request::Copy("ABCD-1234".to_owned()),
        );
        apply_plugin_request(
            &mut state,
            "heiko-luau-plugins",
            Request::OpenUrl("https://github.com/login/device".to_owned()),
        );
        apply_plugin_request(
            &mut state,
            "heiko-tools",
            Request::Reveal(PathBuf::from("/tmp/repo/src/lib.rs")),
        );
        apply_plugin_request(
            &mut state,
            "heiko-tools",
            Request::Open(PathBuf::from("/tmp/repo")),
        );
        assert_eq!(state.take_clipboard(), vec!["ABCD-1234".to_owned()]);
        assert_eq!(
            state.take_desktop_actions(),
            vec![
                DesktopAction::OpenUrl(
                    "https://github.com/login/device".to_owned()
                ),
                DesktopAction::RevealPath(PathBuf::from(
                    "/tmp/repo/src/lib.rs"
                )),
                DesktopAction::OpenPath(PathBuf::from("/tmp/repo")),
            ]
        );
        assert!(state.take_clipboard().is_empty());
        assert!(state.take_desktop_actions().is_empty());
    }

    #[test]
    fn refresh_request_clears_fetched_trees_only_for_target_plugin() {
        let mut state = RuneShellState::new_workspace(1280.0);
        {
            let mut cache = state.fetched_trees.lock().unwrap();
            cache.insert(
                ("heiko-luau-plugins".to_owned(), "setup-key".to_owned()),
                None,
            );
            cache.insert(
                ("other-plugin".to_owned(), "other-key".to_owned()),
                None,
            );
        }
        {
            let mut pending = state.pending_fetches.lock().unwrap();
            pending.push((
                "heiko-luau-plugins".to_owned(),
                "setup-key".to_owned(),
                serde_json::json!({}),
            ));
            pending.push((
                "other-plugin".to_owned(),
                "other-key".to_owned(),
                serde_json::json!({}),
            ));
        }

        apply_plugin_request(
            &mut state,
            "heiko-luau-plugins",
            Request::Refresh,
        );

        let cache = state.fetched_trees.lock().unwrap();
        assert!(!cache.contains_key(&(
            "heiko-luau-plugins".to_owned(),
            "setup-key".to_owned(),
        )));
        assert!(cache.contains_key(&(
            "other-plugin".to_owned(),
            "other-key".to_owned(),
        )));
        let pending = state.pending_fetches.lock().unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].0, "other-plugin");
    }
}

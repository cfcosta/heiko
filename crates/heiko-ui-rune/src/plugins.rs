//! Plugin contribution evaluation, tree rendering, and action dispatch for
//! Heiko's Rune frontend over [`HeadlessWorkspace`] and
//! [`heiko_ui_tree_rune::Draw`].

use std::{cell::RefCell, collections::BTreeMap, rc::Rc};

use heiko_ui_client::{
    ContributionId,
    PackageId,
    RecordId,
    binding::{LocalControl, Owner, Registry as BindingRegistry},
    operation::OperationId,
    plan::{
        BindingRef,
        Limits,
        Node as PlanNode,
        NodeKey,
        Plan,
        graph_control_key,
    },
};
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
    tree::{Act, InputMeta, Node, draft_key},
};
use heiko_ui_state::{
    models::{Effort, ModelChoice},
    plugins::{Origin, intern, registry},
    route::Route,
    setup::SetupStep,
    view::RunView,
    workspace::{WorkspaceEvent, headless::PluginSetupStep},
};
use heiko_ui_tree_rune::client::Draw;
use rune::{El, TextEdit, col, edit_access, text, text_input};
use serde_json::{Value, json};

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
        let raw =
            match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                with_plugin(
                    state,
                    plugin.as_ref(),
                    run_view.as_ref(),
                    &empty_params,
                    |p, env| p.contribute(point.name, at, env),
                )
            })) {
                Ok((raw, _reqs)) => raw,
                Err(payload) => {
                    let msg = payload
                        .downcast_ref::<&str>()
                        .copied()
                        .or_else(|| {
                            payload.downcast_ref::<String>().map(String::as_str)
                        })
                        .unwrap_or("unknown panic");
                    eprintln!(
                        "plugin `{name}` panicked in contribute({}): {msg}",
                        point.name
                    );
                    continue;
                }
            };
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
    draw_plugin_tree(state, plugin, id, node, origin, width, None)
}

#[derive(Clone)]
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
    scope: TreeScope,
) -> El {
    draw_plugin_tree(state, plugin, id, node, origin, width, Some(scope))
}

struct PlanControls<'a> {
    bindings: &'a BTreeMap<u64, Act>,
    controls: Vec<(LocalControl, Act)>,
    binding_map: BTreeMap<BindingRef, LocalControl>,
    input_nodes: BTreeMap<NodeKey, (String, bool)>,
}

impl<'a> PlanControls<'a> {
    fn collect(node: &PlanNode, bindings: &'a BTreeMap<u64, Act>) -> Self {
        let mut this = Self {
            bindings,
            controls: Vec::new(),
            binding_map: BTreeMap::new(),
            input_nodes: BTreeMap::new(),
        };
        this.visit(node);
        this
    }

    fn bind(
        &mut self,
        binding: BindingRef,
        entity: Option<RecordId>,
        key: NodeKey,
    ) {
        if let Some(act) = self.bindings.get(&binding.0) {
            let local = LocalControl { entity, key };
            self.controls.push((local.clone(), act.clone()));
            self.binding_map.insert(binding, local);
        }
    }

    fn visit(&mut self, node: &PlanNode) {
        match node {
            PlanNode::Styled { content, .. } => self.visit(content),
            PlanNode::Row { children, .. }
            | PlanNode::Stack { children, .. } => {
                for child in children {
                    self.visit(child);
                }
            }
            PlanNode::Header {
                header: a,
                content: b,
            }
            | PlanNode::Footer {
                footer: a,
                content: b,
            }
            | PlanNode::Split {
                rail: a,
                content: b,
                ..
            } => {
                self.visit(a);
                self.visit(b);
            }
            PlanNode::Button { key, binding, .. } => {
                self.bind(*binding, None, key.clone());
            }
            PlanNode::Input {
                key,
                field,
                secret,
                submit,
                ..
            } => {
                self.input_nodes
                    .insert(key.clone(), (field.clone(), *secret));
                if let Some(binding) = submit {
                    self.bind(*binding, None, key.clone());
                }
            }
            PlanNode::Graph { key, nodes, .. } => {
                for gn in nodes {
                    if let Some(binding) = gn.binding {
                        self.bind(
                            binding,
                            Some(RecordId::new(gn.id.0.clone())),
                            graph_control_key(key, &gn.id),
                        );
                    }
                }
            }
            PlanNode::Text { .. }
            | PlanNode::Prose { .. }
            | PlanNode::Code { .. }
            | PlanNode::Rule { .. }
            | PlanNode::Badge { .. }
            | PlanNode::VirtualList { .. }
            | PlanNode::Mount { .. } => {}
        }
    }
}

fn collapse_rows_for_compact(node: &mut PlanNode) {
    match node {
        PlanNode::Styled { content, .. } => collapse_rows_for_compact(content),
        PlanNode::Row { key, children } => {
            for child in children.iter_mut() {
                collapse_rows_for_compact(child);
            }
            let key = key.take();
            let children = std::mem::take(children);
            *node = PlanNode::Stack { key, children };
        }
        PlanNode::Stack { children, .. } => {
            for child in children.iter_mut() {
                collapse_rows_for_compact(child);
            }
        }
        PlanNode::Header {
            header: a,
            content: b,
        }
        | PlanNode::Footer {
            footer: a,
            content: b,
        }
        | PlanNode::Split {
            rail: a,
            content: b,
            ..
        } => {
            collapse_rows_for_compact(a);
            collapse_rows_for_compact(b);
        }
        _ => {}
    }
}

fn plugin_plan_limits() -> Limits {
    Limits {
        depth: 64,
        nodes: 8192,
        bytes: 512 * 1024,
        children: 512,
    }
}

fn scoped_input_key(
    plugin: &str,
    ui_key: &str,
    secret: bool,
    setup_scope: Option<&str>,
) -> String {
    let mut key = plugin_input_key(plugin, ui_key, secret);
    if secret && let Some(scope) = setup_scope {
        key.insert_str(0, scope);
    }
    key
}

#[allow(clippy::too_many_arguments)]
fn draw_fetched_subtree(
    state: &RuneShellState,
    plugin: &'static str,
    id: &str,
    key: &str,
    fetch: &Value,
    origin: Origin,
    width: f32,
    scope: Option<TreeScope>,
) -> El {
    let fetch_prefix = scope
        .as_ref()
        .map(|scope| scope.fetch_prefix.as_str())
        .unwrap_or_default();
    let full_key = format!("{fetch_prefix}{key}");
    let cache_key = (plugin.to_owned(), full_key.clone());
    let cached = {
        let mut cache = state
            .fetched_trees
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(entry) = cache.get(&cache_key) {
            entry.clone()
        } else {
            cache.insert(cache_key, None);
            if let Ok(mut pending) = state.pending_fetches.lock() {
                pending.push((plugin.to_owned(), full_key, fetch.clone()));
            }
            None
        }
    };
    match cached {
        Some(Ok(resolved)) => {
            draw_plugin_tree(state, plugin, id, &resolved, origin, width, scope)
        }
        Some(Err(err)) => {
            let t = Theme::heiko();
            text(err).font(text_style(Type::CAPTION)).color(t.red)
        }
        None => {
            let t = Theme::heiko();
            text("Drawing…")
                .font(text_style(Type::CAPTION))
                .color(t.muted)
        }
    }
}

fn draw_plugin_tree(
    state: &RuneShellState,
    plugin: &'static str,
    id: &str,
    node: &Node,
    origin: Origin,
    width: f32,
    scope: Option<TreeScope>,
) -> El {
    let palette = &Palette::HEIKO;

    // Resolve async fetched subtrees via `fetched_trees` / `pending_fetches`.
    if let Node::Fetched { key, fetch } = node {
        return draw_fetched_subtree(
            state, plugin, id, key, fetch, origin, width, scope,
        );
    }

    let Node::Plan {
        root,
        bindings,
        inputs,
        fetches,
    } = node
    else {
        return col();
    };

    let mut ui_snapshot =
        state.with_workspace(|ws| ws.synced.ui_state.of(plugin).clone());
    if let Some(local) = state.local_plugin_ui.get(plugin) {
        ui_snapshot.extend(local.clone());
    }
    let compact = state.is_compact();
    let permits = scope.as_ref().map(|scope| scope.permits.clone());
    let setup_scope =
        scope.as_ref().and_then(|scope| scope.setup_scope.clone());

    let owner = Owner {
        window: 1,
        surface: format!("plugin-{id}"),
        package: PackageId::new(plugin),
        contribution: ContributionId::new(id),
        project: None,
    };
    let mut binding_registry = BindingRegistry::<Act>::default();
    let Ok(mount_id) = binding_registry.mount(owner.clone()) else {
        return col();
    };
    let collected = PlanControls::collect(root, bindings);
    let _ = binding_registry.paint(mount_id, collected.controls);

    let mut plan_root = root.clone();
    if compact {
        collapse_rows_for_compact(&mut plan_root);
    }
    let plan =
        Plan::new(plan_root, plugin_plan_limits()).unwrap_or_else(|_| {
            Plan::new(
                PlanNode::Text {
                    key: None,
                    text: String::new(),
                },
                plugin_plan_limits(),
            )
            .expect("empty fallback plan")
        });

    let registry_rc = Rc::new(binding_registry);
    let on_press = {
        let registry_for_press = Rc::clone(&registry_rc);
        let owner_for_press = owner.clone();
        let origin = origin.clone();
        let permits = permits.clone();
        let setup_scope = setup_scope.clone();
        Rc::new(
            move |s: &mut RuneShellState,
                  handle: heiko_ui_client::binding::Handle,
                  _tx: &mut rune::Tx| {
                if permits.as_ref().is_some_and(|allows| !allows(s)) {
                    return;
                }
                let Some(act) =
                    registry_for_press.resolve(&owner_for_press, handle)
                else {
                    return;
                };
                let before = s.pending_workspace_events.len();
                match act.clone() {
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
                    Act::Submit {
                        field,
                        action,
                        keep,
                        secret,
                        local,
                    } => {
                        let shared = !secret && !local;
                        let ui_key = draft_key(&field);
                        let field_key = scoped_input_key(
                            plugin,
                            &ui_key,
                            secret,
                            setup_scope.as_deref(),
                        );
                        let submitted = s
                            .plugin_inputs
                            .get(&field_key)
                            .map(|e| e.text.trim().to_owned())
                            .unwrap_or_default();
                        if !submitted.is_empty() {
                            if !keep {
                                if let Some(ed) =
                                    s.plugin_inputs.get_mut(&field_key)
                                {
                                    ed.clear();
                                }
                                if shared {
                                    s.clear_plugin_input_draft_in_workspace(
                                        plugin, &ui_key,
                                    );
                                }
                            }
                            dispatch_plugin_action(
                                s,
                                plugin,
                                &action,
                                &json!({ "text": submitted }),
                                &origin,
                            );
                        }
                    }
                }
                stamp_setup_actions(s, before, plugin, setup_scope.as_deref());
            },
        )
    };

    let t = Theme::heiko();
    let input_hook = |key: &NodeKey, _label: &str| -> Option<El> {
        let &(ref field, secret) = collected.input_nodes.get(key)?;
        let meta = inputs.get(field).copied().unwrap_or(InputMeta::default());
        let shared = !secret && !meta.local;
        let ui_key = draft_key(field);
        let field_key =
            scoped_input_key(plugin, &ui_key, secret, setup_scope.as_deref());
        let draft = if secret {
            String::new()
        } else {
            ui_snapshot
                .get(&ui_key)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        let fallback_edit = if secret {
            TextEdit::new("").secure()
        } else {
            TextEdit::new(draft.clone())
        };
        let edit_ref = state
            .plugin_inputs
            .get(&field_key)
            .unwrap_or(&fallback_edit);
        let seed = draft;
        let edit_key = field_key.clone();
        let plugin_for_edit = plugin.to_owned();
        let draft_key_for_edit = ui_key.clone();
        let may_edit = permits.clone();
        let mut ti = text_input(edit_ref, text_style(Type::BODY))
            .key(format!("plugin-input-{plugin}-{ui_key}"))
            .color(t.text)
            .w_full()
            .min_w(0.0)
            .on_edit(edit_access(move |s: &mut RuneShellState| {
                if may_edit.as_ref().is_some_and(|allows| !allows(s)) {
                    return &mut s.ignored_edit;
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
            let draft_key_for_change = ui_key;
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
        if !meta.multiline {
            ti = ti.single_line();
        }
        Some(ti)
    };

    let child_hook = |token: heiko_ui_client::plan::MountToken| -> Option<El> {
        let spec = fetches.get(&token.0)?;
        Some(draw_fetched_subtree(
            state,
            plugin,
            id,
            &spec.key,
            &spec.fetch,
            origin.clone(),
            width,
            scope.clone(),
        ))
    };

    Draw {
        palette,
        registry: registry_rc.as_ref(),
        mount: mount_id,
        bindings: &collected.binding_map,
        on_press,
        preserve_focus: None,
        child: &child_hook,
        on_virtual_range: None,
        virtual_scroll: None,
        compact,
        width,
    }
    .render_with_shortcuts(&plan, &input_hook, &|_| None)
    .map(|frame| frame.view)
    .unwrap_or_else(|_| col())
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
                queue_plugin_action(state, who, action, Some(id.to_string()))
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
    request: Option<String>,
) {
    state
        .pending_workspace_events
        .push(WorkspaceEvent::PluginAct {
            plugin: plugin.to_owned(),
            action,
            asker: None,
            setup_scope: None,
            request,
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

pub(crate) type LocalPluginPage = (&'static str, String, Option<(Node, bool)>);

pub(crate) fn local_plugin_page(
    s: &RuneShellState,
    plugin: &str,
    page: &str,
    params: &BTreeMap<String, String>,
) -> Option<LocalPluginPage> {
    let erased = registry().get(plugin)?;
    let (drawn, _) = with_plugin(s, erased.as_ref(), None, params, |p, env| {
        p.draw_page(page, env)
    });
    let (title, _) = with_plugin(s, erased.as_ref(), None, params, |p, env| {
        p.page_title(page, env)
    });
    Some((
        erased.name(),
        title.unwrap_or_else(|| page.to_owned()),
        drawn,
    ))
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
    let say_event = |run, text, model| WorkspaceEvent::Say {
        run,
        text,
        model,
        images: Vec::new(),
        request: None,
        class_a: None,
    };
    let new_run_event = |prompt, model, project| WorkspaceEvent::NewRun {
        prompt,
        model,
        project,
        images: Vec::new(),
        issue: None,
        request: None,
    };
    match request {
        Request::Act(action) => {
            queue_plugin_action(state, plugin, action, None);
        }
        Request::TrackAction { action, key, data } => {
            let request = uuid::Uuid::new_v4().to_string();
            apply_plugin_request(
                state,
                plugin,
                Request::PageUi {
                    key,
                    value: Some(json!({"request": request, "data": data})),
                },
            );
            queue_plugin_action(state, plugin, action, Some(request));
        }
        Request::LocalUi { key, value } => {
            set_local_ui(state, plugin, key, value);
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
                Some(json!({"pending": true})),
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
            queue_plugin_action(state, plugin, action, Some(request));
        }
        Request::Navigate(link) => {
            let route = link_to_route(state, plugin, link);
            state.navigate_workspace(route);
        }
        Request::Ui { key, value } => {
            for secret in [false, true] {
                state
                    .plugin_inputs
                    .remove(&plugin_input_key(plugin, &key, secret));
            }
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
                ((), vec![say_event(run, text, model)])
            });
        }
        Request::Send { run, text } => {
            state.update_workspace(|ws| {
                let model = default_model_for_ws(ws);
                let ev = match run {
                    Some(run) => say_event(run, text, model),
                    None => new_run_event(
                        text,
                        model,
                        ws.project.clone().unwrap_or_default(),
                    ),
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
                    vec![new_run_event(text, model, ProjectId::from(project))],
                )
            });
        }
        Request::Composer(text) => state.put_plugin_composer_text(text),
        Request::RunDetails => state.inspector_open = true,
        Request::OpenRun(run) => state.navigate_workspace(Route::Run(run)),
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
                ((), ws.plugin_setup_step_done(plugin, &steps))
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
        | Request::Note(_) => {}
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

/// On-demand plugin directory view derived directly from `Catalog`.
pub(crate) struct CatalogPlugin {
    pub(crate) name: String,
    pub(crate) summary: String,
    pub(crate) enabled: bool,
    pub(crate) is_luau: bool,
    pub(crate) status_note: Option<String>,
}

/// Derives the plugin directory entries directly from `catalog` without caching.
pub(crate) fn catalog_plugins(
    catalog: &heiko_ui_state::catalog::Catalog,
) -> Vec<CatalogPlugin> {
    let luau_entries = luau_plugin_entries(catalog);
    let has_luau = !luau_entries.is_empty();
    let mut plugins: Vec<CatalogPlugin> = catalog
        .plugins
        .iter()
        .filter(|plugin| !(has_luau && plugin.name == "heiko-luau-plugins"))
        .map(|plugin| CatalogPlugin {
            name: plugin.name.clone(),
            summary: plugin.description.clone(),
            enabled: true,
            is_luau: false,
            status_note: plugin.note.as_ref().map(|n| n.text.clone()),
        })
        .collect();
    plugins.extend(luau_entries);
    plugins
}

/// Returns whether a Luau plugin is currently enabled in `catalog`, or `None` if absent.
pub(crate) fn luau_plugin_enabled(
    catalog: &heiko_ui_state::catalog::Catalog,
    name: &str,
) -> Option<bool> {
    luau_plugin_entries(catalog)
        .into_iter()
        .find(|entry| entry.name == name)
        .map(|entry| entry.enabled)
}

/// Optimistically updates a Luau plugin's enabled state in `catalog` until the
/// next authoritative `Catalog` arrives from the host.
pub(crate) fn set_luau_plugin_enabled_optimistic(
    catalog: &mut heiko_ui_state::catalog::Catalog,
    name: &str,
    enabled: bool,
) {
    if let Some(overview) = catalog.plugin_data.get("heiko-luau-plugins") {
        let mut json = overview.json().clone();
        if let Some(entries) =
            json.get_mut("plugins").and_then(Value::as_array_mut)
        {
            for entry in entries {
                if entry.get("name").and_then(Value::as_str) == Some(name) {
                    let state = if enabled { "active" } else { "disabled" };
                    if let Some(standing) =
                        entry.get_mut("standing").and_then(Value::as_object_mut)
                    {
                        standing.insert(
                            "state".into(),
                            Value::String(state.into()),
                        );
                    } else if let Some(obj) = entry.as_object_mut() {
                        obj.insert(
                            "standing".into(),
                            serde_json::json!({ "state": state }),
                        );
                    }
                }
            }
            catalog.plugin_data.insert(
                "heiko-luau-plugins".into(),
                heiko_ui_plugin::PluginValue::from_json(json),
            );
        }
    }
    if let Some(host) = catalog
        .plugins
        .iter_mut()
        .find(|p| p.name == "heiko-luau-plugins")
        && let Some(entry) = host.entries.iter_mut().find(|e| e.name == name)
    {
        if enabled {
            if entry.note.as_ref().is_some_and(|n| n.text == "disabled") {
                entry.note = None;
            }
        } else {
            entry.note = Some(heiko_ui_plugin::Note {
                text: "disabled".into(),
                tone: Default::default(),
            });
        }
    }
}

/// Returns `true` when `name` is explicitly disabled in `catalog`.
pub(crate) fn is_plugin_disabled(
    catalog: &heiko_ui_state::catalog::Catalog,
    name: &str,
) -> bool {
    luau_plugin_enabled(catalog, name) == Some(false)
}

fn luau_plugin_entries(
    catalog: &heiko_ui_state::catalog::Catalog,
) -> Vec<CatalogPlugin> {
    if let Some(overview) = catalog.plugin_data.get("heiko-luau-plugins")
        && let Some(entries) =
            overview.json().get("plugins").and_then(|v| v.as_array())
        && !entries.is_empty()
    {
        let mut out = Vec::with_capacity(entries.len());
        for entry in entries {
            let Some(name) = entry
                .get("name")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let description = entry
                .get("description")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_owned();
            let standing = entry
                .get("standing")
                .and_then(|s| s.get("state"))
                .and_then(|s| s.as_str())
                .unwrap_or("active");
            let enabled = standing != "disabled";
            let status_note = match standing {
                "waiting" => Some("waiting for you".to_owned()),
                "failing" => Some("tests failing".to_owned()),
                "broken" => Some("does not load".to_owned()),
                _ => None,
            };
            out.push(CatalogPlugin {
                name: name.to_owned(),
                summary: description,
                enabled,
                is_luau: true,
                status_note,
            });
        }
        return out;
    }

    catalog
        .plugins
        .iter()
        .find(|p| p.name == "heiko-luau-plugins")
        .map(|host| {
            host.entries
                .iter()
                .map(|entry| {
                    let is_disabled = entry
                        .note
                        .as_ref()
                        .is_some_and(|n| n.text == "disabled");
                    let status_note = entry
                        .note
                        .as_ref()
                        .filter(|n| n.text != "disabled")
                        .map(|n| n.text.clone());
                    CatalogPlugin {
                        name: entry.name.clone(),
                        summary: entry.description.clone(),
                        enabled: !is_disabled,
                        is_luau: true,
                        status_note,
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The choices a plugin directory can show for a contested host slot.
pub(crate) struct PluginRole {
    pub(crate) slot: String,
    pub(crate) candidates: Vec<String>,
    pub(crate) preferred: String,
}

pub(crate) fn plugin_roles(
    ws: &heiko_ui_state::workspace::headless::HeadlessWorkspace,
) -> Vec<PluginRole> {
    let mut out = Vec::new();
    for slot in &ws.synced.catalog.slots {
        let mut seen = std::collections::HashSet::new();
        let candidates: Vec<_> = slot
            .candidates
            .iter()
            .filter(|name| seen.insert(name.as_str()))
            .cloned()
            .collect();
        if candidates.len() < 2 {
            continue;
        }
        let pick = ws
            .synced
            .ui_state
            .get(heiko_ui_plugin::slots::PICKS, &slot.name)
            .and_then(Value::as_str);
        let preferred = heiko_ui_plugin::slots::chosen(&candidates, pick)
            .map(str::to_owned);
        if let Some(preferred) = preferred {
            out.push(PluginRole {
                slot: slot.name.clone(),
                candidates,
                preferred,
            });
        }
    }
    out
}

/// A control can survive a catalog update between rendering and pressing.
pub(crate) fn choose_plugin_role(
    ws: &mut heiko_ui_state::workspace::headless::HeadlessWorkspace,
    slot: &str,
    candidate: &str,
    now: u64,
) -> Option<WorkspaceEvent> {
    let candidates = &ws
        .synced
        .catalog
        .slots
        .iter()
        .find(|item| item.name == slot)?
        .candidates;
    let value = Value::String(candidate.to_owned());
    if !candidates.iter().any(|name| name == candidate)
        || !candidates.iter().any(|name| name != candidate)
        || ws.synced.ui_state.get(heiko_ui_plugin::slots::PICKS, slot)
            == Some(&value)
    {
        return None;
    }
    Some(ws.set_plugin_ui(
        heiko_ui_plugin::slots::PICKS,
        slot,
        Some(value),
        now,
    ))
}

pub(crate) fn luau_title_policy(
    ws: &heiko_ui_state::workspace::headless::HeadlessWorkspace,
) -> Option<heiko_ui_plugin::title::TitlePolicy> {
    let overview = ws.synced.catalog.plugin_data.get("heiko-luau-plugins")?;
    serde_json::from_value(overview.json().get("title_policy")?.clone()).ok()
}

pub(crate) fn choose_luau_title_policy(
    ws: &heiko_ui_state::workspace::headless::HeadlessWorkspace,
    choice: &heiko_ui_plugin::title::TitlePolicyChoice,
) -> Option<WorkspaceEvent> {
    let policy = luau_title_policy(ws)?;
    let changed = match choice {
        heiko_ui_plugin::title::TitlePolicyChoice::Select { package } => {
            policy.candidates.contains(package)
                && policy.preferred.as_ref() != Some(package)
        }
        heiko_ui_plugin::title::TitlePolicyChoice::Reset => {
            policy.preferred.is_some()
        }
    };
    changed.then(|| WorkspaceEvent::PluginAct {
        plugin: "heiko-luau-plugins".to_owned(),
        action: json!({ "act": "set_title_policy", "choice": choice }),
        asker: None,
        setup_scope: None,
        request: None,
    })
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
            tree::open_key,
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
                Node::stack([
                    Node::heading("Details"),
                    Node::text("Expanded body"),
                    Node::button(
                        "Run check",
                        heiko_ui_client::plan::ButtonVariant::Primary,
                        "run_check",
                        json!({"target":"all"}),
                    ),
                ]),
            ]);
            plugin_tree(
                state,
                DERIVED_OWNER,
                "demo-sec",
                &node,
                Origin::default(),
                600.0,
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

        use crate::{Route, RuneScreenRunner, ShellAction};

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
            Route::run_id("test-chat")
        } else {
            Route::NewRun
        };
        assert_eq!(runner.state().route(), destination);
        assert_eq!(runner.state().selected_project().as_deref(), Some(project));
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

    #[hegel::test(test_cases = 24)]
    fn plugin_role_choices_survive_class_a_and_reject_stale_clicks(
        tc: hegel::TestCase,
    ) {
        use std::sync::Arc;

        use hegel::generators as gs;
        use heiko_crdt::dot::ReplicaId;
        use heiko_ui_plugin::slots::{Fills, PICKS, Slot};
        use heiko_ui_state::{
            catalog::{Catalog, SlotInfo},
            update::HostUpdate,
            workspace::{ClassAStamp, headless::HeadlessWorkspace},
        };

        const SLOT: Slot<()> = Slot::new("heiko.provider");
        let orders = vec![
            vec![],
            vec!["alpha"],
            vec!["alpha", "alpha"],
            vec!["alpha", "beta"],
            vec!["beta", "alpha"],
            vec!["gamma", "alpha", "beta"],
            vec!["gamma", "alpha"],
        ];
        let removed = tc.draw(gs::sampled_from(orders));
        let clicked = tc.draw(gs::sampled_from(vec!["alpha", "beta", "gamma"]));
        let mut workspace =
            HeadlessWorkspace::new(ReplicaId::from_bytes([7; 16]));
        let mut peer = HeadlessWorkspace::new(ReplicaId::from_bytes([8; 16]));
        let publish = |ws: &mut HeadlessWorkspace, names: &[&str]| {
            ws.apply(
                &HostUpdate::Catalog(Box::new(Catalog {
                    slots: vec![SlotInfo {
                        name: SLOT.name().into(),
                        candidates: names
                            .iter()
                            .map(|name| (*name).into())
                            .collect(),
                    }],
                    ..Catalog::default()
                })),
                1,
            );
        };
        publish(&mut workspace, &["alpha", "beta", "gamma"]);
        let captured = plugin_roles(&workspace)[0]
            .candidates
            .iter()
            .find(|name| *name == clicked)
            .unwrap()
            .clone();
        publish(&mut workspace, &removed);
        publish(&mut peer, &removed);
        let mut distinct = Vec::new();
        for name in &removed {
            if !distinct.contains(name) {
                distinct.push(*name);
            }
        }
        let approved = distinct.len() > 1 && distinct.contains(&clicked);
        let output =
            choose_plugin_role(&mut workspace, SLOT.name(), &captured, 2);
        assert_eq!(output.is_some(), approved);
        if let Some(WorkspaceEvent::Ui {
            event,
            class_a:
                Some(ClassAStamp {
                    delta: Some(delta), ..
                }),
        }) = output
        {
            assert_eq!(event.plugin, PICKS);
            assert_eq!(event.key, SLOT.name());
            assert_eq!(event.value, Some(json!(clicked)));
            peer.apply(&HostUpdate::ClassADelta(delta), 3);
            assert!(
                choose_plugin_role(&mut workspace, SLOT.name(), &captured, 4)
                    .is_none()
            );
        } else {
            assert!(!approved);
        }
        let mut priority = distinct;
        if approved {
            priority.retain(|name| *name != clicked);
            priority.insert(0, clicked);
        }
        for replica in [&workspace, &peer] {
            let mut fills = Fills::default();
            fills.declare(SLOT.name(), &removed);
            for name in &removed {
                fills.filling(name, &[SLOT.name().into()]);
                fills.fill(&SLOT, Arc::new(()));
            }
            fills.picks_from(&replica.synced.ui_state);
            let actual: Vec<_> =
                fills.all(&SLOT).into_iter().map(|(name, _)| name).collect();
            assert_eq!(actual, priority);
            let roles = plugin_roles(replica);
            assert_eq!(roles.len(), usize::from(priority.len() > 1));
            if let Some(role) = roles.first() {
                assert_eq!(role.preferred, priority[0]);
            }
        }
    }
}

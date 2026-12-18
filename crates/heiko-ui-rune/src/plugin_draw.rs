//! Rune `El` tree rendering for plugin [`Node`] trees over [`heiko_ui_tree_rune::Draw`].

use std::{collections::BTreeMap, rc::Rc};

use heiko_ui_client::{
    ContributionId,
    PackageId,
    RecordId,
    binding::{LocalControl, Owner, Registry as BindingRegistry},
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
    Point,
    PointCx,
    Request,
    tree::{Act, InputMeta, Node, draft_key},
};
use heiko_ui_state::plugins::Origin;
use heiko_ui_tree_rune::client::Draw;
use rune::{El, TextEdit, col, edit_access, text, text_input};
use serde_json::{Value, json};

use crate::{
    plugins::{
        apply_plugin_request,
        contributions_by,
        dispatch_plugin_action,
        plugin_input_key,
        stamp_setup_actions,
    },
    state::RuneShellState,
};

#[derive(Clone)]
pub(crate) struct TreeScope {
    pub permits: Rc<dyn Fn(&RuneShellState) -> bool>,
    pub fetch_prefix: String,
    pub setup_scope: Option<String>,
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

type CollectedControls = (
    Vec<(LocalControl, Act)>,
    BTreeMap<BindingRef, LocalControl>,
    BTreeMap<NodeKey, (String, bool)>,
);

fn collect_plan_controls(
    node: &PlanNode,
    bindings: &BTreeMap<u64, Act>,
) -> CollectedControls {
    fn visit(
        node: &PlanNode,
        bindings: &BTreeMap<u64, Act>,
        controls: &mut Vec<(LocalControl, Act)>,
        binding_map: &mut BTreeMap<BindingRef, LocalControl>,
        input_nodes: &mut BTreeMap<NodeKey, (String, bool)>,
    ) {
        let mut bind =
            |binding: BindingRef, entity: Option<RecordId>, key: NodeKey| {
                if let Some(act) = bindings.get(&binding.0) {
                    let local = LocalControl { entity, key };
                    controls.push((local.clone(), act.clone()));
                    binding_map.insert(binding, local);
                }
            };
        match node {
            PlanNode::Styled { content, .. } => {
                visit(content, bindings, controls, binding_map, input_nodes);
            }
            PlanNode::Row { children, .. }
            | PlanNode::Stack { children, .. } => {
                for child in children {
                    visit(child, bindings, controls, binding_map, input_nodes);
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
                visit(a, bindings, controls, binding_map, input_nodes);
                visit(b, bindings, controls, binding_map, input_nodes);
            }
            PlanNode::Button { key, binding, .. } => {
                bind(*binding, None, key.clone());
            }
            PlanNode::Input {
                key,
                field,
                secret,
                submit,
                ..
            } => {
                input_nodes.insert(key.clone(), (field.clone(), *secret));
                if let Some(binding) = submit {
                    bind(*binding, None, key.clone());
                }
            }
            PlanNode::Graph { key, nodes, .. } => {
                for gn in nodes {
                    if let Some(binding) = gn.binding {
                        bind(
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
    let mut controls = Vec::new();
    let mut binding_map = BTreeMap::new();
    let mut input_nodes = BTreeMap::new();
    visit(
        node,
        bindings,
        &mut controls,
        &mut binding_map,
        &mut input_nodes,
    );
    (controls, binding_map, input_nodes)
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
    let (controls, binding_map, input_nodes) =
        collect_plan_controls(root, bindings);
    let _ = binding_registry.paint(mount_id, controls);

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
        let &(ref field, secret) = input_nodes.get(key)?;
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
        bindings: &binding_map,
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

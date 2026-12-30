//! Rune `El` tree rendering for plugin [`Node`] trees over [`heiko_ui_tree_rune::Draw`].

use std::rc::Rc;

use heiko_ui_client::{
    ContributionId,
    PackageId,
    binding::Owner,
    plan::Editor,
};
use heiko_ui_kit_rune::theme::{Theme, Type, radius, size, sp, text_style};
use heiko_ui_plugin::{
    Point,
    PointCx,
    Request,
    tree::{Act, Node, draft_key},
};
use heiko_ui_state::plugins::Origin;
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
    shell::luau_root::secret_slot,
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
    if let Node::Fetched { key, fetch } = node {
        return draw_fetched_subtree(
            state, plugin, id, key, fetch, origin, width, scope,
        );
    }

    let Node::Plan {
        root,
        bindings,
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
        workspace: None,
    };
    let on_press = {
        let origin = origin.clone();
        let permits = permits.clone();
        let setup_scope = setup_scope.clone();
        let view_id = id.to_owned();
        Rc::new(
            move |s: &mut RuneShellState, act: &Act, _tx: &mut rune::Tx| {
                if permits.as_ref().is_some_and(|allows| !allows(s)) {
                    return;
                }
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
                    Act::UiToggle { key, default } => {
                        let scoped_key = format!("{view_id}:{key}");
                        let current = s
                            .local_plugin_ui
                            .get(plugin)
                            .and_then(|m| m.get(&scoped_key))
                            .and_then(Value::as_bool)
                            .or_else(|| {
                                s.with_workspace(|ws| {
                                    ws.synced
                                        .ui_state
                                        .get(plugin, &scoped_key)
                                        .and_then(Value::as_bool)
                                })
                            })
                            .unwrap_or(default);
                        apply_plugin_request(
                            s,
                            plugin,
                            Request::LocalUi {
                                key: scoped_key,
                                value: Some(Value::Bool(!current)),
                            },
                        );
                    }
                    Act::Plugin { action, args } => {
                        dispatch_plugin_action(
                            s, plugin, &action, &args, &origin,
                        );
                    }
                    Act::SaveKey(key) => {
                        if plugin == heiko_ui_plugin::luau::catalog::MANAGER {
                            let input = scoped_input_key(
                                plugin,
                                &draft_key(&key.field()),
                                true,
                                setup_scope.as_deref(),
                            );
                            secret_slot::submit_plugin(s, key, &input);
                        }
                    }
                    Act::Submit {
                        field,
                        action,
                        keep,
                    } => {
                        let ui_key = draft_key(&field);
                        let field_key =
                            plugin_input_key(plugin, &ui_key, false);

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
                                s.clear_plugin_input_draft_in_workspace(
                                    plugin, &ui_key,
                                );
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
    let input_hook = |field: &str, editor: Editor, label: &str| -> Option<El> {
        let secret = editor == Editor::Secret;

        let failed =
            if secret {
                if !secret_slot::plugin_keys_available(state) {
                    return Some(
                        text("Edit this key on the local desktop.")
                            .font(text_style(Type::CAPTION))
                            .color(t.text),
                    );
                }
                let status =
                    state.key_saves.iter().find_map(|(target, save)| {
                        match target {
                            heiko_ui_plugin::credentials::Target::Plugin(
                                key,
                            ) if key.field() == field => Some(save),
                            _ => None,
                        }
                    });
                match status {
                    Some(save) if save.pending() => {
                        return Some(
                            text("Saving key…")
                                .font(text_style(Type::CAPTION))
                                .color(t.text),
                        );
                    }
                    Some(save) => save.error(),
                    None => None,
                }
            } else {
                None
            };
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
            .label(label)
            .color(t.text)
            .w_full()
            .min_w(0.0)
            .fill(t.card)
            .px(sp(2.5))
            .py(sp(1.5))
            .radius(radius::CONTROL)
            .border(size::LINE, t.border)
            .on_edit(edit_access(move |s: &mut RuneShellState| {
                if may_edit.as_ref().is_some_and(|allows| !allows(s)) {
                    return &mut s.ignored_edit;
                }
                if !secret {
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

        if !secret {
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
        if editor != Editor::Multiline {
            ti = ti.single_line();
        }
        Some(match failed {
            Some(message) => col().child(ti).child(
                text(message).font(text_style(Type::CAPTION)).color(t.red),
            ),
            None => ti,
        })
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

    let is_open_hook = |key: &heiko_ui_client::plan::NodeKey| -> Option<bool> {
        let scoped_key = format!("{id}:{}", key.0);
        ui_snapshot.get(&scoped_key).and_then(Value::as_bool)
    };

    heiko_ui_tree_rune::client::PluginView {
        owner,
        root: root.clone(),
        bindings,
        on_press,
        input: &input_hook,
        child: &child_hook,
        is_open: Some(&is_open_hook),
        compact,
        width,
    }
    .render()
    .unwrap_or_else(|error| {
        text(format!("{plugin}: {error}"))
            .font(text_style(Type::CAPTION))
            .color(t.red)
    })
}

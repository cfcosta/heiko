// Keyboard traversal and command consumption for composer slash suggestions.
use std::collections::BTreeMap;

use heiko_ui_plugin::{
    CommandsAt,
    PluginValue,
    wire::{Built, Layout, View as WireView, ViewKey},
};
use heiko_ui_state::{
    plugins::registry,
    workspace::headless::HeadlessWorkspace,
};
use rune::{Key, KeyEvent, Mods};
use serde_json::json;

use crate::{
    machines::ComposerPopover,
    plugins,
    shell::luau_root::plugin_helpers::emit_plugin_act,
    state::{RuneShellState, SLASH_COMMANDS, ShellAction},
};

pub(crate) const FETCH_PREFIX: &str = "composer-slash/";

const MAX_ITEMS: usize = 64;

/// Ephemeral slash popover selection and dismissal state owned by the Luau root.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct SlashCursor {
    active_index: Option<usize>,
    dismissed_for: Option<(Option<String>, String)>,
}

impl SlashCursor {
    fn is_dismissed(&self, draft_key: Option<&str>, text: &str) -> bool {
        self.dismissed_for.as_ref().is_some_and(|(key, value)| {
            key.as_deref() == draft_key && value == text
        })
    }

    fn mark_dismissed(&mut self, draft_key: Option<&str>, text: &str) {
        self.dismissed_for =
            Some((draft_key.map(str::to_owned), text.to_owned()));
        self.active_index = None;
    }

    fn clear_dismissed(&mut self) {
        self.dismissed_for = None;
    }

    fn move_active(&mut self, delta: isize, count: usize) -> Option<usize> {
        if count == 0 {
            self.active_index = None;
            return None;
        }
        let current = self.active_index.unwrap_or(0).min(count - 1) as isize;
        let next = (current + delta).rem_euclid(count as isize) as usize;
        self.active_index = Some(next);
        self.active_index
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ResolvedCommand {
    Builtin,
    Plugin {
        plugin: String,
        raw_name: String,
        has_popover: bool,
    },
}

#[derive(Clone, PartialEq)]
pub(crate) struct ComposerSlash {
    project: Option<String>,
    draft_key: Option<String>,
    open: bool,
    active_index: Option<usize>,
    items: Vec<String>,
    has_provider_popover: bool,
    command_meta: BTreeMap<String, ResolvedCommand>,
}

fn canonical_command_name(raw: &str) -> String {
    if raw.starts_with('/') {
        raw.to_owned()
    } else {
        format!("/{raw}")
    }
}

fn plugin_allowed_in_catalog(
    workspace: &HeadlessWorkspace,
    plugin_name: &str,
) -> bool {
    if workspace.synced.catalog.plugins.is_empty() {
        return true;
    }
    workspace
        .synced
        .catalog
        .plugins
        .iter()
        .any(|info| info.name == plugin_name)
}

fn collect_plugin_commands(
    state: &RuneShellState,
    workspace: &HeadlessWorkspace,
    project: Option<&str>,
    compact: bool,
) -> Vec<(String, heiko_ui_plugin::registry::CommandInfo)> {
    if state.remote_connection().is_some() {
        let key = ViewKey {
            view: WireView::Commands {
                project: project.map(str::to_owned),
            },
            layout: Layout::of(compact, state.screen_width()),
        };
        return match workspace.views.get(&key) {
            Some(Built::Commands { commands }) => commands.clone(),
            _ => Vec::new(),
        };
    }

    let mut out = Vec::new();
    for plugin in registry().plugins() {
        let plugin_name = plugin.name();
        if !plugin_allowed_in_catalog(workspace, plugin_name) {
            continue;
        }
        // Fresh per-plugin default: PluginValue memoizes its first concrete type
        // in a OnceLock, so sharing one across plugins panics on downcast.
        let no_data = PluginValue::default();
        let data = workspace
            .synced
            .catalog
            .plugin_data
            .get(plugin_name)
            .unwrap_or(&no_data);
        let project_ctx = project.and_then(|id| {
            workspace
                .synced
                .catalog
                .projects
                .iter()
                .find(|entry| !entry.hidden && entry.id.0 == id)
                .and_then(|entry| {
                    entry.plugins.get(plugin_name).map(|value| (id, value))
                })
        });
        for info in plugin.commands(CommandsAt {
            data,
            project: project_ctx,
        }) {
            out.push((plugin_name.to_owned(), info));
        }
    }
    out
}

fn has_provider_popover(
    state: &RuneShellState,
    workspace: &HeadlessWorkspace,
    compact: bool,
    plugin_name: &str,
    raw_name: &str,
    args: &str,
) -> bool {
    let run_id = workspace.composer_target_run();
    if state.remote_connection().is_some() {
        let key = ViewKey {
            view: WireView::Popover {
                plugin: plugin_name.to_owned(),
                command: raw_name.to_owned(),
                args: args.to_owned(),
                run: run_id,
            },
            layout: Layout::of(compact, state.screen_width()),
        };
        return matches!(workspace.views.get(&key), Some(Built::Tree { .. }));
    }

    if !plugin_allowed_in_catalog(workspace, plugin_name) {
        return false;
    }
    let Some(plugin) = registry().get(plugin_name) else {
        return false;
    };
    let run_view = run_id
        .as_ref()
        .and_then(|id| workspace.synced.runs.iter().find(|run| &run.id == id));
    let empty_params = BTreeMap::new();
    let (tree, _reqs) = plugins::with_plugin(
        state,
        plugin.as_ref(),
        run_view,
        &empty_params,
        |p, env| p.command_popover(raw_name, args, env),
    );
    tree.is_some()
}

fn verify_live_plugin_command(
    state: &RuneShellState,
    expected_project: Option<&str>,
    plugin_name: &str,
    raw_name: &str,
    compact: bool,
) -> bool {
    let canonical = canonical_command_name(raw_name);
    state.with_workspace(|workspace| {
        let active_project = workspace
            .active_project_id()
            .map(|id| id.as_str().to_owned());
        if active_project.as_deref() != expected_project {
            return false;
        }
        collect_plugin_commands(
            state,
            workspace,
            active_project.as_deref(),
            compact,
        )
        .into_iter()
        .any(|(owner, info)| {
            owner == plugin_name
                && (info.name == raw_name
                    || canonical_command_name(&info.name) == canonical)
        })
    })
}

impl ComposerSlash {
    /// Captures the bounded, project-scoped slash suggestion state for the
    /// current composer input.
    pub(crate) fn capture(
        state: &RuneShellState,
        workspace: &HeadlessWorkspace,
        compact: bool,
        cursor: &SlashCursor,
    ) -> Self {
        let project = workspace
            .active_project_id()
            .map(|id| id.as_str().to_owned());
        let draft_key = state.composer_draft_key.clone();

        let mut all_items: Vec<String> = Vec::new();
        let mut command_meta: BTreeMap<String, ResolvedCommand> =
            BTreeMap::new();

        for cmd in SLASH_COMMANDS {
            if all_items.len() >= MAX_ITEMS {
                break;
            }
            let name = cmd.name.to_owned();
            command_meta.insert(name.clone(), ResolvedCommand::Builtin);
            all_items.push(name);
        }

        for (plugin_name, info) in collect_plugin_commands(
            state,
            workspace,
            project.as_deref(),
            compact,
        ) {
            if all_items.len() >= MAX_ITEMS {
                break;
            }
            let name = canonical_command_name(&info.name);
            if command_meta.contains_key(&name) {
                continue;
            }
            command_meta.insert(
                name.clone(),
                ResolvedCommand::Plugin {
                    plugin: plugin_name,
                    raw_name: info.name,
                    has_popover: info.popover,
                },
            );
            all_items.push(name);
        }

        let toolbar_open = state.composer_popover == ComposerPopover::Slash;
        let dismissed =
            cursor.is_dismissed(draft_key.as_deref(), &state.composer.text);
        let trimmed = state.composer.text.trim_start();
        let builtin_active = !state.slash_suggestions().is_empty();

        let (open, items, has_popover) = if toolbar_open {
            (!all_items.is_empty(), all_items, false)
        } else if !state.composer_popover.is_open()
            && !dismissed
            && trimmed.starts_with('/')
        {
            if let Some(split) = trimmed.find(char::is_whitespace) {
                let token = &trimmed[..split];
                let args = trimmed[split..].trim_start();
                let popover = matches!(
                    command_meta.get(token),
                    Some(ResolvedCommand::Plugin {
                        plugin,
                        raw_name,
                        has_popover: true,
                    }) if has_provider_popover(
                        state,
                        workspace,
                        compact,
                        plugin,
                        raw_name,
                        args,
                    )
                );
                (false, Vec::new(), popover)
            } else {
                let query = trimmed.to_ascii_lowercase();
                let filtered: Vec<String> = all_items
                    .into_iter()
                    .filter(|name| {
                        name.to_ascii_lowercase().starts_with(&query)
                    })
                    .collect();
                let has_builtin_match = filtered.iter().any(|name| {
                    matches!(
                        command_meta.get(name),
                        Some(ResolvedCommand::Builtin)
                    )
                });
                // Respect RuneShellState's native dismissal flag when built-ins match.
                if has_builtin_match && !builtin_active {
                    (false, Vec::new(), false)
                } else {
                    (!filtered.is_empty(), filtered, false)
                }
            }
        } else {
            (false, Vec::new(), false)
        };

        let active_index = if open && !items.is_empty() {
            Some(cursor.active_index.unwrap_or(0).min(items.len() - 1))
        } else {
            None
        };

        Self {
            project,
            draft_key,
            open,
            active_index,
            items,
            has_provider_popover: has_popover,
            command_meta,
        }
    }

    /// Dismisses the slash popover without altering the draft text.
    fn dismiss(&self, state: &mut RuneShellState, cursor: &mut SlashCursor) {
        let _ = state.dismiss_slash_suggestions();
        cursor.mark_dismissed(self.draft_key.as_deref(), &state.composer.text);
    }

    /// Consumes a selected slash command with exact built-in vs plugin rules.
    fn apply_select(
        &self,
        state: &mut RuneShellState,
        name: &str,
        cursor: &mut SlashCursor,
        compact: bool,
    ) -> bool {
        // Never consume or dispatch a slash command while IME composition is active.
        if state.composer.is_composing() {
            return false;
        }
        let Some(resolved) = self.command_meta.get(name) else {
            return false;
        };
        match resolved {
            ResolvedCommand::Builtin => {
                cursor.clear_dismissed();
                cursor.active_index = None;
                state.apply(ShellAction::ApplySlashCommand(name.to_owned()));
                true
            }
            ResolvedCommand::Plugin {
                plugin,
                raw_name,
                has_popover,
            } => {
                if !verify_live_plugin_command(
                    state,
                    self.project.as_deref(),
                    plugin,
                    raw_name,
                    compact,
                ) {
                    return false;
                }
                if *has_popover {
                    reset_slash_ui(state, cursor);
                    state.set_composer_text(format!("{name} "));
                    return true;
                }
                if state.remote_connection().is_some() {
                    reset_slash_ui(state, cursor);
                    state.clear_composer_draft_in_workspace();
                    emit_plugin_act(
                        state,
                        plugin.clone(),
                        json!({
                            "command": raw_name,
                            "args": "",
                            "project": self.project,
                        }),
                    );
                    return true;
                }
                let Some(registered) = registry().get(plugin) else {
                    return false;
                };
                let run_view = state.with_workspace(|ws| {
                    let run_id = ws.composer_target_run()?;
                    ws.synced.runs.iter().find(|run| run.id == run_id).cloned()
                });
                let empty_params = BTreeMap::new();
                let (handled, requests) = plugins::with_plugin(
                    state,
                    registered.as_ref(),
                    run_view.as_ref(),
                    &empty_params,
                    |p, env| {
                        p.run_command(
                            raw_name,
                            "",
                            self.project.as_deref(),
                            env,
                        )
                    },
                );
                if !handled {
                    return false;
                }
                reset_slash_ui(state, cursor);
                state.clear_composer_draft_in_workspace();
                for (who, req) in requests {
                    plugins::apply_plugin_request(state, who, req);
                }
                true
            }
        }
    }

    /// Handles Up/Down/Enter/Escape while preserving native editing priority
    /// and never intercepting keys during active IME composition.
    pub(crate) fn handle_key_preview(
        &self,
        state: &mut RuneShellState,
        event: &KeyEvent,
        cursor: &mut SlashCursor,
        compact: bool,
    ) -> bool {
        if state.composer.is_composing() {
            return false;
        }
        if !self.open && !self.has_provider_popover {
            return false;
        }
        match event.key {
            Key::Escape => {
                self.dismiss(state, cursor);
                true
            }
            Key::Down if self.open && !self.items.is_empty() => {
                cursor.move_active(1, self.items.len());
                true
            }
            Key::Up if self.open && !self.items.is_empty() => {
                cursor.move_active(-1, self.items.len());
                true
            }
            Key::Enter
                if self.open
                    && !self.items.is_empty()
                    && event.mods == Mods::default() =>
            {
                let index =
                    self.active_index.unwrap_or(0).min(self.items.len() - 1);
                let name = self.items[index].clone();
                self.apply_select(state, &name, cursor, compact)
            }
            _ => false,
        }
    }
}

fn reset_slash_ui(state: &mut RuneShellState, cursor: &mut SlashCursor) {
    let _ = state.dismiss_slash_suggestions();
    cursor.clear_dismissed();
    cursor.active_index = None;
}

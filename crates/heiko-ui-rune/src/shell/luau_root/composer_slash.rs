//! Host projection, guards, keyboard traversal, and command consumption for
//! composer slash suggestions (issue #337).

use std::{collections::BTreeMap, sync::Arc};

use heiko_ui_client::composer_slash::{
    Action,
    Binding,
    CommandItem,
    CommandOwner,
    MAX_ITEMS,
    View,
};
use heiko_ui_plugin::{
    CommandsAt,
    PluginValue,
    tree::Node as PluginNode,
    wire::{Built, Layout, View as WireView, ViewKey},
};
use heiko_ui_state::{
    plugins::{Origin, intern, registry},
    workspace::{WorkspaceEvent, headless::HeadlessWorkspace},
};
use rune::{El, Key, KeyEvent, Mods};
use serde_json::json;

use super::{
    canonical_digest as digest,
    display_capped as display,
    scoped_plugin::{Mounted, Scope},
};
use crate::{
    machines::ComposerPopover,
    plugins,
    state::{RuneShellState, SLASH_COMMANDS, ShellAction},
};

pub(super) const BUILTIN_PACKAGE: &str = "heiko";
pub(super) const PROVIDER_POPOVER_SLOT: &str =
    heiko_ui_client::composer_slash::PROVIDER_POPOVER_SLOT;
pub(super) const FETCH_PREFIX: &str = "composer-slash/";

/// Ephemeral slash popover selection and dismissal state owned by the Luau root.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct SlashCursor {
    pub(super) active_index: Option<usize>,
    dismissed_for: Option<(Option<String>, String)>,
}

impl SlashCursor {
    pub(super) fn is_dismissed(
        &self,
        draft_key: Option<&str>,
        text: &str,
    ) -> bool {
        self.dismissed_for.as_ref().is_some_and(|(key, value)| {
            key.as_deref() == draft_key && value == text
        })
    }

    pub(super) fn mark_dismissed(
        &mut self,
        draft_key: Option<&str>,
        text: &str,
    ) {
        self.dismissed_for =
            Some((draft_key.map(str::to_owned), text.to_owned()));
        self.active_index = None;
    }

    pub(super) fn clear_dismissed(&mut self) {
        self.dismissed_for = None;
    }

    pub(super) fn move_active(
        &mut self,
        delta: isize,
        count: usize,
    ) -> Option<usize> {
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

/// Sealed provider-owned popover tree mounted under its originating plugin.
#[derive(Clone, PartialEq)]
pub(super) struct ProviderPopover {
    pub(super) provider: &'static str,
    pub(super) command: String,
    pub(super) tree: Arc<PluginNode>,
    pub(super) origin: Origin,
    pub(super) scope: Scope,
}

#[derive(Clone, PartialEq)]
pub(super) struct ComposerSlash {
    pub(super) project: Option<String>,
    pub(super) draft_key: Option<String>,
    pub(super) view: View,
    pub(super) provider_popover: Option<ProviderPopover>,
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
    if state.remote_page_connection().is_some() {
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

    let no_data = PluginValue::default();
    let mut out = Vec::new();
    for plugin in registry().plugins() {
        let plugin_name = plugin.name();
        if !plugin_allowed_in_catalog(workspace, plugin_name) {
            continue;
        }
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

fn resolve_provider_popover(
    state: &RuneShellState,
    workspace: &HeadlessWorkspace,
    project: Option<&str>,
    compact: bool,
    plugin_name: &str,
    raw_name: &str,
    args: &str,
) -> Option<ProviderPopover> {
    let run_id = workspace.composer_target_run();
    let scope = Scope::new(state, workspace.route().clone(), project);
    let origin = Origin {
        run: run_id.clone(),
        params: BTreeMap::new(),
    };
    if state.remote_page_connection().is_some() {
        let key = ViewKey {
            view: WireView::Popover {
                plugin: plugin_name.to_owned(),
                command: raw_name.to_owned(),
                args: args.to_owned(),
                run: run_id,
            },
            layout: Layout::of(compact, state.screen_width()),
        };
        let Some(Built::Tree { tree }) = workspace.views.get(&key) else {
            return None;
        };
        return Some(ProviderPopover {
            provider: intern(plugin_name),
            command: raw_name.to_owned(),
            tree: Arc::new(tree.clone()),
            origin,
            scope,
        });
    }

    if !plugin_allowed_in_catalog(workspace, plugin_name) {
        return None;
    }
    let plugin = registry().get(plugin_name)?;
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
    let tree = tree?;
    Some(ProviderPopover {
        provider: plugin.name(),
        command: raw_name.to_owned(),
        tree: Arc::new(tree),
        origin,
        scope,
    })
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
    /// Captures the bounded, project-scoped slash suggestion view and any
    /// active provider-owned popover for the current composer state.
    pub(super) fn capture(
        state: &RuneShellState,
        workspace: &HeadlessWorkspace,
        compact: bool,
        cursor: &SlashCursor,
    ) -> Self {
        let project = workspace
            .active_project_id()
            .map(|id| id.as_str().to_owned());
        let draft_key = state.composer_draft_key.clone();

        let mut all_items: Vec<CommandItem> = Vec::new();
        let mut command_meta: BTreeMap<String, ResolvedCommand> =
            BTreeMap::new();

        for cmd in SLASH_COMMANDS {
            if all_items.len() >= MAX_ITEMS {
                break;
            }
            let name = cmd.name.to_owned();
            command_meta.insert(name.clone(), ResolvedCommand::Builtin);
            all_items.push(CommandItem {
                name,
                hint: cmd.hint.to_owned(),
                summary: cmd.summary.to_owned(),
                owner: CommandOwner {
                    package: BUILTIN_PACKAGE.to_owned(),
                    plugin: None,
                },
                popover_mount: None,
            });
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
            let hint = if info.args.is_empty() {
                name.clone()
            } else {
                format!("{name} {}", display(&info.args, 80))
            };
            let summary = display(&info.hint, 160);
            let popover_mount =
                info.popover.then(|| PROVIDER_POPOVER_SLOT.to_owned());
            command_meta.insert(
                name.clone(),
                ResolvedCommand::Plugin {
                    plugin: plugin_name.clone(),
                    raw_name: info.name,
                    has_popover: info.popover,
                },
            );
            all_items.push(CommandItem {
                name,
                hint,
                summary,
                owner: CommandOwner {
                    package: plugin_name.clone(),
                    plugin: Some(plugin_name),
                },
                popover_mount,
            });
        }

        let toolbar_open = state.composer_popover == ComposerPopover::Slash;
        let dismissed =
            cursor.is_dismissed(draft_key.as_deref(), &state.composer.text);
        let trimmed = state.composer.text.trim_start();
        let builtin_active = !state.slash_suggestions().is_empty();

        let (open, items, provider_popover) = if toolbar_open {
            (!all_items.is_empty(), all_items, None)
        } else if !state.composer_popover.is_open()
            && !dismissed
            && trimmed.starts_with('/')
        {
            if let Some(split) = trimmed.find(char::is_whitespace) {
                let token = &trimmed[..split];
                let args = trimmed[split..].trim_start();
                let popover =
                    command_meta.get(token).and_then(
                        |resolved| match resolved {
                            ResolvedCommand::Plugin {
                                plugin,
                                raw_name,
                                has_popover: true,
                            } => resolve_provider_popover(
                                state,
                                workspace,
                                project.as_deref(),
                                compact,
                                plugin,
                                raw_name,
                                args,
                            ),
                            _ => None,
                        },
                    );
                (false, Vec::new(), popover)
            } else {
                let query = trimmed.to_ascii_lowercase();
                let filtered: Vec<CommandItem> = all_items
                    .into_iter()
                    .filter(|item| {
                        item.name.to_ascii_lowercase().starts_with(&query)
                    })
                    .collect();
                let has_builtin_match =
                    filtered.iter().any(|item| item.owner.plugin.is_none());
                // Respect RuneShellState's native dismissal flag when built-ins match.
                if has_builtin_match && !builtin_active {
                    (false, Vec::new(), None)
                } else {
                    (!filtered.is_empty(), filtered, None)
                }
            }
        } else {
            (false, Vec::new(), None)
        };

        let active_index = if open && !items.is_empty() {
            Some(cursor.active_index.unwrap_or(0).min(items.len() - 1))
        } else {
            None
        };
        let provider_popover_mount = provider_popover
            .as_ref()
            .map(|_| PROVIDER_POPOVER_SLOT.to_owned());

        let revision = digest((
            &project,
            &draft_key,
            open,
            active_index,
            &items,
            &provider_popover_mount,
        ));

        let view = View {
            revision,
            open,
            active_index,
            items,
            provider_popover_mount,
        };

        Self {
            project,
            draft_key,
            view,
            provider_popover,
            command_meta,
        }
    }

    pub(super) fn admits(&self, binding: &Binding) -> bool {
        self.view.admits(binding)
    }

    /// Applies a validated client binding. Returns `false` when rejected.
    pub(super) fn apply(
        &self,
        state: &mut RuneShellState,
        binding: &Binding,
        cursor: &mut SlashCursor,
        compact: bool,
    ) -> bool {
        if !self.admits(binding) {
            return false;
        }
        match &binding.action {
            Action::Toggle => {
                if state.composer_popover == ComposerPopover::Slash
                    || self.view.open
                {
                    cursor.mark_dismissed(
                        self.draft_key.as_deref(),
                        &state.composer.text,
                    );
                } else {
                    cursor.clear_dismissed();
                    cursor.active_index = Some(0);
                }
                state.apply(ShellAction::ToggleComposerPopover(
                    ComposerPopover::Slash,
                ));
                true
            }
            Action::Dismiss => {
                self.dismiss(state, cursor);
                true
            }
            Action::Select { name } => {
                self.apply_select(state, name, cursor, compact)
            }
        }
    }

    /// Dismisses the slash popover without altering the draft text.
    pub(super) fn dismiss(
        &self,
        state: &mut RuneShellState,
        cursor: &mut SlashCursor,
    ) {
        let _ = state.dismiss_slash_suggestions();
        cursor.mark_dismissed(self.draft_key.as_deref(), &state.composer.text);
    }

    /// Consumes a selected slash command with exact built-in vs plugin rules.
    pub(super) fn apply_select(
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
                    let _ = state.dismiss_slash_suggestions();
                    cursor.clear_dismissed();
                    cursor.active_index = None;
                    state.set_composer_text(format!("{name} "));
                    return true;
                }
                if state.remote_page_connection().is_some() {
                    let _ = state.dismiss_slash_suggestions();
                    cursor.clear_dismissed();
                    cursor.active_index = None;
                    state.clear_composer_draft_in_workspace();
                    state.pending_workspace_events.push(
                        WorkspaceEvent::PluginAct {
                            plugin: plugin.clone(),
                            action: json!({
                                "command": raw_name,
                                "args": "",
                                "project": self.project,
                            }),
                            asker: None,
                            setup_scope: None,
                            request: None,
                        },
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
                let _ = state.dismiss_slash_suggestions();
                cursor.clear_dismissed();
                cursor.active_index = None;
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
    pub(super) fn handle_key_preview(
        &self,
        state: &mut RuneShellState,
        event: &KeyEvent,
        cursor: &mut SlashCursor,
        compact: bool,
    ) -> bool {
        if state.composer.is_composing() {
            return false;
        }
        if !self.view.open && self.view.provider_popover_mount.is_none() {
            return false;
        }
        match event.key {
            Key::Escape => {
                self.dismiss(state, cursor);
                true
            }
            Key::Down if self.view.open && !self.view.items.is_empty() => {
                cursor.move_active(1, self.view.items.len());
                true
            }
            Key::Up if self.view.open && !self.view.items.is_empty() => {
                cursor.move_active(-1, self.view.items.len());
                true
            }
            Key::Enter
                if self.view.open
                    && !self.view.items.is_empty()
                    && event.mods == Mods::default() =>
            {
                let index = self
                    .view
                    .active_index
                    .unwrap_or(0)
                    .min(self.view.items.len() - 1);
                let name = self.view.items[index].name.clone();
                self.apply_select(state, &name, cursor, compact)
            }
            _ => false,
        }
    }

    /// Renders the sealed provider-owned popover subtree under its original
    /// plugin owner.
    pub(super) fn draw_provider_popover(
        &self,
        state: &RuneShellState,
        mounted: &Mounted,
        width: f32,
    ) -> Option<El> {
        let popover = self.provider_popover.as_ref()?;
        if !mounted.matches(&popover.scope, popover.provider) {
            return None;
        }
        Some(plugins::plugin_tree_scoped(
            state,
            popover.provider,
            &format!("composer-slash-popover-{}", popover.command),
            &popover.tree,
            popover.origin.clone(),
            width,
            None,
            mounted.tree_scope(),
        ))
    }
}

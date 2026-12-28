//! The same command list drives visible choices and dispatch. Resolve the
//! name in the active catalog again when a rendered button is clicked.

use std::collections::{BTreeMap, BTreeSet};

use heiko_ui_plugin::{CommandsAt, PluginValue};
use heiko_ui_state::plugins::registry;

use super::{RuneShellState, SLASH_COMMANDS};
use crate::{
    machines::ComposerPopover,
    plugins,
    shell::luau_root::plugin_scope_denied,
};

#[derive(Clone, PartialEq, Eq)]
enum Action {
    Builtin,
    Plugin {
        plugin: &'static str,
        name: String,
        popover: bool,
    },
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Command {
    pub name: String,
    pub hint: String,
    pub summary: String,
    action: Action,
}

impl Command {
    pub(crate) fn key(&self) -> String {
        format!("slash-{}", self.name.trim_start_matches('/'))
    }
}

impl RuneShellState {
    fn commands(&self) -> Vec<Command> {
        let mut choices: Vec<_> = SLASH_COMMANDS
            .iter()
            .map(|command| Command {
                name: command.name.into(),
                hint: command.hint.into(),
                summary: command.summary.into(),
                action: Action::Builtin,
            })
            .collect();
        let mut seen: BTreeSet<_> =
            choices.iter().map(|item| item.name.clone()).collect();
        self.with_workspace(|ws| {
            let catalog = &ws.synced.catalog;
            let owner =
                catalog.projects.iter().find(|entry| entry.id == ws.project);
            for plugin in registry().plugins() {
                let id = plugin.name();
                if plugin_scope_denied(self, ws, id)
                    || (!catalog.plugins.is_empty()
                        && !catalog
                            .plugins
                            .iter()
                            .any(|entry| entry.name == id))
                {
                    continue;
                }
                // Each plugin decodes its own data type into a cached value.
                let empty = PluginValue::default();
                let data = catalog.plugin_data.get(id).unwrap_or(&empty);
                let key = ws.project.to_string();
                let project = owner.and_then(|owner| {
                    Some((key.as_str(), owner.plugins.get(id)?))
                });
                for info in plugin.commands(CommandsAt { data, project }) {
                    let name =
                        format!("/{}", info.name.trim_start_matches('/'));
                    if name == "/" || !seen.insert(name.clone()) {
                        continue;
                    }
                    choices.push(Command {
                        name,
                        hint: info.args,
                        summary: info.hint,
                        action: Action::Plugin {
                            plugin: id,
                            name: info.name,
                            popover: info.popover,
                        },
                    });
                }
            }
        });
        choices
    }

    pub(crate) fn slash_suggestions(&self) -> Vec<Command> {
        if self.composer_popover == ComposerPopover::Slash {
            return self.commands();
        }
        let text = self.composer.text.trim_start();
        if self.composer_popover.is_open()
            || self.slash_index.is_none()
            || !text.starts_with('/')
            || text.contains(char::is_whitespace)
        {
            return Vec::new();
        }
        let query = text.to_ascii_lowercase();
        self.commands()
            .into_iter()
            .filter(|item| item.name.to_ascii_lowercase().starts_with(&query))
            .collect()
    }

    pub(crate) fn selected_slash(&self, count: usize) -> usize {
        self.slash_index
            .unwrap_or_default()
            .min(count.saturating_sub(1))
    }

    pub(crate) fn move_slash_selection(
        &mut self,
        forward: bool,
    ) -> Option<String> {
        let items = self.slash_suggestions();
        let count = items.len();
        if count == 0 {
            return None;
        }
        let index = self.selected_slash(count);
        let next = (index + if forward { 1 } else { count - 1 }) % count;
        self.slash_index = Some(next);
        Some(items[next].key())
    }

    pub(crate) fn select_slash(&mut self, choice: &Command) {
        if self.composer.is_composing()
            || !self.slash_suggestions().contains(choice)
        {
            return;
        }
        self.dismiss_slash_suggestions();
        if matches!(choice.action, Action::Plugin { popover: true, .. })
            || !self.consume_command(choice, "")
        {
            self.set_composer_text(format!("{} ", choice.name));
        }
    }

    pub(super) fn submit_command(&mut self, prompt: &str) -> bool {
        if !prompt.starts_with('/') {
            return false;
        }
        let (token, args) = prompt
            .split_once(char::is_whitespace)
            .unwrap_or((prompt, ""));
        self.commands()
            .into_iter()
            .find(|item| item.name == token)
            .is_some_and(|command| {
                self.consume_command(&command, args.trim_start())
            })
    }

    fn consume_command(&mut self, command: &Command, args: &str) -> bool {
        let Action::Plugin { plugin, name, .. } = &command.action else {
            return self.consume_builtin_slash_command(&command.name);
        };
        let Some(registered) = registry().get(plugin) else {
            return false;
        };
        let (project, run) = self.with_workspace(|ws| {
            let run = ws
                .composer_target_run()
                .and_then(|id| ws.synced.runs.iter().find(|r| r.id == id))
                .cloned();
            (ws.project, run)
        });
        let (handled, requests) = plugins::with_plugin(
            self,
            registered.as_ref(),
            run.as_ref(),
            &BTreeMap::new(),
            |p, env| p.run_command(name, args, Some(&project.to_string()), env),
        );
        if handled {
            self.clear_composer_draft_in_workspace();
            for (who, request) in requests {
                plugins::apply_plugin_request(self, who, request);
            }
        }
        handled
    }
}

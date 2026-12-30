//! The same command list drives visible choices and dispatch. Resolve the
//! stable binding in the active catalog when a rendered button is clicked.

use std::collections::{BTreeMap, BTreeSet};

use heiko_ui_plugin::{CommandTarget, PluginValue};
use heiko_ui_state::{plugins::registry, route::Route};

use super::RuneShellState;
use crate::{
    ShellAction,
    machines::ComposerPopover,
    plugins,
    shell::luau_root::plugin_scope_denied,
};

#[derive(Clone, PartialEq, Eq)]
enum Action {
    ClearDraft,
    Models,
    Prompt(heiko_ui_plugin::OwnerId),
    Bound {
        plugin: &'static str,
        key: String,
    },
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
    fn local(name: &str, summary: &str, action: Action) -> Self {
        Self {
            name: name.into(),
            hint: String::new(),
            summary: summary.into(),
            action,
        }
    }

    #[cfg(test)]
    pub(crate) fn for_test(name: &str, hint: &str, summary: &str) -> Self {
        Self {
            name: name.into(),
            hint: hint.into(),
            summary: summary.into(),
            action: Action::ClearDraft,
        }
    }

    pub(crate) fn key(&self) -> String {
        format!("slash-{}", self.name.trim_start_matches('/'))
    }
}

impl RuneShellState {
    fn commands(&self) -> Vec<Command> {
        // Local commands can open controls before the catalog allows a launch.
        if !self.with_workspace(|ws| {
            matches!(ws.route(), Route::NewRun)
                || ws.composer_target().is_some()
        }) {
            return Vec::new();
        }
        let mut choices = vec![
            Command::local("/models", "Open model selection", Action::Models),
            Command::local("/clear", "Clear the draft", Action::ClearDraft),
        ];
        let mut seen: BTreeSet<_> =
            choices.iter().map(|item| item.name.clone()).collect();
        self.with_workspace(|ws| {
            let catalog = &ws.synced.catalog;
            let owner = ws
                .composer_target()
                .and_then(|target| target.run())
                .map_or(ws.owner, |run| run.owner);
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
                for info in plugin.commands(data, owner, catalog.owner(owner)) {
                    let name =
                        format!("/{}", info.name.trim_start_matches('/'));
                    if name == "/" || !seen.insert(name.clone()) {
                        continue;
                    }
                    choices.push(Command {
                        name,
                        hint: info.args,
                        summary: info.hint,
                        action: match info.target {
                            CommandTarget::Prompt => Action::Prompt(owner),
                            CommandTarget::Bound(key) => {
                                Action::Bound { plugin: id, key }
                            }
                            CommandTarget::Named { popover } => {
                                Action::Plugin {
                                    plugin: id,
                                    name: info.name,
                                    popover,
                                }
                            }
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
        if self.composer.is_composing() {
            return;
        }
        // Resolve the captured action, never another agent now using its name.
        let Some(current) = self.slash_suggestions().into_iter().find(|row| {
            matches!(choice.action, Action::Bound { .. })
                && row.action == choice.action
                || row == choice
        }) else {
            return;
        };
        self.dismiss_slash_suggestions();
        if matches!(current.action, Action::Bound { .. } | Action::Prompt(_)) {
            // Picking an agent or skill fills the readable command. Arguments remain
            // editable, and only explicit submission sends them.
            if let Some(draft) = self.composer_draft_key.clone() {
                self.set_composer_text(format!("{} ", current.name));
                self.slash_choices.insert(draft, current);
            }
        } else if matches!(current.action, Action::Plugin { popover: true, .. })
            || !self.consume_command(&current, "")
        {
            self.set_composer_text(format!("{} ", current.name));
        }
    }

    /// The dispatch key is local to a draft. Changing its command token
    /// explicitly starts a new lookup. Editing arguments keeps the binding.
    pub(super) fn update_slash_choice(&mut self) {
        self.slash_error = None;
        if let Some(key) = &self.composer_draft_key
            && let Some(choice) = self.slash_choices.get(key)
            && self.composer.text.split_whitespace().next()
                != Some(choice.name.as_str())
        {
            self.slash_choices.remove(key);
        }
    }

    pub(super) fn submit_command(&mut self, prompt: &str) -> bool {
        if !prompt.starts_with('/') {
            return false;
        }
        let (token, args) = prompt
            .split_once(char::is_whitespace)
            .unwrap_or((prompt, ""));
        let commands = self.commands();
        let current = commands.iter().find(|item| item.name == token);
        if let Some(key) = &self.composer_draft_key
            && let Some(picked) = self.slash_choices.get(key)
            && picked.name == token
            && current.is_none_or(|row| row.action != picked.action)
        {
            self.slash_error = Some(
                "This agent command changed. Choose it again before sending.",
            );
            return true;
        }
        if let Some(command) = current {
            return self.consume_command(command, args.trim_start());
        }
        // Unknown qualified commands and bare agent command names must not
        // fall through as a normal prompt to the current conversation.
        if token.contains(':')
            || commands.iter().any(|row| {
                matches!(row.action, Action::Bound { .. })
                    && row
                        .name
                        .split_once(':')
                        .is_some_and(|(name, _)| name == token)
            })
        {
            self.slash_error =
                Some("Choose an agent command from the slash menu.");
            return true;
        }
        false
    }

    fn consume_command(&mut self, command: &Command, args: &str) -> bool {
        let (plugin, name) = match &command.action {
            Action::Prompt(_) => return false,
            Action::ClearDraft => {
                self.clear_composer_draft_in_workspace();
                if let Some(key) = self.active_draft_key() {
                    self.draft_media.clear(&key);
                }
                return true;
            }
            Action::Models => {
                self.clear_composer_draft_in_workspace();
                self.apply(ShellAction::Navigate(Route::Models));
                return true;
            }
            Action::Plugin { plugin, name, .. } => (plugin, name),
            Action::Bound { plugin, key } => (plugin, key),
        };
        let Some(registered) = registry().get(plugin) else {
            return false;
        };
        let run = self.with_workspace(|ws| {
            ws.composer_target()
                .and_then(|target| target.run())
                .cloned()
        });
        let (handled, requests) = plugins::with_plugin(
            self,
            registered.as_ref(),
            run.as_ref(),
            &BTreeMap::new(),
            |p, env| p.run_command(name, args, env),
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

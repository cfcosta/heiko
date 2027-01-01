//! The same command list drives visible choices and dispatch. Resolve the
//! stable binding in the active catalog when a rendered button is clicked.

use std::collections::{BTreeMap, BTreeSet};

use heiko_ui_plugin::{
    CommandTarget,
    ListedCommand,
    OwnerId,
    PluginValue,
    agents::inbox_draft_key,
};
use heiko_ui_state::{
    plugins::registry,
    route::Route,
    workspace::headless::HeadlessWorkspace,
};
use rune::TextEdit;

use super::RuneShellState;
use crate::{
    ShellAction,
    machines::ComposerPopover,
    plugins,
    shell::luau_root::{plugin_scope_denied, read_overview},
};

#[derive(Clone, PartialEq, Eq)]
enum Action {
    ClearDraft,
    Models,
    Prompt(OwnerId),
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

/// What a row of the agent chat's menu does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChatAction {
    ClearDraft,
    Settings,
    /// The message begins with the command, for its arguments to follow.
    Write,
}

/// A row of the menu in an agent's chat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ChatCommand {
    pub name: String,
    pub hint: String,
    pub summary: String,
    pub action: ChatAction,
}

impl ChatCommand {
    fn new(name: &str, hint: &str, summary: &str, action: ChatAction) -> Self {
        Self {
            name: format!("/{}", name.trim_start_matches('/')),
            hint: hint.into(),
            summary: summary.into(),
            action,
        }
    }

    pub(crate) fn key(&self) -> String {
        format!("team-slash-{}", self.name.trim_start_matches('/'))
    }

    /// `text` as a message that begins with this command. What the person
    /// wrote stays, except for a command that it began with.
    fn begin(&self, text: &str) -> String {
        let rest = text.trim_start();
        let rest = if rest.starts_with('/') {
            rest.split_once(char::is_whitespace).map_or("", |(_, r)| r)
        } else {
            rest
        };
        format!("{} {}", self.name, rest.trim_start())
    }
}

/// The row after or before `index` of `count`, around the ends.
fn step_row(index: usize, count: usize, forward: bool) -> Option<usize> {
    let by = if forward { 1 } else { count.checked_sub(1)? };
    (index + by).checked_rem(count)
}

/// The command that `text` is the beginning of, for a menu to complete.
fn typed_command(text: &str) -> Option<String> {
    let text = text.trim_start();
    (text.starts_with('/') && !text.contains(char::is_whitespace))
        .then(|| text.to_ascii_lowercase())
}

impl RuneShellState {
    /// The commands each plugin lists for `owner`.
    fn offered(
        &self,
        ws: &HeadlessWorkspace,
        owner: OwnerId,
    ) -> Vec<(&'static str, ListedCommand)> {
        let catalog = &ws.synced.catalog;
        let mut offered = Vec::new();
        for plugin in registry().plugins() {
            let id = plugin.name();
            if plugin_scope_denied(self, ws, id)
                || (!catalog.plugins.is_empty()
                    && !catalog.plugins.iter().any(|entry| entry.name == id))
            {
                continue;
            }
            // Each plugin decodes its own data type into a cached value.
            let empty = PluginValue::default();
            let data = catalog.plugin_data.get(id).unwrap_or(&empty);
            let listed = plugin.commands(data, owner, catalog.owner(owner));
            offered.extend(listed.into_iter().map(|info| (id, info)));
        }
        offered
    }

    /// What the chat of the agent on show offers: its own commands, then its
    /// skills. A command that another plugin runs belongs to a session.
    fn chat_commands(&self) -> Vec<ChatCommand> {
        self.with_workspace(|ws| {
            let Some(agent) = read_overview(ws).and_then(|o| o.owner(ws.owner))
            else {
                return Vec::new();
            };
            let mut choices = vec![
                ChatCommand::new(
                    "clear",
                    "",
                    "Clear the draft",
                    ChatAction::ClearDraft,
                ),
                ChatCommand::new(
                    "settings",
                    "",
                    "Open agent settings",
                    ChatAction::Settings,
                ),
            ];
            choices.extend(agent.commands().map(|(name, hint)| {
                ChatCommand::new(
                    name,
                    hint.unwrap_or_default(),
                    "Agent command",
                    ChatAction::Write,
                )
            }));
            choices.extend(
                self.offered(ws, ws.owner)
                    .into_iter()
                    .filter(|(_, info)| info.target == CommandTarget::Prompt)
                    .map(|(_, info)| {
                        // Every skill takes the same words, so a hint on each
                        // row would only take room from what it is for.
                        ChatCommand::new(
                            &info.name,
                            "",
                            &info.hint,
                            ChatAction::Write,
                        )
                    }),
            );
            let mut seen = BTreeSet::new();
            choices.retain(|item| seen.insert(item.name.clone()));
            choices
        })
    }

    fn chat_draft_key(&self) -> Option<String> {
        self.with_workspace(|ws| {
            Some(inbox_draft_key(read_overview(ws)?.owner(ws.owner)?.id))
        })
    }

    /// The rows of the agent chat's menu: all of them from its button, or
    /// those that the command being typed can become.
    pub(crate) fn chat_suggestions(&self) -> Vec<ChatCommand> {
        if self.team_composer_popover == ComposerPopover::Slash {
            return self.chat_commands();
        }
        if self.team_composer_popover.is_open()
            || self.chat_slash_index.is_none()
        {
            return Vec::new();
        }
        let typed = self
            .chat_draft_key()
            .and_then(|key| typed_command(&self.plugin_inputs.get(&key)?.text));
        let Some(typed) = typed else {
            return Vec::new();
        };
        let mut choices = self.chat_commands();
        choices
            .retain(|item| item.name.to_ascii_lowercase().starts_with(&typed));
        choices
    }

    pub(crate) fn selected_chat_slash(&self, count: usize) -> usize {
        self.chat_slash_index
            .unwrap_or_default()
            .min(count.saturating_sub(1))
    }

    pub(crate) fn move_chat_selection(
        &mut self,
        forward: bool,
    ) -> Option<String> {
        let items = self.chat_suggestions();
        let next = step_row(
            self.selected_chat_slash(items.len()),
            items.len(),
            forward,
        )?;
        self.chat_slash_index = Some(next);
        Some(items[next].key())
    }

    /// Typing takes over from the button's menu, at its first row.
    pub(crate) fn chat_input_changed(&mut self) {
        if self.team_composer_popover == ComposerPopover::Slash {
            self.team_composer_popover.close();
        }
        self.chat_slash_index = Some(0);
    }

    pub(crate) fn dismiss_chat_suggestions(&mut self) -> bool {
        if self.chat_suggestions().is_empty() {
            return false;
        }
        self.close_chat_menu();
        true
    }

    /// Closes the menu, which opens at its first row the next time.
    fn close_chat_menu(&mut self) {
        if self.team_composer_popover == ComposerPopover::Slash {
            self.team_composer_popover.close();
        }
        self.chat_slash_index = None;
    }

    /// Puts the picked command at the start of the message, which only
    /// sending sends.
    pub(crate) fn write_chat_command(&mut self, choice: &ChatCommand) {
        let Some(key) = self.chat_draft_key() else {
            return;
        };
        // A new edit in its place would drop the cursor from the input.
        let edit = self
            .plugin_inputs
            .entry(key)
            .or_insert_with(|| TextEdit::new(""));
        edit.replace_text(choice.begin(&edit.text));
        // The new text has no suggestions, so there is nothing to dismiss.
        self.close_chat_menu();
    }

    fn commands(&self) -> Vec<Command> {
        // Local commands can open controls before the catalog allows a launch.
        if !self.with_workspace(|ws| ws.composer_target().is_some()) {
            return Vec::new();
        }
        let mut choices = vec![
            Command::local("/models", "Open model selection", Action::Models),
            Command::local("/clear", "Clear the draft", Action::ClearDraft),
        ];
        let mut seen: BTreeSet<_> =
            choices.iter().map(|item| item.name.clone()).collect();
        self.with_workspace(|ws| {
            let owner = ws.composer_target().map_or(ws.owner, |run| run.owner);
            for (id, info) in self.offered(ws, owner) {
                let name = format!("/{}", info.name.trim_start_matches('/'));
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
                        CommandTarget::Named { popover } => Action::Plugin {
                            plugin: id,
                            name: info.name,
                            popover,
                        },
                    },
                });
            }
        });
        choices
    }

    pub(crate) fn slash_suggestions(&self) -> Vec<Command> {
        if self.composer_popover == ComposerPopover::Slash {
            return self.commands();
        }
        if self.composer_popover.is_open() || self.slash_index.is_none() {
            return Vec::new();
        }
        let Some(query) = typed_command(&self.composer.text) else {
            return Vec::new();
        };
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
        let next =
            step_row(self.selected_slash(items.len()), items.len(), forward)?;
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
        let run = self.with_workspace(|ws| ws.composer_target().cloned());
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

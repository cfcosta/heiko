//! Slash commands and composer popovers declared by Luau plugins.

use heiko_ui_data::assets::Icon;
use heiko_ui_plugin::{
    ListedCommand,
    ViewCx,
    tree::{Node, draft_key},
};
use serde_json::{Value, json};

use super::{LuauPluginsUi, actions::luau_action, embed::embed};
use crate::{EntryState, Overview};

/// The active plugins' slash commands, for the composer's menu.
pub(super) fn commands(overview: &Overview) -> Vec<ListedCommand> {
    overview
        .plugins
        .iter()
        .filter_map(|entry| {
            let EntryState::Active {
                declaration, app, ..
            } = &entry.state
            else {
                return None;
            };
            Some((entry.name.as_str(), declaration, app.as_deref()))
        })
        .flat_map(|(name, declaration, app)| {
            let declared = declaration.commands.iter();
            let listed = app.into_iter().flat_map(|app| &app.commands);
            declared.chain(listed).map(move |command| ListedCommand {
                name: command.name.clone(),
                hint: if command.description.is_empty() {
                    name.to_owned()
                } else {
                    command.description.clone()
                },
                args: command.args.clone(),
                icon: Icon::named(&command.icon).unwrap_or(Icon::Plug),
                popover: command.popover.is_some(),
            })
        })
        .collect()
}

/// What a prompt that is a plugin's command is about, for the run's
/// title: `/name args` reads as its `args`, its leading `--flag value`
/// pairs dropped, and one quoted string as what it says. Only its first
/// line counts, and a name is a command's: lower case letters, digits,
/// `-` and `_`, a letter first.
pub fn read_command(prompt: &str) -> Option<String> {
    let line = prompt.lines().next()?.trim();
    let rest = line.strip_prefix('/')?;
    let (name, mut rest) = rest.split_once(char::is_whitespace)?;
    let named = name.chars().next().is_some_and(|c| c.is_ascii_lowercase())
        && name.chars().all(|c| {
            c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_'
        });
    if !named {
        return None;
    }
    rest = rest.trim_start();
    while rest.starts_with("--") {
        let mut words = rest.splitn(3, char::is_whitespace);
        words.next();
        words.next();
        rest = words.next().unwrap_or_default().trim_start();
    }
    let said = unquote(rest).unwrap_or_else(|| {
        rest.split_whitespace().collect::<Vec<_>>().join(" ")
    });
    (!said.trim().is_empty()).then_some(said)
}

/// What a quoted string says, when `text` is exactly one: `"`, then
/// characters with `\"`, `\\`, `\n` and `\r` escaped, then `"`.
fn unquote(text: &str) -> Option<String> {
    let mut chars = text.strip_prefix('"')?.chars();
    let mut out = String::new();
    loop {
        match chars.next()? {
            '"' => return chars.as_str().is_empty().then_some(out),
            '\\' => out.push(match chars.next()? {
                '"' => '"',
                '\\' => '\\',
                'n' => '\n',
                'r' => '\r',
                _ => return None,
            }),
            c => out.push(c),
        }
    }
}

/// The active plugin whose command `command` is, and the command.
pub(super) fn command_of<'a>(
    overview: &'a Overview,
    command: &str,
) -> Option<(&'a str, &'a crate::CommandSpec)> {
    overview.plugins.iter().find_map(|entry| {
        let EntryState::Active {
            declaration, app, ..
        } = &entry.state
        else {
            return None;
        };
        let spec = declaration
            .commands
            .iter()
            .chain(app.iter().flat_map(|app| &app.commands))
            .find(|c| c.name == command)?;
        Some((entry.name.as_str(), spec))
    })
}

/// The popover of `command` while it is written: its pieces, as there
/// is a decider key or not.
pub(super) fn command_popover(
    command: &str,
    _args: &str,
    view: &mut ViewCx<'_, LuauPluginsUi>,
) -> Option<Node> {
    let keyed = heiko_decide::keyed(view);
    let (plugin, spec) = command_of(view.data, command)?;
    let popover = spec.popover.as_ref()?;
    let pieces = if keyed {
        &popover.decide
    } else {
        &popover.no_decide
    };
    Some(embed(pieces, plugin))
}

/// The ids of the inputs among `pieces`, at any depth.
pub(super) fn input_ids(pieces: &Value, ids: &mut Vec<String>) {
    match pieces {
        Value::Object(piece) => {
            if piece.get("piece").and_then(Value::as_str) == Some("input")
                && let Some(id) = piece.get("id").and_then(Value::as_str)
            {
                ids.push(id.to_owned());
            }
            piece.values().for_each(|value| input_ids(value, ids));
        }
        Value::Array(pieces) => {
            pieces.iter().for_each(|value| input_ids(value, ids));
        }
        _ => {}
    }
}

/// What the inputs of `command`'s popover say, by id: their drafts, as
/// the interface keeps them.
pub(super) fn drafts(
    plugin: &str,
    spec: &crate::CommandSpec,
    view: &ViewCx<'_, LuauPluginsUi>,
) -> serde_json::Map<String, Value> {
    let mut ids = Vec::new();
    if let Some(popover) = &spec.popover {
        input_ids(&popover.decide, &mut ids);
        input_ids(&popover.no_decide, &mut ids);
    }
    ids.into_iter()
        .filter_map(|id| {
            let draft = view.ui_value(&draft_key(&format!("{plugin}/{id}")))?;
            Some((id, draft.as_str()?.into()))
        })
        .collect()
}

/// `/command args`: the plugin whose command it is carries it out on the
/// run it was typed in, as its action `/command`, with what its
/// popover's inputs say.
pub(super) fn run_command(
    command: &str,
    args: &str,
    _project: Option<&str>,
    view: &mut ViewCx<'_, LuauPluginsUi>,
) {
    let Some((plugin, drafts)) = command_of(view.data, command)
        .map(|(plugin, spec)| (plugin.to_owned(), drafts(plugin, spec, view)))
    else {
        return;
    };
    // Outside a chat, on no run and no state: what it keeps is dropped,
    // and what it asks the interface, such as sending a message, starts
    // a chat.
    let run = view.run.map(|run| run.id.0.to_string()).unwrap_or_default();
    // A run no plugin has drawn in yet starts from no state.
    let state = view.state.cloned().unwrap_or_default();
    luau_action(
        &plugin,
        &format!("/{command}"),
        &json!({ "text": args, "drafts": drafts }),
        Some((run, view.run.map(super::actions::RunAt::of), state)),
        view,
    );
}

/// `/plugin <what>`: a chat in the plugins repository, with the skill
/// loaded and the person's words as its task.
pub(super) fn start_plugin_chat(
    args: &str,
    view: &mut ViewCx<'_, LuauPluginsUi>,
) {
    if args.is_empty() {
        view.handle.composer("/plugin ");
        return;
    }
    // Its project's id is given by the host, never made from its name.
    let Some(project) = view.data.own_project.clone() else {
        view.handle
            .note("The plugins repository is not listed yet.");
        return;
    };
    view.handle
        .start(project, format!("/{} {args}", crate::SKILL));
}

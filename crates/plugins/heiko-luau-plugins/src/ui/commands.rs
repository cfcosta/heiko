//! Slash commands and composer popovers declared by Luau plugins.

use heiko_ui_data::assets::Icon;
use heiko_ui_plugin::{
    CommandTarget,
    ListedCommand,
    OwnerId,
    OwnerInfo,
    ViewCx,
    tree::{Node, draft_key},
};
use serde_json::{Value, json};

use super::{LuauPluginsUi, actions::luau_action, embed::embed};
use crate::{ActivePackage, Overview};

/// The active plugins' slash commands, for the composer's menu.
pub(super) fn commands(
    overview: &Overview,
    owner: OwnerId,
    info: Option<&OwnerInfo>,
) -> Vec<ListedCommand> {
    let mut commands = available(overview, owner)
        .map(|(package, command)| ListedCommand {
            target: CommandTarget::Named {
                popover: command.popover.is_some(),
            },
            name: command.name.clone(),
            hint: if command.description.is_empty() {
                package.name.to_owned()
            } else {
                command.description.clone()
            },
            args: command.args.clone(),
            icon: Icon::named(&command.icon).unwrap_or(Icon::Plug),
        })
        .collect::<Vec<_>>();
    // Picking a skill writes a prompt for the current conversation. No
    // agent command, plugin action or read of another workspace is involved.
    if owner.agent().is_some()
        && let Some(package) = overview.package(crate::names::SKILLS)
        && matches!(
            package.origin,
            crate::PluginOrigin::BuiltIn {
                overridden: false,
                ..
            }
        )
        && let Some(skills) =
            info.and_then(|i| i.data.0.get(crate::names::SKILLS))
        && let Some(names) = skills["commands"].as_object()
    {
        commands.extend(names.iter().filter_map(|(name, hint)| {
            Some(ListedCommand {
                target: CommandTarget::Prompt,
                name: name.clone(),
                hint: hint.as_str()?.to_owned(),
                args: "what to do".into(),
                icon: Icon::Skill,
            })
        }));
    }
    commands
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
    owner: OwnerId,
    command: &str,
) -> Option<(ActivePackage<'a>, &'a crate::CommandSpec)> {
    available(overview, owner).find(|(_, spec)| spec.name == command)
}

fn available(
    overview: &Overview,
    owner: OwnerId,
) -> impl Iterator<Item = (ActivePackage<'_>, &crate::CommandSpec)> {
    overview
        .active()
        .filter(move |p| {
            owner == OwnerId::Personal || p.name != crate::names::SKILLS
        })
        .flat_map(|plugin| {
            plugin
                .declaration
                .commands
                .iter()
                .chain(plugin.app.into_iter().flat_map(|app| &app.commands))
                .map(move |spec| (plugin, spec))
        })
}

pub(super) fn command_popover(
    command: &str,
    _args: &str,
    view: &mut ViewCx<'_, LuauPluginsUi>,
) -> Option<Node> {
    let keyed = heiko_decide::keyed(view);
    let (plugin, spec) = command_of(
        view.data,
        view.run.map_or(OwnerId::Personal, |run| run.owner),
        command,
    )?;
    let popover = spec.popover.as_ref()?;
    let pieces = if keyed {
        &popover.decide
    } else {
        &popover.no_decide
    };
    Some(embed(pieces, plugin.name))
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
    view: &mut ViewCx<'_, LuauPluginsUi>,
) {
    let Some((package, spec)) = command_of(
        view.data,
        view.run.map_or(OwnerId::Personal, |run| run.owner),
        command,
    ) else {
        return;
    };
    let drafts = drafts(package.name, spec, view);
    luau_action(
        package,
        &format!("/{command}"),
        &json!({ "text": args, "drafts": drafts }),
        view.run.map(|run| run.id.clone()),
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
    // Its owner's id is given by the host, never made from its name.
    let Some(checkout) = view.data.source.clone() else {
        view.handle
            .note("The plugins repository is not listed yet.");
        return;
    };
    view.handle.request(heiko_ui_plugin::Request::AuthorPlugin {
        checkout,
        text: format!("/{} {args}", crate::SKILL),
    });
}

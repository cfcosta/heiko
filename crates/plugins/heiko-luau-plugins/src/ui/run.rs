//! Run-level UI projections drawn from each Luau plugin's folded state.

use heiko_ui_data::assets::Icon;
use heiko_ui_plugin::{
    RowNote,
    step::{Body, Step},
    tree::Node,
};
use serde_json::Value;

use super::{
    State,
    embed::{LUAU, embed},
};
use crate::{Overview, ToolSpec};

/// What every plugin on in the run drew as `key` of its view, each in
/// its own actions; one under the other when several did.
/// The plan's field a plugin's view sets (`plan = { name, value }`):
/// the first plugin's that sets one, as its own.
pub(super) fn plan_field(state: &State) -> Option<heiko_ui_plugin::PlanField> {
    state
        .plugins
        .iter()
        .filter(|(_, plugin)| plugin.off.is_none())
        .find_map(|(name, plugin)| {
            let field = plugin.view.get("plan")?;
            Some(heiko_ui_plugin::PlanField {
                name: field["name"].as_str()?.to_owned(),
                value: field["value"].as_str()?.to_owned(),
                set_by: Some(name.clone()),
            })
        })
}

pub(super) fn drawn(state: &State, key: &str) -> Option<Node> {
    let mut trees: Vec<Node> = state
        .plugins
        .iter()
        .filter(|(_, plugin)| plugin.off.is_none())
        .filter_map(|(name, plugin)| {
            let piece =
                plugin.view.get(key).filter(|piece| !piece.is_null())?;
            Some(embed(piece, name))
        })
        .collect();
    match trees.len() {
        0 => None,
        1 => trees.pop(),
        _ => Some(Node::stack(trees)),
    }
}

/// What the run is doing now, from the first plugin by name whose view
/// says: `doing`, a line of text.
pub(super) fn doing(state: &State) -> Option<String> {
    state
        .plugins
        .values()
        .filter(|plugin| plugin.off.is_none())
        .find_map(|plugin| {
            let text = plugin.view.get("doing")?.as_str()?.trim();
            (!text.is_empty()).then(|| text.to_owned())
        })
}

/// What the composer answers, from the first plugin by name whose view
/// gives `composer_answer = { placeholder, action, args }`, neither word
/// empty: its action marked as the plugin's, carried out in the run.
pub(super) fn composer_answer(
    state: &State,
) -> Option<heiko_ui_plugin::points::ComposerAnswer> {
    state
        .plugins
        .iter()
        .filter(|(_, plugin)| plugin.off.is_none())
        .find_map(|(name, plugin)| {
            let answer = plugin.view.get("composer_answer")?;
            let word = |key: &str| {
                answer
                    .get(key)?
                    .as_str()
                    .map(str::trim)
                    .filter(|word| !word.is_empty())
            };
            Some(heiko_ui_plugin::points::ComposerAnswer {
                placeholder: word("placeholder")?.to_owned(),
                action: format!("{LUAU}{name}/{}", word("action")?),
                args: answer
                    .get("args")
                    .filter(|args| !args.is_null())
                    .cloned()
                    .unwrap_or(Value::Null),
            })
        })
}

/// What the first plugin by name whose view has `key` drew there: for a
/// place only one plugin may fill.
pub(super) fn first_drawn(state: &State, key: &str) -> Option<Node> {
    state
        .plugins
        .iter()
        .filter(|(_, plugin)| plugin.off.is_none())
        .find_map(|(name, plugin)| {
            let piece =
                plugin.view.get(key).filter(|piece| !piece.is_null())?;
            Some(embed(piece, name))
        })
}

/// What the plugins' views draw on another tool's card, the call
/// `call_id`: `place` (`badge`, beside its title, or `body`, under it) of
/// each view's `calls[call_id]`, together.
/// The run's pane, from the first plugin by name whose view has one:
/// `pane = { title, fresh, body }`, `fresh` growing with each new thing
/// it shows.
pub(super) fn pane(state: &State) -> Option<heiko_ui_plugin::points::PaneView> {
    state
        .plugins
        .iter()
        .filter(|(_, plugin)| plugin.off.is_none())
        .find_map(|(name, plugin)| {
            let pane =
                plugin.view.get("pane").filter(|pane| !pane.is_null())?;
            Some(heiko_ui_plugin::points::PaneView {
                title: pane["title"].as_str().unwrap_or(name).to_owned(),
                fresh: pane["fresh"].as_u64().unwrap_or_default(),
                body: embed(&pane["body"], name),
            })
        })
}

/// How the active plugin that adds the tool `tool` declares it.
pub(super) fn declared<'a>(
    overview: &'a Overview,
    tool: &str,
) -> Option<&'a ToolSpec> {
    overview
        .plugins
        .iter()
        .filter_map(|entry| entry.declaration.as_ref())
        .flat_map(|declaration| &declaration.tools)
        .find(|spec| spec.name == tool)
}

/// A step a plugin's Luau gave, its trees drawn with that plugin. One
/// that does not read as a step is an empty one.
pub(super) fn own_step(value: &Value, plugin: &str) -> Step {
    let mut raw = value.clone();
    let raw_tree = raw.as_object_mut().and_then(|obj| {
        let is_tree = obj
            .get("body")
            .and_then(|b| b.get("form"))
            .and_then(Value::as_str)
            == Some("tree");
        if is_tree { obj.remove("body") } else { None }
    });
    let raw_action = raw.as_object_mut().and_then(|obj| obj.remove("action"));
    let mut step: Step = serde_json::from_value(raw).unwrap_or_default();
    if let Some(body) = raw_tree {
        let node = body.get("node").unwrap_or(&Value::Null);
        let folds = body.get("folds").and_then(Value::as_bool).unwrap_or(false);
        let inset = body.get("inset").and_then(Value::as_bool).unwrap_or(false);
        step.body = Some(Body::Tree {
            node: Box::new(embed(node, plugin)),
            folds,
            inset,
        });
    }
    if let Some(action) = raw_action.filter(|a| !a.is_null()) {
        step.action = Some(embed(&action, plugin));
    }
    step
}

/// Lays what the first plugin by name whose view says it of the call
/// `call_id` over `step`: `calls = { [call_id] = { subject, receipt,
/// action, waits, line } }`, live; `action = false` takes the step's
/// own away, and `line = false` leaves the call no line. None when no
/// view says anything of it.
pub(super) fn over_step(
    state: &State,
    call_id: &str,
    step: &mut Step,
) -> Option<()> {
    state
        .plugins
        .iter()
        .filter(|(_, plugin)| plugin.off.is_none())
        .find_map(|(name, plugin)| {
            let call = plugin.view.get("calls")?.get(call_id)?;
            let field =
                |key: &str| call.get(key).filter(|value| !value.is_null());
            let keys = ["subject", "receipt", "action", "waits", "line"];
            if !keys.iter().any(|key| field(key).is_some()) {
                return None;
            }
            if let Some(subject) = field("subject").and_then(Value::as_str) {
                step.subject = Some(subject.to_owned());
            }
            if let Some(receipt) = field("receipt").and_then(|receipt| {
                serde_json::from_value(receipt.clone()).ok()
            }) {
                step.receipt = receipt;
            }
            // `action = false` takes the step's own away.
            match field("action") {
                Some(Value::Bool(false)) => step.action = None,
                Some(action) => step.action = Some(embed(action, name)),
                None => {}
            }
            if let Some(waits) = field("waits").and_then(Value::as_bool) {
                step.waits = waits;
            }
            if field("line").and_then(Value::as_bool) == Some(false) {
                step.lineless = true;
            }
            Some(())
        })
}

/// A plugin's note in the chat, as what its row says (ADR 0073, ADR
/// 0074): `{ text, tone, body, actions, receipt }` is its words in its
/// tone, then its actions, and its receipt at the line's end; with a
/// body, a line that opens on the body and then the actions, so the
/// words keep the line. None for a note that is a tree
/// of its own. A note with neither body nor actions that names its
/// `icon` (one of the interface's line icons) or its `state` (a step's)
/// is a step of `plugin`'s: the row a call has, with that icon.
pub(super) fn note_line(
    plugin: &str,
    key: &str,
    note: &Value,
) -> Option<Value> {
    if note.get("piece").is_some() {
        return None;
    }
    let text = note.get("text")?.as_str()?;
    let given = |name: &str| note.get(name).filter(|value| !value.is_null());
    let marked = given("icon").is_some() || given("state").is_some();
    if marked && given("body").is_none() && given("actions").is_none() {
        return Some(serde_json::json!({
            "piece": "step",
            "tool": plugin,
            "subject": text,
            "receipt": given("receipt").cloned().unwrap_or(Value::from("")),
            "state": given("state").cloned().unwrap_or(Value::from("done")),
            "icon": given("icon").cloned(),
        }));
    }
    // Words in a tone say so; the rest read as a call's subject does
    // (ADR 0074).
    let words = match given("tone").filter(|tone| *tone != "neutral") {
        Some(tone) => serde_json::json!({
            "piece": "toned",
            "text": text,
            "tone": tone,
            "mono": false,
        }),
        None => serde_json::json!({ "piece": "rich", "text": text }),
    };
    let actions = given("actions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    Some(match given("body") {
        Some(body) => {
            let mut under = vec![body.clone()];
            if !actions.is_empty() {
                under.push(
                    serde_json::json!({ "piece": "row", "children": actions }),
                );
            }
            serde_json::json!({
                "piece": "section",
                "id": format!("note-{key}"),
                "title": "",
                "small": true,
                "open": false,
                "lead": [words],
                "children": under,
            })
        }
        None => {
            let mut line = vec![words];
            line.extend(actions);
            // A receipt at the line's end, as a call's count is.
            if let Some(receipt) = given("receipt").and_then(Value::as_str) {
                line.push(serde_json::json!({ "piece": "spacer" }));
                line.push(
                    serde_json::json!({ "piece": "num", "text": receipt }),
                );
            }
            serde_json::json!({ "piece": "row", "children": line })
        }
    })
}

pub(super) fn on_card(
    state: &State,
    call_id: &str,
    place: &str,
) -> Option<Node> {
    let mut trees: Vec<Node> = state
        .plugins
        .iter()
        .filter(|(_, plugin)| plugin.off.is_none())
        .filter_map(|(name, plugin)| {
            let call = plugin.view.get("calls")?.get(call_id)?;
            let piece = call.get(place)?;
            (!piece.is_null()).then(|| embed(piece, name))
        })
        .collect();
    match trees.len() {
        0 => None,
        1 => trees.pop(),
        _ => Some(Node::stack(trees)),
    }
}

/// What the first plugin by name whose view gives `calls[call_id].stat`
/// says of a card (`CARD_STAT`): `{ name, state, tone }`.
pub(super) fn card_stat(
    state: &State,
    call_id: &str,
) -> Option<heiko_ui_plugin::PluginStatus> {
    state
        .plugins
        .values()
        .filter(|plugin| plugin.off.is_none())
        .find_map(|plugin| {
            let stat = plugin
                .view
                .get("calls")?
                .get(call_id)?
                .get("stat")
                .filter(|v| !v.is_null())?;
            let name = stat.get("name")?.as_str()?.to_owned();
            let state = stat.get("state")?.as_str()?.to_owned();
            let tone = stat.get("tone").and_then(Value::as_str).map_or(
                heiko_ui_data::theme::Tone::Quiet,
                heiko_ui_data::theme::Tone::from_luau_name,
            );
            Some(heiko_ui_plugin::PluginStatus { name, state, tone })
        })
}

/// How a person's message `text` draws, from the first plugin whose
/// view has it among its `messages`: the piece it gave, which an empty
/// stack makes nothing at all.
pub(super) fn user_message(state: &State, text: &str) -> Option<Node> {
    state
        .plugins
        .iter()
        .filter(|(_, plugin)| plugin.off.is_none())
        .find_map(|(name, plugin)| {
            let piece = plugin.view.get("messages")?.get(text)?;
            (!piece.is_null()).then(|| embed(piece, name))
        })
}

/// The run's row in the sidebar, from the first plugin whose view says
/// `row = { line, count?, tone?, icon?, phone_line?, waits? }`. `waits`
/// words the run's item in the inbox (ADR 0075): `{ line, prompt?,
/// answer? }`, `answer` being `{ label, action, args?, said? }`, one of
/// the plugin's actions, carried out on the run.
pub(super) fn row(state: &State) -> Option<RowNote> {
    state
        .plugins
        .iter()
        .filter(|(_, plugin)| plugin.off.is_none())
        .find_map(|(name, plugin)| {
            let row = plugin.view.get("row")?;
            let line = row["line"].as_str()?.to_owned();
            Some(RowNote {
                phone_line: Some(
                    row["phone_line"].as_str().unwrap_or(&line).to_owned(),
                ),
                line: Some(line),
                count: row["count"].as_str().map(str::to_owned),
                icon: row["icon"]
                    .as_str()
                    .and_then(Icon::named)
                    .unwrap_or(Icon::Plug),
                tone: row["tone"].as_str().map_or(
                    heiko_ui_data::theme::Tone::Quiet,
                    heiko_ui_data::theme::Tone::from_luau_name,
                ),
                waits: row_waits(name, &row["waits"]),
            })
        })
}

/// What `plugin`'s row says of its run's item in the inbox.
fn row_waits(plugin: &str, waits: &Value) -> Option<heiko_ui_plugin::RowWaits> {
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let answer = &waits["answer"];
    Some(heiko_ui_plugin::RowWaits {
        line: waits["line"].as_str()?.to_owned(),
        prompt: text(&waits["prompt"]),
        answer: match (answer["label"].as_str(), answer["action"].as_str()) {
            (Some(label), Some(action)) => {
                Some(heiko_ui_plugin::points::InboxAction {
                    label: label.to_owned(),
                    action: format!("{LUAU}{plugin}/{action}"),
                    args: answer["args"].clone(),
                    primary: true,
                    said: text(&answer["said"]),
                })
            }
            _ => None,
        },
    })
}

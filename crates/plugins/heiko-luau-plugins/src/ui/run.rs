//! Run-level UI projections drawn from each Luau plugin's folded state.

use heiko_ui_plugin::{
    step::{Body, Step},
    tree::Node,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    State,
    embed::{LUAU, embed},
};
use crate::{Overview, ToolSpec};

#[derive(Deserialize)]
struct RawComposerAnswer {
    placeholder: String,
    action: String,
    #[serde(default)]
    args: Value,
}

#[derive(Deserialize)]
struct RawPaneView {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    fresh: Option<u64>,
    #[serde(default)]
    body: Value,
}

#[derive(Deserialize)]
struct RawTreeBody {
    #[serde(default)]
    node: Value,
    #[serde(default)]
    folds: Option<bool>,
    #[serde(default)]
    inset: Option<bool>,
}

#[derive(Deserialize)]
struct RawCallOverlay {
    #[serde(default)]
    subject: Option<String>,
    #[serde(default)]
    receipt: Option<Value>,
    #[serde(default)]
    action: Option<Value>,
    #[serde(default)]
    waits: Option<bool>,
    #[serde(default)]
    line: Option<bool>,
}

#[derive(Deserialize)]
struct RawNote {
    text: String,
    #[serde(default)]
    icon: Option<Value>,
    #[serde(default)]
    state: Option<Value>,
    #[serde(default)]
    body: Option<Value>,
    #[serde(default)]
    actions: Option<Vec<Value>>,
    #[serde(default)]
    receipt: Option<Value>,
    #[serde(default)]
    tone: Option<Value>,
}

#[derive(Serialize)]
#[serde(tag = "piece", rename_all = "snake_case")]
enum NotePiece<'a> {
    Step {
        tool: &'a str,
        subject: &'a str,
        receipt: Value,
        state: Value,
        icon: Option<Value>,
    },
    Toned {
        text: &'a str,
        tone: Value,
        mono: bool,
    },
    Rich {
        text: &'a str,
    },
    Row {
        children: Vec<Value>,
    },
    Section {
        id: String,
        title: &'static str,
        small: bool,
        open: bool,
        lead: Vec<Value>,
        children: Vec<Value>,
    },
    Spacer {},
    Num {
        text: &'a str,
    },
}

#[derive(Deserialize)]
struct RawCardStat {
    name: String,
    state: String,
    #[serde(default)]
    tone: Option<String>,
}

fn to_value<T: Serialize>(value: &T) -> Value {
    serde_json::to_value(value).expect("infallible serialization")
}

/// What every plugin on in the run drew as `key` of its view, each in
/// its own actions; one under the other when several did.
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

/// What every plugin on in the run drew for its inspector, each in a tab of
/// its own.
pub(super) fn panels(
    state: &State,
    overview: &Overview,
) -> Vec<heiko_ui_plugin::points::InspectorPanel> {
    let on = state
        .plugins
        .iter()
        .filter(|(_, plugin)| plugin.off.is_none());
    on.filter_map(|(name, plugin)| {
        let piece = plugin
            .view
            .get("inspector")
            .filter(|piece| !piece.is_null())?;
        Some(heiko_ui_plugin::points::InspectorPanel {
            by: name.clone(),
            title: called(overview, name),
            body: embed(piece, name),
        })
    })
    .collect()
}

/// What a person calls the plugin: its row of the sidebar, or its
/// package's name in words, "Ship gate" for `ship-gate`.
fn called(overview: &Overview, name: &str) -> String {
    let declared = overview.package(name).map(|package| package.declaration);
    let row = declared.and_then(|declared| {
        let own = declared.owner_nav.as_ref().map(|row| &row.label);
        own.or(declared.nav.as_ref().map(|row| &row.label))
    });
    if let Some(label) = row {
        return label.clone();
    }
    let words = name
        .strip_prefix("heiko-")
        .unwrap_or(name)
        .replace('-', " ");
    let mut letters = words.chars();
    letters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(letters).collect()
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
            let raw: RawComposerAnswer =
                serde_json::from_value(answer.clone()).ok()?;
            let placeholder = raw.placeholder.trim();
            let action = raw.action.trim();
            (!placeholder.is_empty() && !action.is_empty()).then(|| {
                heiko_ui_plugin::points::ComposerAnswer {
                    placeholder: placeholder.to_owned(),
                    action: format!("{LUAU}{name}/{action}"),
                    args: raw.args,
                }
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
pub(super) fn pane(
    state: &State,
    overview: &Overview,
) -> Option<heiko_ui_plugin::points::PaneView> {
    state
        .plugins
        .iter()
        .filter(|(_, plugin)| plugin.off.is_none())
        .find_map(|(name, plugin)| {
            let pane =
                plugin.view.get("pane").filter(|pane| !pane.is_null())?;
            let raw: RawPaneView = serde_json::from_value(pane.clone()).ok()?;
            Some(heiko_ui_plugin::points::PaneView {
                title: raw.title.unwrap_or_else(|| called(overview, name)),
                fresh: raw.fresh.unwrap_or_default(),
                body: embed(&raw.body, name),
            })
        })
}

/// How the active plugin that adds the tool `tool` declares it.
pub(super) fn declared<'a>(
    overview: &'a Overview,
    tool: &str,
) -> Option<&'a ToolSpec> {
    overview
        .active()
        .flat_map(|package| &package.declaration.tools)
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
    if let Some(body) = raw_tree
        && let Ok(tree) = serde_json::from_value::<RawTreeBody>(body)
    {
        step.body = Some(Body::Tree {
            node: Box::new(embed(&tree.node, plugin)),
            folds: tree.folds.unwrap_or(false),
            inset: tree.inset.unwrap_or(false),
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
            let raw: RawCallOverlay =
                serde_json::from_value(call.clone()).ok()?;
            if raw.subject.is_none()
                && raw.receipt.is_none()
                && raw.action.is_none()
                && raw.waits.is_none()
                && raw.line.is_none()
            {
                return None;
            }
            if let Some(subject) = raw.subject {
                step.subject = Some(subject);
            }
            if let Some(receipt) = raw
                .receipt
                .and_then(|receipt| serde_json::from_value(receipt).ok())
            {
                step.receipt = receipt;
            }
            // `action = false` takes the step's own away.
            match raw.action {
                Some(Value::Bool(false)) => step.action = None,
                Some(action) => step.action = Some(embed(&action, name)),
                None => {}
            }
            if let Some(waits) = raw.waits {
                step.waits = waits;
            }
            if raw.line == Some(false) {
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
    let raw: RawNote = serde_json::from_value(note.clone()).ok()?;
    let marked = raw.icon.is_some() || raw.state.is_some();
    if marked && raw.body.is_none() && raw.actions.is_none() {
        return Some(to_value(&NotePiece::Step {
            tool: plugin,
            subject: &raw.text,
            receipt: raw.receipt.unwrap_or_else(|| Value::from("")),
            state: raw.state.unwrap_or_else(|| Value::from("done")),
            icon: raw.icon,
        }));
    }
    // Words in a tone say so; the rest read as a call's subject does
    // (ADR 0074).
    let words = match raw.tone.filter(|tone| *tone != "neutral") {
        Some(tone) => to_value(&NotePiece::Toned {
            text: &raw.text,
            tone,
            mono: false,
        }),
        None => to_value(&NotePiece::Rich { text: &raw.text }),
    };
    let actions = raw.actions.unwrap_or_default();
    Some(match raw.body {
        Some(body) => {
            let mut under = vec![body];
            if !actions.is_empty() {
                under.push(to_value(&NotePiece::Row { children: actions }));
            }
            to_value(&NotePiece::Section {
                id: format!("note-{key}"),
                title: "",
                small: true,
                open: false,
                lead: vec![words],
                children: under,
            })
        }
        None => {
            let mut line = vec![words];
            line.extend(actions);
            // A receipt at the line's end, as a call's count is.
            if let Some(Value::String(receipt)) = raw.receipt {
                line.push(to_value(&NotePiece::Spacer {}));
                line.push(to_value(&NotePiece::Num { text: &receipt }));
            }
            to_value(&NotePiece::Row { children: line })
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
            let raw: RawCardStat = serde_json::from_value(stat.clone()).ok()?;
            let tone = raw.tone.as_deref().map_or(
                heiko_ui_data::theme::Tone::Quiet,
                heiko_ui_data::theme::Tone::from_luau_name,
            );
            Some(heiko_ui_plugin::PluginStatus {
                name: raw.name,
                state: raw.state,
                tone,
            })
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

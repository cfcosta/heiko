//! Per-run folded state of active Luau plugins (`State`, `PluginState`).

use std::collections::BTreeMap;

use heiko_ui_plugin::{CardMark, Fold, RunCx};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::Record;

/// Log lines a run keeps per plugin, the newest.
pub(super) const MAX_LOGS: usize = 200;

/// What a run's Luau plugins left, by plugin.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub plugins: BTreeMap<String, PluginState>,
    /// The notes plugins' views drew, by the anchor each was placed at
    /// in the transcript: the plugin, and the note's tree.
    #[serde(default)]
    pub notes: BTreeMap<String, (String, Value)>,
    /// What calls asked the person to allow, by call id.
    #[serde(default)]
    pub asks: BTreeMap<String, crate::Ask>,
    /// The rewrites its packages made, by the name each was given in
    /// the run: the package, what it says it did, and any expandable body.
    #[serde(default)]
    pub rewrites: BTreeMap<String, RewriteEntry>,
}

/// One package's named context rewrite in a run.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RewriteEntry {
    pub plugin: String,
    #[serde(default)]
    pub says: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<Value>,
}

/// One plugin's part in a run, as its records leave it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PluginState {
    /// What its `view` drew last: `{ status?, note?, card?, page? }`.
    pub view: Value,
    pub state: Value,
    /// Hooks that failed, and why, oldest first.
    pub errors: Vec<(String, String)>,
    /// Why it is off for the rest of the run, once it is.
    pub off: Option<String>,
    /// Calls it flagged, and why, by call id.
    pub flags: BTreeMap<String, String>,
    /// Calls its view marked on their cards, by call id: how, as the
    /// cards were last marked.
    #[serde(default)]
    pub marked: BTreeMap<String, CardMark>,
    pub logs: Vec<String>,
}

impl Fold for State {
    type Record = Record;

    fn apply(&mut self, record: Record, run: &mut dyn RunCx) {
        match record {
            Record::State { plugin, state } => self.of(plugin).state = state,
            Record::View { plugin, view } => {
                // A note goes where the run is when it first draws, and
                // stays there as later ones come.
                let note = view.get("note").filter(|note| !note.is_null());
                let last = self
                    .plugins
                    .get(&plugin)
                    .and_then(|part| part.view.get("note"));
                if let Some(note) = note.filter(|note| Some(*note) != last) {
                    let key = format!("note-{}", self.notes.len());
                    self.notes
                        .insert(key.clone(), (plugin.clone(), note.clone()));
                    run.transcript_by(&key, &plugin);
                }
                // Keyed notes: each goes where the run is when its key
                // first comes, and is drawn again there as it changes.
                for (key, note) in view
                    .get("notes")
                    .and_then(Value::as_object)
                    .into_iter()
                    .flatten()
                {
                    let anchor = format!("note-{plugin}-{key}");
                    let placed = self.notes.contains_key(&anchor);
                    if note.is_null() && !placed {
                        continue;
                    }
                    self.notes
                        .insert(anchor.clone(), (plugin.clone(), note.clone()));
                    if !placed {
                        run.transcript_by(&anchor, &plugin);
                    }
                }
                // A call its view marks shows so on its card, refused or
                // flagged, as a Rust plugin's verdict does.
                for (call_id, drawn) in view
                    .get("calls")
                    .and_then(Value::as_object)
                    .into_iter()
                    .flatten()
                {
                    // What a rewrite left of the call, and its result cut
                    // as it arrived, as a Rust plugin's fold says them.
                    match drawn.get("dropped").and_then(Value::as_str) {
                        Some("result") => {
                            run.dropped(
                                call_id,
                                heiko_ui_plugin::Dropped::Result,
                            );
                        }
                        Some("call") => {
                            run.dropped(
                                call_id,
                                heiko_ui_plugin::Dropped::Call,
                            );
                        }
                        _ => {}
                    }
                    if let Some(cut) = drawn
                        .get("cut")
                        .cloned()
                        .and_then(|cut| serde_json::from_value(cut).ok())
                    {
                        run.cut(call_id, cut);
                    }
                    let mark = match drawn.get("mark").and_then(Value::as_str) {
                        Some("blocked") => CardMark::Blocked {
                            reason: drawn["reason"]
                                .as_str()
                                .unwrap_or_default()
                                .to_owned(),
                            by: Some(plugin.clone()),
                        },
                        Some("flagged") => CardMark::Flagged,
                        _ => continue,
                    };
                    let part = self.of(plugin.clone());
                    if part.marked.get(call_id) != Some(&mark)
                        && run.mark(call_id, mark.clone())
                    {
                        part.marked.insert(call_id.clone(), mark);
                    }
                }
                self.of(plugin).view = view;
            }
            Record::Log { plugin, lines } => {
                let logs = &mut self.of(plugin).logs;
                logs.extend(lines);
                let over = logs.len().saturating_sub(MAX_LOGS);
                logs.drain(..over);
            }
            Record::Error {
                plugin,
                hook,
                error,
            } => self.of(plugin).errors.push((hook, error)),
            Record::Flag {
                plugin,
                call_id,
                reason,
            } => {
                self.of(plugin).flags.insert(call_id, reason);
            }
            Record::Off { plugin, why } => self.of(plugin).off = Some(why),
            Record::Rewrote { plugin, says, body } => {
                self.rewrote(plugin, says, body, run);
            }
            Record::Asked {
                plugin,
                call_id,
                title,
                text,
            } => {
                self.asks.insert(
                    call_id,
                    crate::Ask {
                        plugin,
                        title,
                        text,
                        outcome: crate::Outcome::Waiting,
                    },
                );
            }
            Record::Answered {
                call_id, outcome, ..
            } => {
                if let Some(ask) = self.asks.get_mut(&call_id) {
                    ask.outcome = outcome;
                }
            }
            // The mailbox's journal is the run's to take again after a
            // restart; an interface shows the state.
            Record::Checkpoint { .. }
            | Record::Taken { .. }
            | Record::Quiet { .. } => {}
        }
    }

    /// A stored rewrite of one of its packages is named as a live one
    /// was, from what its details keep.
    fn rewritten(&mut self, details: Value, run: &mut dyn RunCx) {
        let Some(plugin) = details["plugin"].as_str() else {
            return;
        };
        let says = details["says"].as_str().map(str::to_owned);
        let body = details.get("body").filter(|body| !body.is_null()).cloned();
        self.rewrote(plugin.to_owned(), says, body, run);
    }
}

impl State {
    /// Names the rewrite `plugin` made, saying `says` and carrying `body`,
    /// for the run to draw it.
    fn rewrote(
        &mut self,
        plugin: String,
        says: Option<String>,
        body: Option<Value>,
        run: &mut dyn RunCx,
    ) {
        let key = format!("rewrite-{}", self.rewrites.len());
        self.rewrites
            .insert(key.clone(), RewriteEntry { plugin, says, body });
        run.rewrite(&key);
    }

    fn of(&mut self, plugin: String) -> &mut PluginState {
        self.plugins.entry(plugin).or_default()
    }

    /// The run's line in the plugin list: each plugin's status, or that
    /// it is off or failing.
    pub fn status(&self) -> Option<String> {
        let lines: Vec<String> = self
            .plugins
            .iter()
            .map(|(name, plugin)| {
                if let Some(why) = &plugin.off {
                    return format!("{name}: off · {why}");
                }
                let status = &plugin.view["status"];
                let text = status["text"].as_str().unwrap_or("on");
                let mut line = format!("{name}: {text}");
                if let Some(detail) = status["detail"].as_str() {
                    line.push_str(&format!(" · {detail}"));
                }
                if !plugin.errors.is_empty() {
                    line.push_str(&format!(
                        " · {} failed",
                        plugin.errors.len()
                    ));
                }
                line
            })
            .collect();
        (!lines.is_empty()).then(|| lines.join("; "))
    }
}

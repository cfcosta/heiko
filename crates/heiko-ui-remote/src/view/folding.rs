//! Plugin state folding (`RunCx` implementation) and `RunView::{fold, restate}`.

use serde_json::Value;

use super::{CardMark, Dropped, Item, OutputCut, RunView, ToolState};

/// A run as a plugin's fold reaches it. With `anchors`, the plugin's
/// anchors go in; without, the fold only restates the plugin's state:
/// the anchors of what it restates are in the transcript already, or
/// belong to another run.
pub(super) struct Folding<'a> {
    pub(super) view: &'a mut RunView,
    pub(super) plugin: &'a str,
    pub(super) anchors: bool,
}

impl heiko_ui_plugin::RunCx for Folding<'_> {
    fn transcript(&mut self, key: &str) {
        if !self.anchors {
            return;
        }
        self.view.items.push(Item::Anchor {
            plugin: self.plugin.to_owned(),
            key: key.to_owned(),
        });
    }

    /// A nested call's anchor lands on the card of the model's call it
    /// came from.
    fn attach(&mut self, call_id: &str, key: &str) -> bool {
        let plugin = self.plugin.to_owned();
        let Some(card) = self.view.card_of_mut(call_id) else {
            return false;
        };
        if !self.anchors {
            return true;
        }
        let anchor = (plugin, key.to_owned());
        if !card.anchors.contains(&anchor) {
            card.anchors.push(anchor);
        }
        true
    }

    fn mark(&mut self, call_id: &str, mark: CardMark) -> bool {
        mark_card(self.view, self.plugin, call_id, mark)
    }

    fn dropped(&mut self, call_id: &str, dropped: Dropped) -> bool {
        self.view
            .tool_mut(call_id)
            .map(|card| card.dropped = Some(dropped))
            .is_some()
    }

    fn cut(&mut self, call_id: &str, cut: OutputCut) -> bool {
        self.view
            .tool_mut(call_id)
            .map(|card| card.cut = Some(Box::new(cut)))
            .is_some()
    }

    /// History placed the rewrite before its details were folded; live,
    /// the plugin names it before making it.
    fn rewrite(&mut self, key: &str) {
        if !self.anchors {
            return;
        }
        let plugin = self.plugin;
        let placed =
            self.view
                .items
                .iter_mut()
                .rev()
                .find_map(|item| match item {
                    Item::Rewrite {
                        plugin: by, key, ..
                    } if by == plugin => Some(key),
                    _ => None,
                });
        match placed {
            Some(unnamed @ None) => *unnamed = Some(key.to_owned()),
            _ => {
                self.view
                    .pending_rewrites
                    .insert(plugin.to_owned(), key.to_owned());
            }
        }
    }

    fn cards(&self) -> Vec<heiko_ui_plugin::CardInfo> {
        Folding::cards_of(self.view)
    }

    fn last_text(&self) -> Option<String> {
        self.view.last_text().map(str::to_owned)
    }

    fn turn(&self) -> u32 {
        self.view.turn
    }
}

/// Marks what `plugin` decided about the call `call_id` on its card. A
/// nested call's mark goes on its outermost card's data, for its row,
/// and leaves the card's own state alone (`heiko_ui_plugin::RunCx`).
fn mark_card(
    view: &mut RunView,
    plugin: &str,
    call_id: &str,
    mark: CardMark,
) -> bool {
    if view.tool(call_id).is_none() {
        let Some(card) = view.card_of_mut(call_id) else {
            return false;
        };
        std::sync::Arc::make_mut(&mut card.data)
            .mark_nested(call_id, plugin, mark);
        return true;
    }
    let Some(card) = view.tool_mut(call_id) else {
        return false;
    };
    let plugin = plugin.to_owned();
    card.state = match mark {
        CardMark::Blocked { reason, by } => ToolState::Blocked {
            plugin: by.unwrap_or(plugin),
            reason,
        },
        CardMark::Flagged => ToolState::Flagged { plugin },
    };
    true
}

impl Folding<'_> {
    /// `view`'s tool calls, in order, with the turn of each.
    pub(super) fn cards_of(view: &RunView) -> Vec<heiko_ui_plugin::CardInfo> {
        let mut turn = 1;
        let mut cards = Vec::new();
        for item in &view.items {
            match item {
                Item::TurnEnd { turn: ended } => turn = ended + 1,
                Item::Tool(card) => cards.push(heiko_ui_plugin::CardInfo {
                    call_id: card.call_id.clone(),
                    tool: card.tool.clone(),
                    args: card.args().clone(),
                    summary: card.summary.clone(),
                    size: card.size,
                    turn,
                }),
                _ => {}
            }
        }
        cards
    }
}

impl RunView {
    /// Folds a body `plugin` published (or the host stored for it) into
    /// the plugin's state in the run, through the plugin's own fold. A
    /// plugin the registry does not have folds nothing.
    pub fn fold(&mut self, plugin: &str, body: &Value) {
        let Some(erased) = crate::plugins::registry().get(plugin) else {
            return;
        };
        let mut state = self.plugin_states.remove(plugin).unwrap_or_default();
        erased.apply(
            &mut state,
            body,
            &mut Folding {
                view: self,
                plugin,
                anchors: true,
            },
        );
        self.plugin_states.insert(plugin.to_owned(), state);
    }

    /// `plugin`'s state in the run as `bodies` alone leave it, folded
    /// afresh without placing anchors: what a fork inherits, or what a
    /// change that could not be saved leaves.
    pub fn restate(&mut self, plugin: &str, bodies: &[Value]) {
        let Some(erased) = crate::plugins::registry().get(plugin) else {
            return;
        };
        let mut state = heiko_ui_plugin::PluginValue::default();
        for body in bodies {
            let mut folding = Folding {
                view: self,
                plugin,
                anchors: false,
            };
            erased.apply(&mut state, body, &mut folding);
        }
        // Nothing folded: no state, as before anything was published.
        if state.is_null() {
            self.plugin_states.remove(plugin);
        } else {
            self.plugin_states.insert(plugin.to_owned(), state);
        }
    }
}

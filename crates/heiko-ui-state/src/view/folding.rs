//! Plugin state folding (`RunCx` implementation) and `RunView::{fold, restate}`.

use heiko_ui_plugin::PluginValue;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{CardMark, Dropped, Item, OutputCut, RunView, ToolState};

/// One structural mutation a plugin's `fold` made to a [`RunView`] through
/// [`heiko_ui_plugin::RunCx`]. Broadcast from the computer to phones inside
/// [`crate::update::HostUpdate::PluginFolded`] so a pluginless phone keeps
/// identical transcript items, card marks/anchors/cuts/drops, and `AtKey`
/// indices on live updates without running plugin code locally.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub enum FoldEffect {
    #[n(0)]
    Transcript {
        #[n(0)]
        key: String,
        #[n(1)]
        #[serde(default)]
        by: Option<String>,
    },
    #[n(1)]
    Attach {
        #[n(0)]
        call_id: String,
        #[n(1)]
        key: String,
    },
    #[n(2)]
    Mark {
        #[n(0)]
        call_id: String,
        #[n(1)]
        mark: CardMark,
    },
    #[n(3)]
    Dropped {
        #[n(0)]
        call_id: String,
        #[n(1)]
        dropped: Dropped,
    },
    #[n(4)]
    Cut {
        #[n(0)]
        call_id: String,
        #[n(1)]
        cut: OutputCut,
    },
    #[n(5)]
    Rewrite {
        #[n(0)]
        key: String,
    },
}

/// A run as a plugin's fold reaches it. With `anchors`, the plugin's
/// anchors go in; without, the fold only restates the plugin's state:
/// the anchors of what it restates are in the transcript already, or
/// belong to another run.
pub(super) struct Folding<'a> {
    pub(super) view: &'a mut RunView,
    pub(super) plugin: &'a str,
    pub(super) anchors: bool,
    pub(super) effects: Vec<FoldEffect>,
}

impl Folding<'_> {
    /// Places the plugin's anchor `key` at the transcript's end, said
    /// `by` another when the plugin draws for it.
    fn place(&mut self, key: &str, by: Option<String>) {
        if !self.anchors {
            return;
        }
        self.view.items.push(Item::Anchor {
            plugin: self.plugin.to_owned(),
            key: key.to_owned(),
            by: by.clone(),
        });
        self.effects.push(FoldEffect::Transcript {
            key: key.to_owned(),
            by,
        });
    }
}

impl heiko_ui_plugin::RunCx for Folding<'_> {
    fn transcript(&mut self, key: &str) {
        self.place(key, None);
    }

    fn transcript_by(&mut self, key: &str, by: &str) {
        self.place(key, Some(by.to_owned()));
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
            self.effects.push(FoldEffect::Attach {
                call_id: call_id.to_owned(),
                key: key.to_owned(),
            });
        }
        true
    }

    fn mark(&mut self, call_id: &str, mark: CardMark) -> bool {
        let recorded = mark.clone();
        if mark_card(self.view, self.plugin, call_id, mark) {
            self.effects.push(FoldEffect::Mark {
                call_id: call_id.to_owned(),
                mark: recorded,
            });
            true
        } else {
            false
        }
    }

    fn dropped(&mut self, call_id: &str, dropped: Dropped) -> bool {
        let ok = self
            .view
            .tool_mut(call_id)
            .map(|card| card.dropped = Some(dropped))
            .is_some();
        if ok {
            self.effects.push(FoldEffect::Dropped {
                call_id: call_id.to_owned(),
                dropped,
            });
        }
        ok
    }

    fn cut(&mut self, call_id: &str, cut: OutputCut) -> bool {
        let recorded = cut.clone();
        let ok = self
            .view
            .tool_mut(call_id)
            .map(|card| card.cut = Some(Box::new(cut)))
            .is_some();
        if ok {
            self.effects.push(FoldEffect::Cut {
                call_id: call_id.to_owned(),
                cut: recorded,
            });
        }
        ok
    }

    /// History placed the rewrites before their details were folded,
    /// oldest first: each name goes to the plugin's oldest rewrite not
    /// named yet. Live, the plugin names it before making it, every one
    /// before it named already.
    fn rewrite(&mut self, key: &str) {
        if !self.anchors {
            return;
        }
        let plugin = self.plugin;
        let placed = self.view.items.iter_mut().find_map(|item| match item {
            Item::Rewrite {
                plugin: by,
                key: unnamed @ None,
                ..
            } if by == plugin => Some(unnamed),
            _ => None,
        });
        match placed {
            Some(unnamed) => *unnamed = Some(key.to_owned()),
            None => {
                self.view
                    .pending_rewrites
                    .insert(plugin.to_owned(), key.to_owned());
            }
        }
        self.effects.push(FoldEffect::Rewrite {
            key: key.to_owned(),
        });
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
        let _ = self.fold_collecting(plugin, body);
    }

    /// Like [`Self::fold`], returning the new folded state and every
    /// [`FoldEffect`] applied to this view so the computer can mirror
    /// them to pluginless phones.
    pub fn fold_collecting(
        &mut self,
        plugin: &str,
        body: &Value,
    ) -> Option<(Option<PluginValue>, Vec<FoldEffect>)> {
        let erased = crate::plugins::registry().get(plugin)?;
        let mut state = self.plugin_states.remove(plugin).unwrap_or_default();
        let mut folding = Folding {
            view: self,
            plugin,
            anchors: true,
            effects: Vec::new(),
        };
        erased.apply(&mut state, body, &mut folding);
        let effects = folding.effects;
        let recorded = state.clone();
        self.plugin_states.insert(plugin.to_owned(), state);
        Some((Some(recorded), effects))
    }

    /// `plugin`'s state in the run as `bodies` alone leave it, folded
    /// afresh without placing anchors: what a fork inherits, or what a
    /// change that could not be saved leaves.
    pub fn restate(&mut self, plugin: &str, bodies: &[Value]) {
        let _ = self.restate_collecting(plugin, bodies);
    }

    /// Like [`Self::restate`], returning the resulting state (`None`
    /// when null) and every [`FoldEffect`] applied to this view.
    pub(crate) fn restate_collecting(
        &mut self,
        plugin: &str,
        bodies: &[Value],
    ) -> Option<(Option<PluginValue>, Vec<FoldEffect>)> {
        let erased = crate::plugins::registry().get(plugin)?;
        let mut state = PluginValue::default();
        let mut effects = Vec::new();
        for body in bodies {
            let mut folding = Folding {
                view: self,
                plugin,
                anchors: false,
                effects: Vec::new(),
            };
            erased.apply(&mut state, body, &mut folding);
            effects.extend(folding.effects);
        }
        // Nothing folded: no state, as before anything was published.
        let recorded = if state.is_null() {
            self.plugin_states.remove(plugin);
            None
        } else {
            self.plugin_states.insert(plugin.to_owned(), state.clone());
            Some(state)
        };
        Some((recorded, effects))
    }

    /// Applies the folded state and structural [`FoldEffect`]s produced
    /// by the computer for `plugin`, without consulting the local plugin
    /// registry.
    pub(crate) fn apply_fold_effects(
        &mut self,
        plugin: &str,
        state: Option<PluginValue>,
        effects: &[FoldEffect],
    ) {
        use heiko_ui_plugin::RunCx as _;
        match state {
            Some(value) => {
                self.plugin_states.insert(plugin.to_owned(), value);
            }
            None => {
                self.plugin_states.remove(plugin);
            }
        }
        let mut folding = Folding {
            view: self,
            plugin,
            anchors: true,
            effects: Vec::new(),
        };
        for effect in effects {
            match effect {
                FoldEffect::Transcript { key, by } => {
                    folding.place(key, by.clone());
                }
                FoldEffect::Attach { call_id, key } => {
                    folding.attach(call_id, key);
                }
                FoldEffect::Mark { call_id, mark } => {
                    folding.mark(call_id, mark.clone());
                }
                FoldEffect::Dropped { call_id, dropped } => {
                    folding.dropped(call_id, *dropped);
                }
                FoldEffect::Cut { call_id, cut } => {
                    folding.cut(call_id, cut.clone());
                }
                FoldEffect::Rewrite { key } => folding.rewrite(key),
            }
        }
    }
}

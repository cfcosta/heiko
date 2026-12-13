//! heiko-codemode's UI (ADR 0017): the `codemode` call, one row saying
//! what the script called, which opens to a card of the calls it made,
//! each drawn as the feed draws a call of its tool, the script and what
//! it printed behind buttons at its foot (ADR 0075); the store a run's
//! scripts keep, in the inspector; and its line in the run's plugin
//! list.
//!
//! A card's calls come from one of two places, and agree:
//!
//! - while the script runs, from the nested calls heiko-ui folds into the
//!   card's [`heiko_ui_plugin::CallData::nested`] from run events, and from
//!   decider rows the call reports in its updates
//!   ([`heiko_ui_plugin::CallData::updates`]);
//! - once it ends, from its result's `details.calls`, the only record a
//!   stored run has. heiko-ui empties the live rows then, so a live card
//!   and a stored one draw the same thing by construction.
//!
//! Plugins' verdicts on a nested call
//! ([`heiko_ui_plugin::CallData::nested_marks`]) mark its row in both.
//!
//! Each is a view tree (ADR 0045): the script, what it printed, a
//! trace, a module's source and tests and a promotion's exact request
//! open and close as the interface keeps them.

mod inbox;
mod layout;
mod model;

use heiko_ui_data::theme;
use heiko_ui_plugin::{
    Handle,
    Manifest,
    PluginStatus,
    UiPlugin,
    ViewCx,
    points::{self, AtRun},
};
pub use inbox::{inbox, inbox_items, promotion_item_id};
pub use layout::{Opened, body, card, inspector, inspector_tree, step};
pub use model::{
    Action,
    ActionReply,
    Calls,
    OPEN,
    Row,
    State,
    TraceView,
    calls,
    calls_key,
    code_key,
    compact_json_preview,
    counts,
    decide_promotion,
    description,
    failure,
    inference_traces,
    inner,
    live_rows,
    printed_key,
    receipt,
    script,
    select_version,
    stored_rows,
    subject,
    trace_sections,
    validate_selection,
    wall,
};
use serde_json::Value;

use crate::{PLUGIN, description::NAME};

/// heiko-codemode with its UI.
#[derive(Debug, Clone, Copy, Default)]
pub struct CodemodeUi;

impl UiPlugin for CodemodeUi {
    type State = State;
    type Data = ();
    type ProjectData = ();
    type Settings = ();

    fn name(&self) -> &'static str {
        PLUGIN
    }

    fn reply(&self, reply: Value, handle: &Handle) {
        if let Ok(reply) = serde_json::from_value::<ActionReply>(reply) {
            let title = if reply.error.starts_with("Promotion:") {
                "Module promotion failed"
            } else {
                "Module selection failed"
            };
            handle.alert(title, reply.error);
        }
    }

    fn declaration(&self) -> heiko_ui_plugin::Declaration {
        // Its `start` lists the Luau signatures of the tools in the run's
        // plan and nests `Direct` tools under `codemode`, so every plugin
        // that adds tools comes first.
        heiko_ui_plugin::Declaration::new()
            .after(&[
                "heiko-agents",
                "heiko-luau-plugins",
                "heiko-mcp",
                "heiko-tools",
                "heiko-vcs",
            ])
            .seams(&[
                heiko_ui_plugin::Seam::Tools,
                heiko_ui_plugin::Seam::Start,
            ])
            .services(&[heiko_decide::SERVICE])
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new()
            .contribute(points::CARD, card)
            .contribute(points::INSPECTOR, inspector)
            .contribute_many(points::INBOX, inbox)
            .contribute(points::STATUS, |at: &AtRun, view| {
                let scripts = view
                    .cards(&at.run.id)
                    .iter()
                    .filter(|card| card.tool == NAME)
                    .count();
                let keys = view.state.map_or(0, |state| state.store.len());
                let state = match (scripts, keys) {
                    (0, 0) => "no scripts yet".to_owned(),
                    (n, keys) => format!(
                        "{} · {keys} stored",
                        heiko_ui_data::format::counted(n, "script")
                    ),
                };
                Some(PluginStatus {
                    name: PLUGIN.into(),
                    state,
                    tone: theme::Tone::Quiet,
                })
            })
    }

    /// What a tree's buttons ask: the [`Action`] in their arguments,
    /// or the script or an output item opened or closed.
    fn on_action(
        &self,
        action: &str,
        args: &Value,
        view: &mut ViewCx<'_, Self>,
    ) {
        match action {
            model::ACT => {
                if let Ok(action) =
                    serde_json::from_value::<Action>(args.clone())
                {
                    view.handle.act(action);
                }
            }
            OPEN => {
                if let (Some(key), Some(open)) = (
                    args.get("key").and_then(Value::as_str),
                    args.get("open").and_then(Value::as_bool),
                ) {
                    view.handle.set_ui(key, Some(Value::Bool(open)));
                }
            }
            _ => {}
        }
    }
}

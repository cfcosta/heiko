//! Direct-bridge `window.state` population for Cards, Tools & Outputs screens:
//! `tool_output`, `tool_artifacts`, `vcs_cards`, `vcs_landed`,
//! `codemode_card`, `outputs_read`, and `outputs_destination`.

use std::collections::BTreeSet;

use heiko_ui_kit_rune::{
    diff::unified_diff,
    theme::{Theme, sp},
};
use heiko_ui_state::{
    route::Route,
    view::{Item, RunView, ToolCard},
    workspace::headless::HeadlessWorkspace,
};
use rune::{El, col};
use serde::Serialize;
use serde_json::{Map, Value};

use crate::{
    RuneShellState,
    shell::luau_root::plugin_helpers::{local_ui_get_or_default, local_ui_set},
};

pub(crate) mod codemode_card;
pub(crate) mod outputs_destination;
pub(crate) mod outputs_read;
pub(crate) mod tool_artifacts;
pub(crate) mod tool_output;
pub(crate) mod vcs_cards;
pub(crate) mod vcs_landed;

use codemode_card::CodemodeCard;
use outputs_destination::OutputsDestination;
use outputs_read::{OutputsRead, OutputsReadState};
use tool_artifacts::ToolArtifacts;
use tool_output::ToolOutput;
use vcs_cards::VcsCards;
use vcs_landed::VcsLanded;

const OUTPUTS_READ_UI_NAMESPACE: &str = "heiko-outputs-read";
const OUTPUTS_READ_STATE_KEY: &str = "state";

pub(crate) fn read_outputs_read_state(
    state: &RuneShellState,
) -> OutputsReadState {
    local_ui_get_or_default(
        state,
        OUTPUTS_READ_UI_NAMESPACE,
        OUTPUTS_READ_STATE_KEY,
    )
}

pub(crate) fn write_outputs_read_state(
    state: &mut RuneShellState,
    read_state: &OutputsReadState,
) {
    local_ui_set(
        state,
        OUTPUTS_READ_UI_NAMESPACE,
        OUTPUTS_READ_STATE_KEY,
        read_state,
    );
}

// ---------------------------------------------------------------------------
// Shared flat helpers for card projections
// ---------------------------------------------------------------------------

pub(super) fn trim_non_empty(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    (!trimmed.is_empty()).then_some(trimmed)
}

pub(super) fn str_field<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

pub(super) fn non_empty_str<'a>(
    value: &'a Value,
    key: &str,
) -> Option<&'a str> {
    str_field(value, key).and_then(trim_non_empty)
}

pub(super) fn u64_field(value: &Value, key: &str) -> Option<u64> {
    value.get(key).and_then(Value::as_u64)
}

pub(super) fn bool_field(value: &Value, key: &str) -> bool {
    value.get(key).and_then(Value::as_bool) == Some(true)
}

pub(super) fn paginate<T: Clone>(
    items: &[T],
    page_size: usize,
    requested_page: usize,
) -> (Vec<T>, usize, bool) {
    let total = items.len();
    let max_page = total.saturating_sub(1) / page_size;
    let page = requested_page.min(max_page);
    let start = page.saturating_mul(page_size);
    let end = start.saturating_add(page_size).min(total);
    let slice = if start < total {
        items[start..end].to_vec()
    } else {
        Vec::new()
    };
    (slice, page, end < total)
}

pub(super) fn active_run(workspace: &HeadlessWorkspace) -> Option<&RunView> {
    let Route::Run(run_id) = workspace.route() else {
        return None;
    };
    workspace.synced.runs.iter().find(|run| run.id == *run_id)
}

pub(super) fn unique_tool_cards(
    run: &RunView,
    limit: usize,
    predicate: impl Fn(&ToolCard) -> bool,
) -> Vec<&ToolCard> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for item in run.items.iter().rev() {
        if out.len() >= limit {
            break;
        }
        if let Item::Tool(card) = item
            && predicate(card)
            && seen.insert(card.call_id.as_str())
        {
            out.push(card.as_ref());
        }
    }
    out.reverse();
    out
}

pub(super) fn diff_scroll_box(
    key: String,
    label: String,
    focusable: bool,
    unified: &str,
    path: &str,
    theme: &Theme,
) -> El {
    let mut box_el = col()
        .key(key)
        .role("region")
        .label(label)
        .w_full()
        .min_w(0.0)
        .max_h(sp(96.0))
        .scroll(Default::default());
    if focusable {
        box_el = box_el.focusable(true).selection_group(true);
    }
    box_el.child(unified_diff(unified, Some(path), theme))
}

macro_rules! define_slot_mounts {
    ($slice:ty) => {
        #[derive(Default)]
        pub(crate) struct Mounts {
            slot_ids: crate::shell::luau_root::slot_mounts::SlotIds,
        }

        impl Mounts {
            pub(crate) fn clear(&mut self) {
                self.slot_ids.clear();
            }

            pub(crate) fn sync_slots(&mut self, slice: Option<&$slice>) {
                match slice {
                    Some(slice) => self
                        .slot_ids
                        .sync(slice.slots.keys().map(String::as_str)),
                    None => self.slot_ids.clear(),
                }
            }

            pub(crate) fn slot_mounts(
                &self,
            ) -> impl Iterator<Item = (String, MountId)> + '_ {
                self.slot_ids.iter()
            }

            fn slot_for_mount(&self, mount: MountId) -> Option<&str> {
                self.slot_ids.slot_for_mount(mount)
            }
        }
    };
}
pub(super) use define_slot_mounts;

fn strip_nulls(value: &mut Value) {
    match value {
        Value::Object(map) => {
            map.retain(|_, v| !v.is_null());
            for v in map.values_mut() {
                strip_nulls(v);
            }
        }
        Value::Array(items) => {
            for item in items.iter_mut() {
                strip_nulls(item);
            }
        }
        _ => {}
    }
}

fn insert_if_some<T: Serialize>(
    map: &mut Map<String, Value>,
    key: &str,
    value: Option<T>,
) {
    if let Some(value) = value {
        let mut json =
            serde_json::to_value(value).expect("ui_state cards value");
        strip_nulls(&mut json);
        map.insert(key.into(), json);
    }
}

/// Populates the Cards, Tools & Outputs keys on `window.state`.
pub(super) fn populate(state: &RuneShellState, map: &mut Map<String, Value>) {
    insert_if_some(
        map,
        "tool_output",
        ToolOutput::capture(state).map(|slice| slice.view),
    );
    insert_if_some(
        map,
        "codemode_card",
        CodemodeCard::capture(state).map(|slice| slice.view),
    );
    insert_if_some(
        map,
        "outputs_destination",
        OutputsDestination::capture(state).map(|slice| slice.view),
    );

    let read_state = read_outputs_read_state(state);
    let (tool_artifacts, vcs_cards, vcs_landed, outputs_read) = state
        .with_workspace(|ws| {
            (
                ToolArtifacts::capture(state, ws).map(|slice| slice.view),
                VcsCards::capture_workspace(state, ws).map(|slice| slice.view),
                VcsLanded::capture(state, ws).map(|slice| slice.view),
                OutputsRead::capture(state, ws, Some(&read_state))
                    .map(|slice| slice.view),
            )
        });

    insert_if_some(map, "tool_artifacts", tool_artifacts);
    insert_if_some(map, "vcs_cards", vcs_cards);
    insert_if_some(map, "vcs_landed", vcs_landed);
    insert_if_some(map, "outputs_read", outputs_read);
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use heiko_agent::tool::RunId;
    use heiko_ui_plugin::{CallData, CallResult};
    use heiko_ui_state::{
        route::Route,
        update::HostUpdate,
        view::{Item, RunView, ToolCard, ToolState},
    };

    use super::*;

    fn tool_item(call_id: impl Into<String>, tool: impl Into<String>) -> Item {
        Item::Tool(Box::new(ToolCard {
            call_id: call_id.into(),
            tool: tool.into(),
            summary: String::new(),
            state: ToolState::Done { summary: None },
            data: Arc::new(CallData {
                result: Some(CallResult {
                    text: String::new(),
                    details: None,
                    error: false,
                }),
                ..CallData::default()
            }),
            dropped: None,
            cut: None,
            size: 0,
            anchors: Vec::new(),
        }))
    }

    fn shell_with_run(run: RunView) -> RuneShellState {
        let run_id = run.id.clone();
        let mut state = RuneShellState::default();
        state.apply_host_update(&HostUpdate::History(vec![run]), 0);
        state.navigate_workspace(Route::Run(run_id));
        state
    }

    #[test]
    fn long_run_projects_tail_tool_output_vcs_and_codemode_cards() {
        let mut run = RunView::new(
            RunId("run-long".into()),
            "Long run",
            "coder",
            "gpt-6-luna",
        );
        for i in 0..135 {
            run.items
                .push(tool_item(format!("cmd-{i}"), "exec_command"));
        }
        for i in 0..75 {
            run.items.push(tool_item(format!("vcs-{i}"), "vcs_status"));
        }
        for i in 0..75 {
            run.items.push(tool_item(format!("cm-{i}"), "codemode"));
        }

        let state = shell_with_run(run);

        let tool_output = ToolOutput::capture(&state).expect("tool_output");
        assert_eq!(tool_output.view.cards.len(), 128);
        assert_eq!(tool_output.view.cards.first().unwrap().call_id, "cmd-7");
        assert_eq!(tool_output.view.cards.last().unwrap().call_id, "cmd-134");
        assert_eq!(tool_output.view.page_size, 64);
        assert!(
            tool_output
                .view
                .supported_tools
                .iter()
                .any(|t| t == "exec_command")
        );

        let vcs = VcsCards::capture(&state).expect("vcs_cards");
        assert_eq!(vcs.view.cards.len(), 64);
        assert_eq!(vcs.view.cards.first().unwrap().call_id, "vcs-11");
        assert_eq!(vcs.view.cards.last().unwrap().call_id, "vcs-74");

        let codemode = CodemodeCard::capture(&state).expect("codemode_card");
        assert_eq!(codemode.view.cards.len(), 64);
        assert_eq!(codemode.view.cards.first().unwrap().call_id, "cm-11");
        assert_eq!(codemode.view.cards.last().unwrap().call_id, "cm-74");
    }

    #[hegel::test(test_cases = 64)]
    fn unique_tool_cards_never_drops_newest_matching_calls(
        tc: hegel::TestCase,
    ) {
        use hegel::generators as gs;

        let limit =
            tc.draw(gs::integers::<usize>().min_value(1).max_value(128));
        let entries = tc.draw(
            gs::vecs(gs::tuples!(
                gs::integers::<u16>().max_value(220),
                gs::booleans()
            ))
            .max_size(200),
        );

        let mut run = RunView::new(
            RunId("run-prop".into()),
            "Prop run",
            "coder",
            "gpt-6-luna",
        );
        for (id_num, matches) in &entries {
            let tool = if *matches { "exec_command" } else { "other" };
            run.items.push(tool_item(format!("call-{id_num}"), tool));
        }

        let projected =
            unique_tool_cards(&run, limit, |c| c.tool == "exec_command");

        // Reference oracle: newest `limit` unique matching calls, in
        // chronological order.
        let mut expected_rev = Vec::new();
        let mut seen = BTreeSet::new();
        for (id_num, matches) in entries.iter().rev() {
            if expected_rev.len() >= limit {
                break;
            }
            if *matches {
                let id = format!("call-{id_num}");
                if seen.insert(id.clone()) {
                    expected_rev.push(id);
                }
            }
        }
        expected_rev.reverse();

        let actual: Vec<&str> =
            projected.iter().map(|c| c.call_id.as_str()).collect();
        let expected: Vec<&str> =
            expected_rev.iter().map(String::as_str).collect();
        assert_eq!(actual, expected);
    }
}

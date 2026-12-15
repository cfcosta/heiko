//! Direct-bridge `window.state` population for Cards, Tools & Outputs screens:
//! `tool_output`, `tool_artifacts`, `vcs_cards`, `vcs_landed`,
//! `codemode_card`, `outputs_read`, and `outputs_destination`.

use serde::{Deserialize, Serialize};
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
use outputs_read::{OutputsRead, OutputsReadState, SortOrder};
use tool_artifacts::ToolArtifacts;
use tool_output::ToolOutput;
use vcs_cards::VcsCards;
use vcs_landed::VcsLanded;

const OUTPUTS_READ_UI_NAMESPACE: &str = "heiko-outputs-read";
const OUTPUTS_READ_STATE_KEY: &str = "state";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct StoredOutputsReadState {
    #[serde(default)]
    project: Option<String>,
    #[serde(default)]
    selected_key: Option<String>,
    #[serde(default)]
    page: u32,
    #[serde(default)]
    sort: SortOrder,
}

pub(crate) fn read_outputs_read_state(
    state: &RuneShellState,
) -> OutputsReadState {
    let stored: StoredOutputsReadState = local_ui_get_or_default(
        state,
        OUTPUTS_READ_UI_NAMESPACE,
        OUTPUTS_READ_STATE_KEY,
    );
    OutputsReadState {
        project: stored.project,
        selected_key: stored.selected_key,
        page: stored.page,
        sort: stored.sort,
    }
}

pub(crate) fn write_outputs_read_state(
    state: &mut RuneShellState,
    read_state: &OutputsReadState,
) {
    let stored = StoredOutputsReadState {
        project: read_state.project.clone(),
        selected_key: read_state.selected_key.clone(),
        page: read_state.page,
        sort: read_state.sort,
    };
    local_ui_set(
        state,
        OUTPUTS_READ_UI_NAMESPACE,
        OUTPUTS_READ_STATE_KEY,
        &stored,
    );
}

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

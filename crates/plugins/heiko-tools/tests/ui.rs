//! heiko-tools' UI: what its cards read from a call, and that it keeps to
//! the design language.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::{collections::BTreeMap, sync::Arc};

use heiko_agent::tool::RunId;
use heiko_tools::{
    artifact_grant::ArtifactRecord,
    ui::{
        NAME,
        ReadView,
        State,
        term::TermOutput,
        tool_artifacts_surface::ToolArtifactsSurface,
    },
};
use heiko_ui_plugin::{
    CallData,
    CallResult,
    Fold,
    PluginValue,
    Project,
    ToolCard,
    ToolState,
    client_surface::{
        ClientSurface,
        ClientSurfaceHost,
        FetchedTreeState,
        NativeSlot,
        SurfaceConnection,
        SurfaceRoute,
        SurfaceRun,
        SurfaceRunSummary,
    },
    testing::FakeRun,
};
use serde_json::{Value, json};

struct ArtifactsHost {
    run: SurfaceRun,
}

impl ClientSurfaceHost for ArtifactsHost {
    fn route(&self) -> SurfaceRoute {
        SurfaceRoute::Run(self.run.id.clone())
    }
    fn run(&self, run_id: &RunId) -> Option<SurfaceRun> {
        (run_id == &self.run.id).then(|| self.run.clone())
    }
    fn transcript_follow_tail(&self) -> bool {
        false
    }
    fn is_card_expanded(&self, _run_id: &RunId, _call_id: &str) -> bool {
        false
    }
    fn local_ui_raw(&self, _namespace: &str, _key: &str) -> Option<Value> {
        None
    }
    fn merged_plugin_ui(&self, _plugin: &str) -> BTreeMap<String, Value> {
        BTreeMap::new()
    }
    fn fetched_tree(
        &self,
        _plugin: &str,
        _key: &str,
    ) -> Option<FetchedTreeState> {
        None
    }
    fn step_contribution(
        &self,
        _run_id: &RunId,
        _call_id: &str,
    ) -> Option<heiko_ui_plugin::step::Step> {
        None
    }
    fn resolve_repo_name(&self, repo_id: &str) -> String {
        repo_id.to_owned()
    }
    fn active_project_id(&self) -> Option<String> {
        None
    }
    fn project_row(&self, _project_id: &str) -> Option<Project> {
        None
    }
    fn synced_runs(&self) -> Vec<SurfaceRunSummary> {
        Vec::new()
    }
    fn connection(&self) -> SurfaceConnection {
        SurfaceConnection::default()
    }
}

/// Only a successful edit/write call with a unified diff mounts a native diff
/// slot on `ToolArtifactsSurface`; failed or diff-less calls report unavailable
/// or mount no diff slot.
#[test]
fn only_a_successful_result_with_a_diff_mounts_a_diff_slot() {
    let diff = "--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1,2 +1,2 @@\n keep\n-old\n+new\n";
    let make_card = |id: &str, details: Option<Value>, error: bool| ToolCard {
        call_id: id.into(),
        tool: "edit".into(),
        summary: "src/lib.rs".into(),
        state: if error {
            ToolState::Failed("err".into())
        } else {
            ToolState::Done { summary: None }
        },
        data: Arc::new(CallData {
            args: json!({ "path": "src/lib.rs" }),
            result: Some(CallResult {
                text: String::new(),
                details,
                error,
            }),
            ..CallData::default()
        }),
        dropped: None,
        cut: None,
        size: 0,
        anchors: Vec::new(),
    };
    let host = ArtifactsHost {
        run: SurfaceRun {
            id: RunId("run-1".into()),
            project: "proj".into(),
            is_live: true,
            title: "t".into(),
            repo_ids: Vec::new(),
            repo_names: BTreeMap::new(),
            heads: BTreeMap::new(),
            tool_cards: vec![
                make_card("c-ok", Some(json!({ "diff": diff })), false),
                make_card("c-err", Some(json!({ "diff": diff })), true),
                make_card("c-nodetails", None, false),
            ],
            landed_cards: Vec::new(),
            repo_landings: Vec::new(),
            plugin_states: BTreeMap::new(),
        },
    };
    let output = ToolArtifactsSurface
        .capture(&host)
        .expect("tool artifacts view");
    assert_eq!(output.slots.len(), 1);
    assert!(matches!(
        &output.slots[0].slot,
        NativeSlot::Diff { unified, .. } if unified == diff
    ));
    let edits = output.view["edits"].as_array().unwrap();
    let ok = edits.iter().find(|e| e["call_id"] == "c-ok").unwrap();
    assert!(ok["diff_slot"].is_string());
    assert_eq!(ok["added"], 1);
    assert_eq!(ok["removed"], 1);
}

#[test]
fn artifact_grant_fold_reloads_and_surface_projects_bounded_metadata() {
    let grant = json!({"kind":"artifact_grant","artifact":{
        "id":"0199b283-f06a-722b-8c75-476700ee3488",
        "digest":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "size_bytes":1234},"owner_run_id":"run-1","source":"bash output",
        "source_complete":true});
    let mut state = State::default();
    state.apply(
        serde_json::from_value::<ArtifactRecord>(grant).unwrap(),
        &mut FakeRun::default(),
    );
    let restored: State =
        serde_json::from_str(&serde_json::to_string(&state).unwrap()).unwrap();
    assert_eq!(restored.grants.len(), 1);
    assert_eq!(
        restored.grants.values().next().unwrap().source_complete,
        Some(true)
    );
    let host = ArtifactsHost {
        run: SurfaceRun {
            id: RunId("run-1".into()),
            project: "proj".into(),
            is_live: true,
            title: "t".into(),
            repo_ids: Vec::new(),
            repo_names: BTreeMap::new(),
            heads: BTreeMap::new(),
            tool_cards: Vec::new(),
            landed_cards: Vec::new(),
            repo_landings: Vec::new(),
            plugin_states: BTreeMap::from([(
                NAME.to_owned(),
                PluginValue::typed(restored),
            )]),
        },
    };
    let output = ToolArtifactsSurface
        .capture(&host)
        .expect("tool artifacts view");
    let artifacts = output.view["artifacts"].as_array().unwrap();
    assert_eq!(artifacts.len(), 1);
    assert_eq!(
        artifacts[0]["artifact_id"],
        "0199b283-f06a-722b-8c75-476700ee3488"
    );
    assert_eq!(artifacts[0]["size_bytes"], 1234);
    assert_eq!(artifacts[0]["short_digest"], "aaaaaaaa");
    assert!(
        !artifacts[0]["meta"]
            .as_str()
            .unwrap()
            .contains("incomplete")
    );
}

/// An image, or a failed read, has no lines to show.
#[test]
fn a_read_without_text_has_no_lines() {
    let of = |details, error| {
        ReadView::of(&CallData {
            result: Some(CallResult {
                text: "Read image file [image/png]".into(),
                details: Some(details),
                error,
            }),
            ..CallData::default()
        })
    };
    assert_eq!(of(json!({"kind": "image"}), false), None);
    assert_eq!(of(json!({}), true), None);
    // An older result, without the counts, reads as the whole file.
    assert_eq!(of(json!({}), false).unwrap().label(), "1 line");
}

/// A command's terminal is its chunks joined in order while it runs, and
/// none before it wrote anything.
#[test]
fn a_running_terminal_is_its_chunks_in_order() {
    let chunk = |seq: u64, text: &str| {
        use base64::Engine as _;
        json!({"term": {
            "seq": seq,
            "bytes": base64::engine::general_purpose::STANDARD.encode(text),
        }})
    };
    let mut data = CallData::default();
    assert_eq!(TermOutput::of(&data, false), None);
    data.updates = vec![chunk(0, "a"), chunk(2, "c"), chunk(1, "b")];
    let term = TermOutput::of(&data, false).expect("a terminal");
    assert_eq!(term.bytes.as_slice(), b"ab");
    assert_eq!(term.end, None);
}

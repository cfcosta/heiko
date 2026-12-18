//! heiko-tools' UI (ADR 0017): the cards of its tools in a run's
//! transcript, each a view tree (ADR 0045). `exec_command` and
//! `write_stdin` show the lines the model got of their output, and how
//! the command ended in their foot; `read`, the lines the model
//! got; `edit` and `write`, the diff they made; `ls`, the directory;
//! `find`, the paths; `grep`, the matching lines under their files, what
//! it looked for marked in them;
//! `artifact_read`, how much of the artifact it read.
//!
//! The host builds the plugin's tools on the run's workspace, where they
//! act (`heiko-tools-host`); this UI draws what they return.

pub mod decode;
pub mod listing;
pub mod term;
pub mod tool_artifacts_surface;
pub mod tool_output_surface;

use std::collections::BTreeMap;

use heiko_ui_plugin::{Fold, Handle, Manifest, RunCx, UiPlugin, ViewCx};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub use self::decode::{
    ArtifactStatus,
    GrepLine,
    Needles,
    ReadView,
    artifact_range,
    artifact_status,
    diff_of,
    found,
    grep_lines,
    output_lines,
};
use crate::artifact_grant::{ArtifactGrant, ArtifactRecord};

/// The name heiko-tools goes by in the interface.
pub const NAME: &str = "heiko-tools";

/// heiko-tools with its UI.
#[derive(Debug, Clone, Copy, Default)]
pub struct ToolsUi;

/// What the UI state keys of the artifacts' last previews start with,
/// before each one's id: the range the host half read, or why not.
pub(crate) const PREVIEW: &str = "preview/";

/// Serializable grant fold shared by live and reloaded runs, including phones.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub grants: BTreeMap<String, ArtifactGrant>,
    pub error: Option<String>,
}

impl Fold for State {
    type Record = ArtifactRecord;

    fn apply(&mut self, record: ArtifactRecord, _run: &mut dyn RunCx) {
        let ArtifactRecord::ArtifactGrant(grant) = record;
        let id = grant.artifact.id.clone();
        if self
            .grants
            .get(&id)
            .is_some_and(|previous| previous != &grant)
        {
            self.error = Some("Conflicting artifact grants".into());
        } else {
            self.grants.insert(id, grant);
        }
    }
}

/// What a card asks the host half: a range of an artifact the run was
/// granted, to preview it.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Read {
        run: heiko_agent::tool::RunId,
        id: String,
        offset: u64,
        encoding: String,
    },
}

/// What the host half answers an [`Action::Read`]: the range read, or
/// why it could not be.
#[derive(Debug, Serialize, Deserialize)]
pub struct ActionReply {
    pub id: String,
    pub range: Option<Value>,
    pub error: Option<String>,
}

/// The action of the inspector's preview buttons, whose arguments are
/// the [`Action`] to ask the host half.
const ACT: &str = "act";
impl UiPlugin for ToolsUi {
    type State = State;
    type Data = ();
    type ProjectData = ();
    type Settings = ();

    fn name(&self) -> &'static str {
        NAME
    }

    fn reply(&self, reply: Value, handle: &Handle) {
        if let Ok(reply) = serde_json::from_value::<ActionReply>(reply) {
            let preview =
                reply.range.unwrap_or_else(|| json!({"error": reply.error}));
            handle.set_ui(format!("{PREVIEW}{}", reply.id), Some(preview));
        }
    }

    fn declaration(&self) -> heiko_ui_plugin::Declaration {
        heiko_ui_plugin::Declaration::new()
            .seams(&[heiko_ui_plugin::Seam::Tools])
            .services(&[
                heiko_ui_plugin::services::names::WORKSPACE_DIR,
                heiko_ui_plugin::services::names::ARTIFACTS,
                heiko_ui_plugin::services::names::RUN_REPOS,
                heiko_ui_plugin::services::names::RUN_WAKE,
                heiko_ui_plugin::services::names::RUN_COMMANDS,
                heiko_ui_plugin::services::names::AGENT_REPO,
            ])
            .provides(&[crate::artifact_grant::SERVICE])
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new()
            .client_surface(tool_output_surface::ToolOutputSurface)
            .client_surface(tool_artifacts_surface::ToolArtifactsSurface)
    }

    /// What its trees' buttons ask: the inspector's previews.
    fn on_action(
        &self,
        action: &str,
        args: &Value,
        view: &mut ViewCx<'_, Self>,
    ) {
        if action == ACT
            && let Ok(act) = serde_json::from_value::<Action>(args.clone())
        {
            view.handle.act(act);
        }
    }
}

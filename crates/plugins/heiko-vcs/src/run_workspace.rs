//! [`RunWorkspace`]: a run's own jj workspace in a [`CheckoutRepo`]
//! (`docs/reference/vcs.md`, "Runs and turns").
//!
//! Start on trunk, or recover this session's own last turn from a
//! persisted snapshot. The model commits with `vcs_commit`. Each turn
//! records a [`Checkpoint`] to the exact commit and reports changed paths
//! through [`TurnHooks`]. Before a normal stop the model
//! gets one chance to commit. If there is still work, request a final
//! description and keep any failure with the session.
//!
use std::{fmt, path::PathBuf, sync::Arc};

use async_trait::async_trait;
use heiko_agent::{
    error::PluginError,
    event::{RunEvent, StopReason},
    plugin::{
        FinishedRun,
        Plugin,
        PluginCtx,
        PluginRun,
        RunPlan,
        StopDecision,
    },
};
use heiko_ai::{
    message::{AssistantMessage, Message, UserContent, UserMessage},
    responses::request::Settings,
};
use heiko_ui_plugin::{
    TurnCommit,
    TurnHooks,
    vcs::{self as kernel, VCS},
};

use crate::{
    RunWorkspaceName,
    checkout::Checkout,
    error::VcsError,
    heads::Head,
    plugin::VcsPlugin,
    vcs::{Identity, Vcs},
};

/// A snapshot of `@` at a fixed commit. Its change id moves on the next edit.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Checkpoint {
    pub turn: u32,
    pub commit_id: String,
}

/// The only records written by the workspace plugin.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub enum WorkspaceEntry {
    Snapshot(Checkpoint),
    SnapshotFailed { turn: u32, error: String },
    CommitFailed { error: String },
}

impl WorkspaceEntry {
    async fn save(self, ctx: &PluginCtx) {
        if let Err(error) = ctx.record(&self).await {
            eprintln!(
                "heiko-vcs: could not record workspace state for {}: {error}",
                ctx.run
            );
        }
    }
}

fn saved_snapshot(
    records: &[serde_json::Value],
) -> Result<Option<String>, PluginError> {
    use serde::Deserialize as _;
    for record in records.iter().rev() {
        if let WorkspaceEntry::Snapshot(Checkpoint { commit_id, .. }) =
            WorkspaceEntry::deserialize(record).map_err(PluginError::other)?
        {
            return Ok(Some(commit_id));
        }
    }
    Ok(None)
}

/// What the model is told when it would stop with uncommitted work.
pub const COMMIT_FIRST: &str = "You have uncommitted changes. Commit your work with `vcs_commit`, \
     with a message a reviewer can read, before you finish.";

/// What the run's model is asked, to describe work it left uncommitted.
const DESCRIBE: &str = "Write the commit message for this change, in Conventional Commits \
style: a subject line `type(scope): summary` of at most 72 characters, a \
blank line, then a short body that says what changed and why. Answer \
with the message only.";

/// A run's workspace, as a plugin. Build one per run, with a workspace
/// name of its own, and point the run's other tools at [`Self::dir`].
#[derive(Clone)]
pub struct RunWorkspace {
    checkout: Checkout,
    name: RunWorkspaceName,
    vcs: Vcs,
    turns: TurnHooks,
}

impl fmt::Debug for RunWorkspace {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RunWorkspace")
            .field("name", &self.name)
            .field("vcs", &self.vcs)
            .finish_non_exhaustive()
    }
}

impl RunWorkspace {
    pub fn new(
        checkout: Checkout,
        name: impl Into<String>,
        identity: Identity,
    ) -> Result<Self, VcsError> {
        let name = RunWorkspaceName::parse(&name.into())?;
        let vcs = Vcs::lazy(checkout.workspace_dir(name.as_str()), identity);
        Ok(Self {
            checkout,
            name,
            vcs,
            turns: TurnHooks::default(),
        })
    }

    pub fn dir(&self) -> PathBuf {
        self.vcs.root().to_owned()
    }

    pub fn vcs(&self) -> &Vcs {
        &self.vcs
    }

    pub fn turns(&self) -> &TurnHooks {
        &self.turns
    }

    pub fn into_checkout(self) -> kernel::SessionCheckout {
        let tools = VcsPlugin::session(self.vcs.clone(), self.turns.clone());
        kernel::SessionCheckout {
            dir: self.dir(),
            turns: self.turns.clone(),
            tree: Arc::new(self.vcs.clone()),
            plugins: vec![Box::new(tools), Box::new(self)],
        }
    }
}

#[async_trait]
impl Plugin for RunWorkspace {
    fn name(&self) -> &str {
        VCS.name()
    }

    async fn start(
        &self,
        plan: &mut RunPlan,
        ctx: &PluginCtx,
    ) -> Result<Box<dyn PluginRun>, PluginError> {
        let saved = saved_snapshot(plan.records())?;
        let name = self.name.to_string();
        let run_id = ctx.run.clone();
        let since =
            self.checkout
                .run(move |checkout| {
                    let trunk = checkout.trunk()?;
                    match &saved {
                        Some(commit) => checkout
                            .add_workspace_from_snapshot(&name, commit)?,
                        None => checkout.add_workspace(&name, &trunk)?,
                    };
                    checkout.set_run_base_if_absent(&run_id, &trunk)?;
                    checkout.workspace_head(&name).map(|head| head.or(saved))
                })
                .await?;
        Ok(Box::new(Turns {
            vcs: self.vcs.clone(),
            turns: self.turns.clone(),
            model: plan.model().to_owned(),
            task: plan.input.clone(),
            since,
            held: false,
        }))
    }
}

struct Turns {
    vcs: Vcs,
    turns: TurnHooks,
    /// The run's model, which describes work left uncommitted.
    model: String,
    /// What the run was asked: its own input, not the first message of a
    /// transcript it inherited.
    task: String,
    /// The last turn's snapshot, or `@` as the run started, to tell what
    /// a turn changed.
    since: Option<String>,
    /// The run was asked once to commit before stopping.
    held: bool,
}

fn too_large_paths(files: &[crate::TooLarge]) -> String {
    files
        .iter()
        .map(|file| file.path.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

impl Turns {
    /// Commits what `vcs`'s workspace holds uncommitted, moving `head`.
    async fn commit_pending(&self, ctx: &PluginCtx) -> Result<(), PluginError> {
        let vcs = &self.vcs;
        let working_copy = vcs.working_copy().await?;
        if working_copy.is_committed() {
            return Ok(());
        }
        if !working_copy.too_large.is_empty() {
            return Err(VcsError::UntrackedLarge(too_large_paths(
                &working_copy.too_large,
            ))
            .into());
        }
        let diff = vcs.working_copy_diff().await?;
        let settings = Settings {
            model: self.model.clone(),
            instructions: Some(DESCRIBE.to_owned()),
            ..Settings::default()
        };
        let input = [Message::User(UserMessage {
            content: UserContent::Text(format!(
                "<task>\n{}\n</task>\n<diff>\n{diff}\n</diff>",
                self.task
            )),
            timestamp: ctx.now(),
        })];
        let answer = ctx
            .ask(settings, &input)
            .await
            .map_err(PluginError::other)?;
        let message = answer.text();
        if message.trim().is_empty() {
            return Err(VcsError::EmptyDescription.into());
        }
        let committed = vcs
            .commit_all(message.trim(), Head::Run(ctx.run.clone()))
            .await?;
        if committed.changed {
            self.turns.committed(&TurnCommit {
                change_id: committed.change_id,
                paths: committed.paths,
            });
        }
        Ok(())
    }
}

#[async_trait]
impl PluginRun for Turns {
    async fn on_event(&mut self, event: &RunEvent, ctx: &PluginCtx) {
        let RunEvent::TurnEnd { turn, .. } = event else {
            return;
        };
        let turn = *turn;
        match self
            .vcs
            .end_turn(Head::Run(ctx.run.clone()), self.since.clone())
            .await
        {
            Ok(snapshot) => {
                let id = snapshot.commit_id;
                WorkspaceEntry::Snapshot(Checkpoint {
                    turn,
                    commit_id: id.clone(),
                })
                .save(ctx)
                .await;
                self.turns.turned(&TurnCommit {
                    change_id: snapshot.change_id,
                    paths: snapshot.paths,
                });
                self.since = Some(id);
            }
            Err(error) => {
                WorkspaceEntry::SnapshotFailed {
                    turn,
                    error: error.to_string(),
                }
                .save(ctx)
                .await;
            }
        }
    }

    /// Give the model one opportunity to describe its own changes.
    async fn before_stop(
        &mut self,
        _message: &AssistantMessage,
        _ctx: &PluginCtx,
    ) -> Result<StopDecision, PluginError> {
        if self.held {
            return Ok(StopDecision::Stop);
        }
        let paths = self.vcs.working_copy().await?.paths;
        if paths.is_empty() {
            return Ok(StopDecision::Stop);
        }
        self.held = true;
        Ok(StopDecision::Continue(format!(
            "{COMMIT_FIRST} Uncommitted: {}.",
            paths.join(", ")
        )))
    }

    async fn finish(&mut self, run: &FinishedRun<'_>, ctx: &PluginCtx) {
        if matches!(run.stop, StopReason::Stop | StopReason::Limit(_))
            && let Err(error) = self.commit_pending(ctx).await
        {
            WorkspaceEntry::CommitFailed {
                error: error.to_string(),
            }
            .save(ctx)
            .await;
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::saved_snapshot;

    #[test]
    fn restore_uses_the_last_completed_snapshot() {
        let records = [
            json!({"Snapshot":{"turn":1,"commit_id":"a1"}}),
            json!({"Snapshot":{"turn":2,"commit_id":"b2"}}),
            json!({"SnapshotFailed":{"turn":3,"error":"snapshot interrupted"}}),
            json!({"CommitFailed":{"error":"cannot commit"}}),
        ];
        assert_eq!(saved_snapshot(&records).unwrap().as_deref(), Some("b2"));
        assert_eq!(saved_snapshot(&records[2..]).unwrap(), None);
        assert_eq!(saved_snapshot(&[]).unwrap(), None);
    }

    #[test]
    fn corrupt_snapshots_cannot_silently_move_a_session_backwards() {
        let records = [
            json!({"Snapshot":{"turn":1,"commit_id":"a1"}}),
            json!({"Snapshot":{"turn":2}}),
        ];
        assert!(saved_snapshot(&records).is_err());
    }
}

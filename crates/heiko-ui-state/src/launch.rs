//! New runs the person asked for that the host has not started yet
//! (issues #101, #102).
//!
//! Each launch carries a request id, unique to this interface and this
//! launch, that the host echoes on the run it starts
//! ([`crate::update::HostUpdate::Launched`]). An interface opens a run
//! only when it is the answer to its own launch, so a run another
//! interface started, or a reply that comes late or out of order, never
//! takes the person somewhere they did not ask to go. A second launch is
//! a new request with a new id; only the same launch sent again keeps
//! its id, so the host can tell a repeat from a second run.
//!
//! A launch keeps everything it asked with until the host starts it: one
//! the host could not start ([`LaunchState::Failed`]) can be sent again
//! as it was, or taken back into the composer to edit.

use heiko_ai::message::ImageContent;
use heiko_crdt::dot::ReplicaId;
use heiko_ui_plugin::ProjectId;
use serde::{Deserialize, Serialize};

use crate::{models::ModelChoice, workspace::WorkspaceEvent};

/// What a launch is waiting on.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(rename_all = "snake_case")]
pub enum LaunchState {
    /// Sent; the host has not answered.
    #[n(0)]
    Pending,
    /// The host could not start it, for this reason.
    #[n(1)]
    Failed(#[n(0)] String),
}

/// One new run the person asked for, and everything they asked with.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct Launch {
    /// The id the host echoes on the run it starts for this launch.
    #[n(0)]
    pub request: String,
    /// The project the run starts in.
    #[n(1)]
    pub project: ProjectId,
    #[n(2)]
    pub prompt: String,
    #[n(3)]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<ImageContent>,
    #[n(4)]
    pub model: ModelChoice,
    #[n(5)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue: Option<String>,
    /// Whether the request was made directly from the issue detail.
    #[n(6)]
    #[serde(default)]
    pub from_issue_detail: bool,
    #[n(7)]
    pub state: LaunchState,
}

impl Launch {
    /// The event that asks the host to start this launch's run.
    pub fn event(&self) -> WorkspaceEvent {
        WorkspaceEvent::NewRun {
            prompt: self.prompt.clone(),
            model: self.model.clone(),
            project: self.project.clone(),
            images: self.images.clone(),
            issue: self.issue.clone(),
            request: Some(self.request.clone()),
        }
    }

    /// The prompt's first line, for a row that names the launch.
    pub fn headline(&self) -> String {
        let line = self.prompt.lines().next().unwrap_or_default().trim();
        if line.is_empty() {
            let n = self.images.len();
            format!("{n} image{}", if n == 1 { "" } else { "s" })
        } else {
            line.to_owned()
        }
    }
}

/// What a new launch asks for.
#[derive(Debug, Clone, PartialEq)]
pub struct LaunchAsk {
    pub project: ProjectId,
    pub prompt: String,
    pub images: Vec<ImageContent>,
    pub model: ModelChoice,
    pub issue: Option<String>,
    pub from_issue_detail: bool,
}

/// The launches of one interface, oldest first.
#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct Launches {
    #[n(0)]
    list: Vec<Launch>,
    /// How many launches this interface issued, for unique ids.
    #[n(1)]
    issued: u64,
}

impl Launches {
    /// Records a new launch, at `now` on `replica`, and answers the
    /// event that sends it. Its id is new: no earlier launch of this
    /// interface, nor any of another, has it.
    pub fn submit(
        &mut self,
        replica: ReplicaId,
        now: u64,
        ask: LaunchAsk,
    ) -> WorkspaceEvent {
        self.issued += 1;
        let launch = Launch {
            request: format!("new-{replica}-{now:x}-{}", self.issued),
            project: ask.project,
            prompt: ask.prompt,
            images: ask.images,
            model: ask.model,
            issue: ask.issue,
            from_issue_detail: ask.from_issue_detail,
            state: LaunchState::Pending,
        };
        let event = launch.event();
        self.list.push(launch);
        event
    }

    /// The host started the run of `request`: the launch is done, and
    /// answered once. `None` when it is no launch of this interface.
    pub fn started(&mut self, request: &str) -> Option<Launch> {
        let at = self.list.iter().position(|l| l.request == request)?;
        Some(self.list.remove(at))
    }

    /// The host could not start the run of `request`, for `error`: the
    /// launch waits to be sent again or edited. `false` when it is no
    /// pending launch of this interface.
    pub fn failed(&mut self, request: &str, error: String) -> bool {
        match self.list.iter_mut().find(|l| l.request == request) {
            Some(launch) if launch.state == LaunchState::Pending => {
                launch.state = LaunchState::Failed(error);
                true
            }
            _ => false,
        }
    }

    /// Sends the failed launch `request` again, as it was and with its
    /// id, so it is the same launch to the host. `None` when it did not
    /// fail.
    pub fn retry(&mut self, request: &str) -> Option<WorkspaceEvent> {
        let launch = self.list.iter_mut().find(|l| l.request == request)?;
        if !matches!(launch.state, LaunchState::Failed(_)) {
            return None;
        }
        launch.state = LaunchState::Pending;
        Some(launch.event())
    }

    /// Takes back the failed launch `request`, to edit or drop: it is no
    /// launch any more. A pending one stays, as the host may start it.
    pub fn take_failed(&mut self, request: &str) -> Option<Launch> {
        let at = self.list.iter().position(|l| {
            l.request == request && matches!(l.state, LaunchState::Failed(_))
        })?;
        Some(self.list.remove(at))
    }

    pub fn get(&self, request: &str) -> Option<&Launch> {
        self.list.iter().find(|l| l.request == request)
    }

    /// Every launch, oldest first.
    pub fn all(&self) -> &[Launch] {
        &self.list
    }

    /// The launches into `project`, oldest first.
    pub fn of_project<'a>(
        &'a self,
        project: &'a ProjectId,
    ) -> impl Iterator<Item = &'a Launch> + 'a {
        self.list.iter().filter(move |l| &l.project == project)
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }
}

#[cfg(test)]
mod first_run;
#[cfg(test)]
mod tests;

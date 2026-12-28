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
use heiko_ui_plugin::{OwnerId, RepoId};

use crate::{
    models::ModelChoice,
    workspace::{HostCommand, WorkspaceEvent},
};

/// A pending request can fail. Only a failed request can be edited or retried.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchState {
    Pending,
    Failed(String),
}

/// One interface's local request. Only its event is sent over the wire.
#[derive(Debug, Clone, PartialEq)]
pub struct Launch {
    pub request: String,
    pub ask: LaunchAsk,
    pub state: LaunchState,
}

/// An issue page always has one issue and never owns composer images.
#[derive(Debug, Clone, PartialEq)]
pub enum Source {
    Composer {
        images: Vec<ImageContent>,
        issue: Option<String>,
    },
    Issue(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct LaunchAsk {
    pub project: OwnerId,
    pub checkout: Option<RepoId>,
    pub prompt: String,
    pub model: ModelChoice,
    pub source: Source,
}

impl LaunchAsk {
    pub fn issue(&self) -> Option<&str> {
        match &self.source {
            Source::Issue(id) => Some(id),
            Source::Composer { issue, .. } => issue.as_deref(),
        }
    }

    pub fn images(&self) -> &[ImageContent] {
        match &self.source {
            Source::Issue(_) => &[],
            Source::Composer { images, .. } => images,
        }
    }
}

impl Launch {
    pub fn event(&self) -> WorkspaceEvent {
        WorkspaceEvent::Command(HostCommand::NewRun {
            prompt: self.ask.prompt.clone(),
            model: self.ask.model.clone(),
            project: self.ask.project,
            checkout: self.ask.checkout.clone(),
            images: self.ask.images().to_vec(),
            issue: self.ask.issue().map(str::to_owned),
            request: Some(self.request.clone()),
        })
    }

    pub fn headline(&self) -> String {
        let line = self.ask.prompt.lines().next().unwrap_or_default().trim();
        if line.is_empty() {
            let n = self.ask.images().len();
            format!("{n} image{}", if n == 1 { "" } else { "s" })
        } else {
            line.to_owned()
        }
    }
}

/// The launches of one interface, oldest first.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Launches {
    list: Vec<Launch>,
    /// How many launches this interface issued, for unique ids.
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
            ask,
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
        project: &'a OwnerId,
    ) -> impl Iterator<Item = &'a Launch> + 'a {
        self.list.iter().filter(move |l| &l.ask.project == project)
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }
}

#[cfg(test)]
mod tests;

//! Desktop notifications, while heiko's window is not focused: a chat
//! asks the person something, a chat is ready to land, a turn left
//! conflicts on main, a run failed, or something of a plugin's waits on
//! the person: an agent's note, question or spent day (ADR 0037).
//!
//! [`Notifier`] decides when: one notice each time a chat's state turns
//! into one of those, never per frame, and none for what was already so
//! when heiko first saw the chat. [`Sink`] is where notices go: the plugin
//! that fills the `heiko.notify` slot (ADR 0045; heiko-notify's desktop
//! notifications, which its settings switch off), or a test's list.
//! Opening a notice opens its chat and brings heiko's window up.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use heiko_agent::tool::RunId;
use heiko_ui_plugin::{
    Waiting,
    notify::{self, NOTIFY},
    slots::Fills,
    waiting::Watch,
};
use heiko_ui_remote::attention::{Attention, count};
use statig::{
    Outcome::{self, Handled, Transition},
    blocking::{IntoStateMachineExt as _, StateMachine},
    state_machine,
};
use tokio::sync::mpsc;

/// Notifying from the window's workspace, which needs the toolkit:
/// `host::attach`'s.
pub use crate::host::attach::{conflicts_on_main, follow};

/// What a notice is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    /// A chat waits on the person's answer.
    Asks,
    /// A finished fork would land cleanly.
    ReadyToLand,
    /// A turn left conflicts on a repository's main chat.
    ConflictsOnMain,
    /// A run stopped with an error.
    Failed,
    /// Something of a plugin's waits on the person (`WAITING`): an
    /// agent's note, question or spent day.
    Waiting,
}

impl Kind {
    /// The notice a chat in `attention` calls for, if any.
    pub fn of(attention: &Attention) -> Option<Self> {
        match attention {
            Attention::Asks { .. } => Some(Self::Asks),
            Attention::ReadyToLand { .. } => Some(Self::ReadyToLand),
            Attention::Failed => Some(Self::Failed),
            // Conflicts on main are said through the host's hook, once
            // per turn that leaves them ([`conflicts_on_main`]).
            Attention::Working { .. }
            | Attention::ConflictsOnMain { .. }
            | Attention::Queued(_)
            | Attention::WouldConflict { .. }
            | Attention::Interrupted
            | Attention::Landed
            | Attention::Dropped
            | Attention::Idle => None,
        }
    }
}

/// One notification: the chat it opens, and its words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub run: RunId,
    pub kind: Kind,
    pub title: String,
    pub body: String,
}

/// A chat as the notifier sees it: its state and the words a notice
/// about it needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sighting {
    pub run: RunId,
    pub title: String,
    pub repo: String,
    /// The run it lands on, as the sidebar calls it: `main`.
    pub target: String,
    pub attention: Attention,
}

impl Sighting {
    /// The notice for this sighting, if its state calls for one.
    fn notice(&self) -> Option<Notice> {
        let kind = Kind::of(&self.attention)?;
        let (title, body) = match &self.attention {
            Attention::Asks { question } => {
                (format!("{} asks you", self.title), question.clone())
            }
            Attention::ReadyToLand { changes } => (
                format!("{} is ready to land", self.title),
                format!(
                    "{} on {} · {}",
                    count(*changes, "change"),
                    self.target,
                    self.repo
                ),
            ),
            _ => (
                format!("{} failed", self.title),
                format!("The run stopped with an error · {}", self.repo),
            ),
        };
        Some(Notice {
            run: self.run.clone(),
            kind,
            title,
            body,
        })
    }
}

/// Where notices go.
pub trait Sink {
    fn show(&mut self, notice: Notice);
}

/// One point-in-time observation of a chat's attention kind and window focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Observation {
    kind: Option<Kind>,
    focused: bool,
}

#[derive(Default)]
struct RunNoticeMachine;

#[state_machine(
    initial = "State::unseen()",
    state(derive(Debug, Clone, Copy, PartialEq, Eq))
)]
impl RunNoticeMachine {
    /// Initial sighting of a chat (or re-sighting after it vanished): record
    /// its current state silently without emitting a notice.
    #[state]
    fn unseen(event: &Observation) -> Outcome<State> {
        match event.kind {
            None => Transition(State::quiet()),
            Some(kind) => Transition(State::alerting(kind)),
        }
    }

    /// Last seen in a state that does not call for a notice.
    #[state]
    fn quiet(context: &mut bool, event: &Observation) -> Outcome<State> {
        match event.kind {
            None => Handled,
            Some(kind) => {
                *context = !event.focused;
                Transition(State::alerting(kind))
            }
        }
    }

    /// Last seen in `seen` (whether notified or seen directly while focused).
    #[state]
    fn alerting(
        seen: &mut Kind,
        context: &mut bool,
        event: &Observation,
    ) -> Outcome<State> {
        match event.kind {
            None => Transition(State::quiet()),
            Some(kind) if kind == *seen => Handled,
            Some(kind) => {
                *context = !event.focused;
                Transition(State::alerting(kind))
            }
        }
    }
}

/// Per-run attention edge tracker backed by [`RunNoticeMachine`].
struct RunNotice(StateMachine<RunNoticeMachine>);

impl std::fmt::Debug for RunNotice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.state().fmt(f)
    }
}

impl Default for RunNotice {
    fn default() -> Self {
        Self(RunNoticeMachine.state_machine())
    }
}

impl RunNotice {
    /// Steps the run's attention state and returns `true` iff a notice should
    /// be emitted on this edge.
    fn observe(&mut self, kind: Option<Kind>, focused: bool) -> bool {
        let mut notify = false;
        self.0
            .handle_with_context(&Observation { kind, focused }, &mut notify);
        notify
    }
}

/// Decides when to notify: once each time a chat's state turns into one
/// that calls for a notice, while the window is not focused.
#[derive(Debug, Default)]
pub struct Notifier {
    /// Per-run attention edge state for every currently sighted chat.
    seen: HashMap<RunId, RunNotice>,
    /// What waited on the person when last seen.
    waiting: Watch,
}

impl Notifier {
    /// Takes in the chats as they are now. A chat whose state turned
    /// into one that calls for a notice gets one, unless the window is
    /// `focused`: the person sees it there. A chat seen for the first
    /// time gets none: it was so before. A chat no longer there is
    /// forgotten.
    pub fn observe(
        &mut self,
        sightings: &[Sighting],
        focused: bool,
        sink: &mut dyn Sink,
    ) {
        let mut seen = HashMap::with_capacity(sightings.len());
        for sighting in sightings {
            let mut edge = match seen.remove(&sighting.run) {
                Some(already) => already,
                None => self.seen.remove(&sighting.run).unwrap_or_default(),
            };
            if edge.observe(Kind::of(&sighting.attention), focused)
                && let Some(notice) = sighting.notice()
            {
                sink.show(notice);
            }
            seen.insert(sighting.run.clone(), edge);
        }
        self.seen = seen;
    }

    /// Takes in what waits on the person as it is now, by plugin: each
    /// thing that started waiting since gets a notice that opens its
    /// run, unless the window is `focused`.
    pub fn waiting(
        &mut self,
        waiting: &[(&str, Waiting)],
        focused: bool,
        sink: &mut dyn Sink,
    ) {
        for alert in self.waiting.observe(waiting) {
            let Some(run) = alert.run.filter(|_| !focused) else {
                continue;
            };
            sink.show(Notice {
                run,
                kind: Kind::Waiting,
                title: alert.title,
                body: alert.body,
            });
        }
    }

    /// A turn of `main`, `repo`'s main chat, left conflicts in `files`
    /// files: said each time, unless the window is `focused`.
    pub fn conflicts_left(
        &mut self,
        main: &RunId,
        repo: &str,
        files: usize,
        focused: bool,
        sink: &mut dyn Sink,
    ) {
        if focused {
            return;
        }
        sink.show(Notice {
            run: main.clone(),
            kind: Kind::ConflictsOnMain,
            title: "Conflicts are still on main".into(),
            body: format!(
                "heiko's turn left conflicts in {} · {repo}",
                count(files, "file")
            ),
        });
    }
}

/// Notices given to the plugin that fills `heiko.notify` as each goes, so
/// the person's pick counts at once. An opened notice's chat goes to
/// `clicked`.
pub struct Slotted {
    slots: Arc<Mutex<Fills>>,
    clicked: mpsc::UnboundedSender<RunId>,
}

impl Slotted {
    pub fn new(
        slots: Arc<Mutex<Fills>>,
        clicked: mpsc::UnboundedSender<RunId>,
    ) -> Self {
        Self { slots, clicked }
    }
}

impl Sink for Slotted {
    fn show(&mut self, notice: Notice) {
        let filler = self.slots.lock().expect("not poisoned").get(&NOTIFY);
        let Some(filler) = filler else {
            return;
        };
        let (clicked, run) = (self.clicked.clone(), notice.run);
        filler.show(
            notify::Notice {
                title: notice.title,
                body: notice.body,
            },
            Box::new(move || {
                let _ = clicked.send(run);
            }),
        );
    }
}

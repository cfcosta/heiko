//! The run as the interface shows it, kept apart from GPUI so it can be
//! built and tested without a window.
//!
//! A [`RunView`] is fed the same [`RunEvent`]s a [`heiko_agent::agent::Run`]
//! streams, through [`RunView::apply`]. Plugin decisions that no event
//! carries yet (a chosen reasoning effort, the notes memory added, which
//! rule blocked a call) come in as a [`RunUpdate`], until plugins report
//! them as events of their own.

mod events;
mod folding;
mod history;
#[cfg(test)]
mod tests;
mod types;

use heiko_agent::{event::LimitKind, tool::RunId};
pub use heiko_ui_kit::{
    diff::{DiffKind, DiffLine},
    format::{clock, grouped, tokens},
    theme::Tone,
};
use heiko_ui_plugin::vcs::LAND;
pub use heiko_ui_plugin::{
    CallData,
    CallResult,
    CardMark,
    Dropped,
    OutputCut,
    PlanField,
    PluginStatus,
    summarize_args,
    vcs::LandingRecord,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
pub use types::{
    BranchCode,
    ChildKind,
    ChildRun,
    CodeState,
    ContextParts,
    ContextWindow,
    DROPPED_RECORD,
    Ending,
    FileChange,
    FileKind,
    FileStat,
    HEIKO_MESSAGE_RECORD,
    Item,
    LANDING_RECORD,
    LandedCard,
    Limits,
    LogLine,
    Meter,
    Origin,
    Picture,
    PluginNote,
    RepoLanding,
    RunStatus,
    RunUpdate,
    Stored,
    ToolCard,
    ToolState,
    Totals,
    pictures,
    proposed_text,
    user_words,
};

pub use self::folding::FoldEffect;
use self::{
    events::lists_landing,
    folding::Folding,
    types::{LOG_LIMIT, first_line, line_count},
};

/// One run, as the transcript, the inspector and the run list show it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunView {
    pub id: RunId,
    /// What the run list calls it.
    pub title: String,
    pub agent: String,
    pub model: String,
    /// The project the run belongs to; empty when the host did not say.
    #[serde(default)]
    pub project: heiko_ui_plugin::ProjectId,
    /// The repositories the run works in, its home first; none when the
    /// host did not say.
    #[serde(default)]
    pub repos: Vec<heiko_ui_plugin::RepoId>,
    /// The id of the issue the run works on (ADR 0075), once the host
    /// said: the plugin that keeps the project's issues knows the rest
    /// ([`heiko_ui_plugin::points::ISSUES`]).
    #[serde(default)]
    pub issue: Option<String>,
    pub status: RunStatus,
    pub turn: u32,
    pub items: Vec<Item>,
    /// The `RunPlan` fields worth showing, after every plugin's `start`.
    pub plan: Vec<PlanField>,
    pub limits: Limits,
    pub usage: Totals,
    pub context: ContextWindow,
    pub plugins: Vec<PluginStatus>,
    /// Sub-agents and forks started from this run.
    pub children: Vec<ChildRun>,
    /// Where the run came from.
    pub origin: Origin,
    /// When it started, as the run list shows it.
    pub started: String,
    /// The last run events, newest last, for the Events tab.
    pub log: Vec<LogLine>,
    /// What the chat cost before its latest message: each start of a
    /// resumed run reports only its own cost.
    pub cost_before: f64,
    /// Each plugin's state in the run, as its fold leaves it, by plugin
    /// name (ADR 0017).
    #[serde(default)]
    pub plugin_states:
        std::collections::BTreeMap<String, heiko_ui_plugin::PluginValue>,
    /// What each plugin named the context rewrite it is about to make
    /// ([`heiko_ui_plugin::RunCx::rewrite`]).
    #[serde(default)]
    pending_rewrites: std::collections::BTreeMap<String, String>,
    /// How a chat under main ended for good, once it landed or was
    /// dropped: it takes no more messages, and its screen is read-only.
    /// `None` for a run that can go on.
    #[serde(default)]
    pub ending: Option<Ending>,
    /// A main chat's: the finished chats waiting to land on it, in the
    /// order they land (ADR 0024). Empty for any other run.
    #[serde(default)]
    pub landing_queue: Vec<crate::queue::Waiting>,
    /// A main chat's: conflicts a turn left on its stack, until it is
    /// clean. Nothing lands on it and no chat forks it meanwhile.
    #[serde(default)]
    pub main_conflicts: Option<crate::queue::MainConflicts>,
    /// What landing it on its parent would do, as the host last worked
    /// it out in the background: a finished fork's. Gone once it goes
    /// on.
    #[serde(default)]
    pub forecast: Option<crate::attention::Forecast>,
    /// A run that works in several repositories: where it stands in
    /// each as far as landing goes, in the order of [`Self::repos`].
    /// Empty for a run of one repository.
    #[serde(default)]
    pub landings: Vec<RepoLanding>,
    /// What heiko steered the run with to tell it of a call's later end,
    /// until the run reads it: the steer it reads with these words draws
    /// nothing, as the call's row says the end ([`Self::call_ended`]).
    #[serde(default)]
    pub unread_ends: Vec<String>,
}

impl RunView {
    /// Lets the run into `repo` too: it works there beside its home.
    /// One it works in already stays once.
    pub fn enter(&mut self, repo: heiko_ui_plugin::RepoId) {
        if !self.repos.contains(&repo) {
            self.repos.push(repo);
        }
        self.settle_landings();
    }

    /// Makes [`Self::landings`] one for each repository of a run that
    /// works in several, in their order, keeping what is known.
    pub fn settle_landings(&mut self) {
        if self.repos.len() < 2 {
            self.landings.clear();
            return;
        }
        let mut known = std::mem::take(&mut self.landings);
        self.landings = self
            .repos
            .iter()
            .map(|repo| {
                match known.iter().position(|landing| &landing.repo == repo) {
                    Some(at) => known.swap_remove(at),
                    None => RepoLanding {
                        repo: repo.clone(),
                        ..RepoLanding::default()
                    },
                }
            })
            .collect();
    }

    /// Where the run stands in `repo` as far as landing goes, to change
    /// it; `repo` is one it works in.
    pub fn landing_in(
        &mut self,
        repo: &heiko_ui_plugin::RepoId,
    ) -> &mut RepoLanding {
        if !self.landings.iter().any(|landing| &landing.repo == repo) {
            self.landings.push(RepoLanding {
                repo: repo.clone(),
                ..RepoLanding::default()
            });
        }
        self.landings
            .iter_mut()
            .find(|landing| &landing.repo == repo)
            .expect("just made")
    }

    /// What landing the run would do, everywhere it has more to land:
    /// its home's forecast for a run of one repository, else every
    /// repository's together.
    pub fn landing_forecast(&self) -> Option<crate::attention::Forecast> {
        if self.landings.is_empty() {
            return self.forecast.clone();
        }
        let waiting: Vec<&crate::attention::Forecast> = self
            .landings
            .iter()
            .filter(|landing| landing.landed.is_none())
            .filter_map(|landing| landing.forecast.as_ref())
            .collect();
        (!waiting.is_empty()).then(|| crate::attention::Forecast {
            changes: waiting.iter().map(|forecast| forecast.changes).sum(),
            conflicts: waiting
                .iter()
                .flat_map(|forecast| forecast.conflicts.iter().cloned())
                .collect(),
        })
    }

    /// Marks it landed in every repository it works in, as a fork's
    /// landing lands it in all at once (ADR 0076): each with the changes
    /// its forecast there counted.
    pub fn landed_everywhere_now(&mut self) {
        self.settle_landings();
        for landing in &mut self.landings {
            landing.landed = Some(
                landing
                    .forecast
                    .take()
                    .map_or(0, |forecast| forecast.changes),
            );
            landing.failed = None;
        }
    }

    /// Removes pending context-rewrite keys for plugins matching `drop`.
    pub(crate) fn strip_pending_rewrites(
        &mut self,
        drop: impl Fn(&str) -> bool,
    ) {
        self.pending_rewrites.retain(|plugin, _| !drop(plugin));
    }

    /// The run's tool calls, as a plugin sees them.
    pub fn cards(&self) -> Vec<heiko_ui_plugin::CardInfo> {
        Folding::cards_of(self)
    }

    /// The run, as a plugin's UI sees it.
    pub fn info(&self) -> heiko_ui_plugin::RunInfo {
        heiko_ui_plugin::RunInfo {
            id: self.id.clone(),
            project: self.project.clone(),
            repos: self.repos.clone(),
            issue: self.issue.clone(),
            live: self.status.is_live(),
            title: self.title.clone(),
            answer: (!self.status.is_live())
                .then(|| self.last_text().map(str::to_owned))
                .flatten(),
            context: self.context.used,
            window: self.context.window,
        }
    }

    pub fn last_text(&self) -> Option<&str> {
        self.items.iter().rev().find_map(|item| match item {
            Item::Text(text) => Some(text.as_str()),
            _ => None,
        })
    }

    /// The last edit that changed a file, with its diff: the lines, and
    /// each one's number in its version of the file.
    pub fn last_diff(&self) -> Option<(&ToolCard, Vec<DiffLine>, Vec<u32>)> {
        self.items.iter().rev().find_map(|item| match item {
            Item::Tool(card) => {
                let result = card.data.result.as_ref()?;
                let diff = result.details.as_ref()?.get("diff")?.as_str()?;
                Some((
                    &**card,
                    heiko_ui_kit::diff::parse(diff),
                    heiko_ui_kit::diff::line_numbers(diff),
                ))
            }
            _ => None,
        })
    }

    /// Plugin notes from before the model's first turn: what each
    /// plugin's `start` decided.
    pub fn start_notes(&self) -> impl Iterator<Item = &PluginNote> {
        self.items
            .iter()
            .take_while(|item| {
                matches!(
                    item,
                    Item::User(_) | Item::Plugin(_) | Item::Anchor { .. }
                )
            })
            .filter_map(|item| match item {
                Item::Plugin(note) => Some(note),
                _ => None,
            })
    }

    /// The latest context rewrite, as `(plugin, before, after, detail)`.
    /// What fills the context now, estimated; `None` before the model
    /// has counted it.
    pub fn context_parts(&self) -> Option<ContextParts> {
        (self.context.used > 0)
            .then(|| ContextParts::estimate(&self.items, self.context.used))
    }

    /// Tool calls a plugin blocked or flagged.
    pub fn reviews(&self) -> impl Iterator<Item = &ToolCard> {
        self.items.iter().filter_map(|item| match item {
            Item::Tool(card)
                if matches!(
                    card.state,
                    ToolState::Blocked { .. } | ToolState::Flagged { .. }
                ) =>
            {
                Some(&**card)
            }
            _ => None,
        })
    }

    /// Applies any update. Unknown call ids are ignored: the card may
    /// belong to a run the view has not seen start.
    pub fn update(&mut self, update: RunUpdate) {
        match update {
            RunUpdate::Event(event) => self.apply(&event),
            RunUpdate::User(text) => self.push_user(text),
            RunUpdate::Note(note) => self.push_note(note),
            RunUpdate::Plan(plan) => self.set_plan(plan),
            RunUpdate::Plugins(plugins) => self.set_plugins(plugins),
            RunUpdate::Limits(limits) => self.limits = limits,
            RunUpdate::Context(context) => self.context = context,
            RunUpdate::Tool { call_id, state } => {
                self.mark_tool(&call_id, state);
            }
            RunUpdate::ToolPlugin { call_id, plugin } => {
                if let Some(card) = self.tool_mut(&call_id) {
                    card.from_plugin = Some(plugin);
                }
            }
        }
    }

    /// The work the call `ended.call` left going ended: its card keeps
    /// the end, for its tool's plugin to draw in the call's row. `steered`
    /// is what heiko steered the run with to tell it, which the
    /// transcript never draws ([`Self::unread_ends`]). False when no card
    /// has that id: a nested call's, which has no row.
    pub fn call_ended(
        &mut self,
        ended: &heiko_ui_plugin::LaterEnd,
        steered: Option<String>,
    ) -> bool {
        self.unread_ends.extend(steered);
        for item in self.items.iter_mut().rev() {
            let Item::Tool(card) = item else {
                continue;
            };
            if card.call_id == ended.call {
                std::sync::Arc::make_mut(&mut card.data).later =
                    Some(heiko_ui_plugin::Later::Ended(ended.details.clone()));
                return true;
            }
            if heiko_ui_plugin::nested_under(&ended.call, &card.call_id) {
                std::sync::Arc::make_mut(&mut card.data)
                    .nested_later
                    .insert(
                        ended.call.clone(),
                        heiko_ui_plugin::Later::Ended(ended.details.clone()),
                    );
                return true;
            }
        }
        false
    }

    /// heiko started again since the run's calls returned: the work they
    /// left going ended with the heiko that ran it, and no later end will
    /// come. A call none reached says so
    /// ([`heiko_ui_plugin::Later::Unseen`]), so its row stops saying it
    /// goes.
    pub fn outlived_its_work(&mut self) {
        for item in &mut self.items {
            if let Item::Tool(card) = item
                && card.data.later.is_none()
            {
                std::sync::Arc::make_mut(&mut card.data).later =
                    Some(heiko_ui_plugin::Later::Unseen);
            }
        }
    }

    /// The run read a steer with `text`: true when it was heiko's word of
    /// a call's later end ([`Self::call_ended`]), which draws nothing.
    pub fn read_end(&mut self, text: &str) -> bool {
        let Some(at) = self.unread_ends.iter().position(|said| said == text)
        else {
            return false;
        };
        self.unread_ends.remove(at);
        true
    }

    /// Adds the user's message. The run's own events never carry it. A
    /// plugin that reads it as its own draws it (a `/goal`).
    pub fn push_user(&mut self, text: impl Into<String>) {
        self.items.push(Item::User(text.into()));
    }

    /// The images sent with the message just pushed; none adds nothing.
    pub fn push_pictures(&mut self, pictures: Vec<Picture>) {
        if !pictures.is_empty() {
            self.items.push(Item::Pictures(pictures));
        }
    }

    pub fn push_note(&mut self, note: PluginNote) {
        self.items.push(Item::Plugin(note));
    }

    pub fn set_plan(&mut self, plan: Vec<PlanField>) {
        self.plan = plan;
    }

    pub fn set_plugins(&mut self, plugins: Vec<PluginStatus>) {
        self.plugins = plugins;
    }

    /// Changes a tool card's state, for decisions no event reports yet.
    /// Returns false if no card has that call id.
    pub fn mark_tool(&mut self, call_id: &str, state: ToolState) -> bool {
        self.tool_mut(call_id)
            .map(|card| card.state = state)
            .is_some()
    }

    pub fn tool(&self, call_id: &str) -> Option<&ToolCard> {
        self.items.iter().rev().find_map(|item| match item {
            Item::Tool(card) if card.call_id == call_id => Some(&**card),
            _ => None,
        })
    }

    pub fn tool_mut(&mut self, call_id: &str) -> Option<&mut ToolCard> {
        self.items.iter_mut().rev().find_map(|item| match item {
            Item::Tool(card) if card.call_id == call_id => Some(&mut **card),
            _ => None,
        })
    }

    /// The card a call shows on: its own, or, for a call a tool made
    /// through the loop (`<parent>/<n>`, at any depth), the card of the
    /// model's call it came from. Nested calls never reach the
    /// transcript, so they never get a card of their own.
    pub fn card_of(&self, call_id: &str) -> Option<&ToolCard> {
        self.items.iter().rev().find_map(|item| match item {
            Item::Tool(card)
                if card.call_id == call_id
                    || heiko_ui_plugin::nested_under(
                        call_id,
                        &card.call_id,
                    ) =>
            {
                Some(&**card)
            }
            _ => None,
        })
    }

    /// [`Self::card_of`], to change.
    pub fn card_of_mut(&mut self, call_id: &str) -> Option<&mut ToolCard> {
        self.items.iter_mut().rev().find_map(|item| match item {
            Item::Tool(card)
                if card.call_id == call_id
                    || heiko_ui_plugin::nested_under(
                        call_id,
                        &card.call_id,
                    ) =>
            {
                Some(&mut **card)
            }
            _ => None,
        })
    }

    /// The tool and arguments of the call `call_id`: a model's call, or
    /// a call nested under one (at any depth) while that call runs. A
    /// nested call is known only until the model's call ends: its card
    /// keeps nothing of it after (ADR 0018).
    pub fn call(&self, call_id: &str) -> Option<(&str, &Value)> {
        let card = self.card_of(call_id)?;
        if card.call_id == call_id {
            return Some((card.tool.as_str(), card.args()));
        }
        card.data
            .nested
            .iter()
            .find(|call| call.id == call_id)
            .map(|call| (call.tool.as_str(), &call.args))
    }

    /// Whether the call `call_id`, which just ended, proposed the run's
    /// landing with `vcs_land` (ADR 0014):
    ///
    /// - a model's `vcs_land` call that succeeded;
    /// - a `vcs_land` nested under a model's call, at any depth, that
    ///   succeeded, while the model's call runs;
    /// - a model's call whose result lists a `vcs_land` that succeeded
    ///   among the calls it made (`details.calls`, as codemode's do).
    ///   That is all a stored run has of its nested calls, and what a
    ///   live card keeps of them once the call ended.
    ///
    /// A run that proposed may be told so more than once, by a nested
    /// call and by the call that made it: the workspace keeps a set.
    pub fn proposes_landing(&self, call_id: &str) -> bool {
        let Some(card) = self.card_of(call_id) else {
            return false;
        };
        if card.call_id != call_id {
            return card.data.nested.iter().any(|call| {
                call.id == call_id
                    && call.tool == LAND
                    && call.result.as_ref().is_some_and(|result| !result.error)
            });
        }
        (card.tool == LAND && matches!(card.state, ToolState::Done { .. }))
            || card
                .data
                .result
                .as_ref()
                .and_then(|result| result.details.as_ref())
                .is_some_and(lists_landing)
    }

    /// Puts the `secs` the model reasoned (`HostUpdate::Reasoned`) on
    /// the reasoning it streamed. A model that streamed none and answered
    /// after a second or more gets a reasoning item of its own, holding
    /// only the time.
    pub fn reasoned(&mut self, secs: u64, answered: bool) {
        match self.items.last_mut() {
            Some(Item::Thinking {
                secs: open @ None, ..
            }) => *open = Some(secs),
            _ if answered && secs > 0 => self.items.push(Item::Thinking {
                text: String::new(),
                secs: Some(secs),
            }),
            _ => {}
        }
    }

    /// One meter per limit the run has.
    pub fn meters(&self) -> Vec<Meter> {
        let mut meters = Vec::new();
        if let Some(max) = self.limits.max_turns {
            meters.push(Meter::new(
                LimitKind::Turns,
                format!("{} / {max}", self.turn),
                self.turn as f32 / max as f32,
            ));
        }
        if let Some(max) = self.limits.max_tokens {
            meters.push(Meter::new(
                LimitKind::Tokens,
                format!("{} / {}", tokens(self.usage.tokens), tokens(max)),
                self.usage.tokens as f32 / max as f32,
            ));
        }
        if let Some(max) = self.limits.timeout {
            meters.push(Meter::new(
                LimitKind::Time,
                format!("{} / {}", clock(self.limits.elapsed), clock(max)),
                self.limits.elapsed.as_secs_f32() / max.as_secs_f32(),
            ));
        }
        meters
    }
}

impl RunView {
    /// What a plugin reported: a plugin with its UI folds it; other
    /// plugins' reports only reach the event log.
    pub fn report(&mut self, plugin: &str, body: &Value) {
        if crate::plugins::registry().get(plugin).is_some() {
            self.fold(plugin, body);
        }
    }
}

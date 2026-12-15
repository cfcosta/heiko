//! What a plugin's UI reaches as it draws: its data, the run it draws
//! for, and a [`Handle`] back to the interface for what a click asks.

use std::{collections::BTreeMap, rc::Rc};

use heiko_agent::tool::RunId;
use heiko_ui_data::{assets::Icon, theme::Tone};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::UiPlugin;

/// A run, as a contribution or a page sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunInfo {
    pub id: RunId,
    /// The project it belongs to.
    pub project: crate::ProjectId,
    /// The repositories it works in, its home first.
    pub repos: Vec<crate::RepoId>,
    /// The id of the issue it works on (ADR 0075), once it has one: the
    /// plugin that keeps the project's issues knows the rest
    /// ([`crate::points::ISSUES`]).
    pub issue: Option<String>,
    /// Whether it is going now.
    pub live: bool,
    /// Its title.
    pub title: String,
    /// The model's last text, once the run has finished: its answer.
    pub answer: Option<String>,
    /// The tokens in its context, and its model's window when known.
    pub context: u64,
    pub window: Option<u64>,
}

/// A page to open: a plugin's page and its parameters. A parameter
/// left empty is the one at hand where the link is followed: `run` the
/// run in view, `project` the project open.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Default,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(default)]
pub struct Link {
    /// The plugin whose page it is; `None` is the plugin making the link.
    #[n(0)]
    pub plugin: Option<String>,
    #[n(1)]
    pub page: String,
    #[n(2)]
    pub params: BTreeMap<String, String>,
}

impl Link {
    /// The page `page` of the plugin making the link.
    pub fn page(page: impl Into<String>) -> Self {
        Self {
            plugin: None,
            page: page.into(),
            params: BTreeMap::new(),
        }
    }

    /// The page `page` of `plugin`.
    pub fn to(plugin: impl Into<String>, page: impl Into<String>) -> Self {
        Self {
            plugin: Some(plugin.into()),
            ..Self::page(page)
        }
    }

    pub fn param(
        mut self,
        name: impl Into<String>,
        value: impl Into<String>,
    ) -> Self {
        self.params.insert(name.into(), value.into());
        self
    }

    /// This link, made by `plugin` when it names no plugin.
    pub fn from(mut self, plugin: &str) -> Self {
        self.plugin.get_or_insert_with(|| plugin.to_owned());
        self
    }
}

/// An entry in the interface's navigation: the sidebar, the phone's
/// lists, and search.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct NavEntry {
    #[n(0)]
    pub label: String,
    #[n(1)]
    pub icon: Icon,
    /// A count beside the label, or small print: `12 notes`. What of
    /// it waits on the person is an item of the inbox
    /// ([`crate::points::INBOX`]), never a mark here (ADR 0075).
    #[n(2)]
    pub detail: Option<String>,
    #[n(3)]
    pub to: Link,
}

impl NavEntry {
    pub fn new(label: impl Into<String>, icon: Icon, to: Link) -> Self {
        Self {
            label: label.into(),
            icon,
            detail: None,
            to,
        }
    }

    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }
}

/// A plugin's line in a run's plugin list: what it is doing.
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
pub struct PluginStatus {
    #[n(0)]
    pub name: String,
    #[n(1)]
    pub state: String,
    #[n(2)]
    pub tone: Tone,
}

/// What a plugin adds to a run's row in the sidebar: a line under its
/// title, and small print at its end.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct RowNote {
    /// Under the title in the sidebar.
    #[n(0)]
    pub line: Option<String>,
    /// Under the title in a phone's list, which has room for more.
    #[n(1)]
    pub phone_line: Option<String>,
    /// At the row's end, after its icon.
    #[n(2)]
    pub count: Option<String>,
    #[n(3)]
    pub icon: Icon,
    #[n(4)]
    pub tone: Tone,
    /// What the plugin says of the run's item in the inbox, while the
    /// run waits there (ADR 0075): a goal's.
    #[n(5)]
    #[serde(default)]
    pub waits: Option<RowWaits>,
}

/// What a plugin says of a run's item in the inbox ([`RowNote::waits`]):
/// the item is the run's own, and the plugin words it.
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
pub struct RowWaits {
    /// The item's line: `The goal is not met, 2 of 2 continuations
    /// used`.
    #[n(0)]
    pub line: String,
    /// What the card the run ends on says, for a run that stopped: `The
    /// goal is not met`. Empty leaves the card heiko's own words.
    #[n(1)]
    #[serde(default)]
    pub prompt: String,
    /// The plugin's answer on that card, before heiko's own: `Continue,
    /// 2 more`. One of its actions, carried out on the run.
    #[n(2)]
    #[serde(default)]
    pub answer: Option<crate::points::InboxAction>,
}

/// A kind of repository the plugin makes, with a section of the sidebar
/// for them, and of the phone's list (ADR 0045's repository kinds): an
/// agent's.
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
pub struct RepoKind {
    /// The kind, as the catalog's repositories carry it: `agent`.
    #[n(0)]
    pub kind: String,
    /// The section's heading: `Agents`.
    #[n(1)]
    pub title: String,
    /// The page its heading opens; the plugin's own when it names none.
    #[n(2)]
    pub page: Link,
    /// The page its `+` opens, to make one.
    #[n(3)]
    pub new: Option<Link>,
    /// What the section says while there are none.
    #[n(4)]
    pub empty: String,
    /// Where the sidebar lists them.
    #[n(5)]
    #[serde(default)]
    pub place: KindPlace,
}

/// Where the sidebar lists a kind's repositories.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[cbor(index_only)]
pub enum KindPlace {
    /// A section of their own, with a row each: the agents'.
    #[default]
    #[n(0)]
    Section,
    /// Their chats under Plugins: the plugins repository's (ADR 0027).
    #[n(1)]
    Plugins,
}

/// What waits on the person among the plugin's things, as the interface
/// tells them while they are away: an agent's notes, its questions, its
/// spent day (ADR 0037). Each new one is a notice, once.
#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct Waiting {
    #[n(0)]
    pub groups: Vec<WaitGroup>,
}

/// The things of one of the plugin's own, such as an agent, that wait on
/// the person.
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
pub struct WaitGroup {
    /// What they are of, by name: the agent's.
    #[n(0)]
    pub name: String,
    /// The run a notice of theirs opens.
    #[n(1)]
    pub run: Option<RunId>,
    #[n(2)]
    pub items: Vec<WaitItem>,
    /// What one notice says of them all, for a group first seen with
    /// some waiting: what was left while no one was told.
    #[n(3)]
    pub away: Option<WaitItem>,
}

/// One thing that waits on the person, by an id that stays while it
/// waits, and the notice's words.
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
pub struct WaitItem {
    #[n(0)]
    pub id: String,
    #[n(1)]
    pub title: String,
    #[n(2)]
    pub body: String,
}

/// A field of a run's plan, and who set it.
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
pub struct PlanField {
    #[n(0)]
    pub name: String,
    #[n(1)]
    pub value: String,
    #[n(2)]
    pub set_by: Option<String>,
}

/// What a plugin's UI asks of the interface. It crosses to a phone that
/// clicked when it is for that phone's window (ADR 0046).
#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(tag = "request", content = "with", rename_all = "snake_case")]
pub enum Request {
    /// The plugin's host half carries it out (`UiPlugin::act`).
    #[n(0)]
    Act(#[cbor(n(0), with = "heiko_ai::cbor_json")] Value),
    /// Dispatches an action with a request ID and tracks it on the current page.
    #[n(1)]
    TrackAction {
        #[cbor(n(0), with = "heiko_ai::cbor_json")]
        action: Value,
        #[n(1)]
        key: String,
        #[cbor(n(2), with = "heiko_ai::cbor_json")]
        data: Value,
    },

    #[n(2)]
    Navigate(#[n(0)] Link),
    #[n(3)]
    Alert {
        #[n(0)]
        title: String,
        #[n(1)]
        message: String,
    },
    /// Saves the plugin's settings: everywhere, or `project`'s own copy.
    /// No value drops a project's copy (ADR 0029).
    #[n(4)]
    Settings {
        #[n(0)]
        project: Option<String>,
        #[cbor(n(1), with = "heiko_ai::cbor_json::option")]
        value: Option<Value>,
    },
    /// Folds `body` into the run's state now, and stores it as the
    /// plugin's record with the run: a change the interface makes
    /// (pause a goal).
    #[n(5)]
    Record {
        #[n(0)]
        run: RunId,
        #[cbor(n(1), with = "heiko_ai::cbor_json")]
        body: Value,
    },
    /// Sends `text` to a run going on.
    #[n(6)]
    Steer {
        #[n(0)]
        run: RunId,
        #[n(1)]
        text: String,
    },
    /// Sends `text` as the next message: to `run`, or as a new run.
    #[n(7)]
    Send {
        #[n(0)]
        run: Option<RunId>,
        #[n(1)]
        text: String,
    },
    /// Starts a run in the project `project` with `text` as its first
    /// message, and opens it: in its repository named `repo`, or its
    /// first.
    #[n(8)]
    Start {
        #[n(0)]
        project: String,
        #[n(1)]
        repo: Option<String>,
        #[n(2)]
        text: String,
    },
    /// Puts `text` in the composer.
    #[n(9)]
    Composer(#[n(0)] String),
    /// Shows the run's details: the inspector, or a phone's sheet.
    #[n(10)]
    RunDetails,
    /// Opens the pane of the run in view ([`crate::points::PANE`]).
    #[n(11)]
    OpenPane,
    /// Sends what the composer holds, as Enter in it would.
    #[n(12)]
    Submit,
    /// Draws the interface again.
    #[n(13)]
    Refresh,
    /// Opens a run's conversation.
    #[n(14)]
    OpenRun(#[n(0)] RunId),
    /// Opens a page of the web in the person's browser.
    #[n(15)]
    OpenUrl(#[n(0)] String),
    /// Shows a file or folder in the system's file manager.
    #[n(16)]
    Reveal(#[n(0)] std::path::PathBuf),
    /// Opens a file with the system's application for it.
    #[n(17)]
    Open(#[n(0)] std::path::PathBuf),
    /// Puts text on the clipboard.
    #[n(18)]
    Copy(#[n(0)] String),
    /// Cancels a run going on, as its Cancel button does.
    #[n(19)]
    Cancel(#[n(0)] RunId),
    /// Shows `text` over the composer for a moment: what a command did
    /// when it started nothing where it was typed.
    #[n(20)]
    Note(#[n(0)] String),
    /// Ends the plugin's step of first-run setup ([`crate::points::SETUP`]):
    /// setup goes on to the next step, or to Ready.
    #[n(21)]
    SetupDone,
    /// Sets `key` of the plugin's UI state, or forgets it: every
    /// interface of this heiko shows the change, and the host keeps it
    /// (ADR 0045).
    #[n(22)]
    Ui {
        #[n(0)]
        key: String,
        #[cbor(n(1), with = "heiko_ai::cbor_json::option")]
        value: Option<Value>,
    },
    /// Keeps a value in this window only, including drafts with credentials.
    #[n(23)]
    LocalUi {
        #[n(0)]
        key: String,
        #[cbor(n(1), with = "heiko_ai::cbor_json::option")]
        value: Option<Value>,
    },
    /// Sets window-local UI state that expires when its page is left.
    #[n(24)]
    TransientUi {
        #[n(0)]
        key: String,
        #[cbor(n(1), with = "heiko_ai::cbor_json::option")]
        value: Option<Value>,
    },
    /// Sets state that follows the current page even when settings change.
    #[n(25)]
    PageUi {
        #[n(0)]
        key: String,
        #[cbor(n(1), with = "heiko_ai::cbor_json::option")]
        value: Option<Value>,
    },
    /// Submits a local editor and closes it only after the matching save.
    /// The status key exposes pending state and a recoverable error to the page.
    #[n(26)]
    SaveUi {
        #[cbor(n(0), with = "heiko_ai::cbor_json")]
        action: Value,
        #[n(1)]
        editor: String,
        #[n(2)]
        drafts: Vec<String>,
        #[n(3)]
        status: String,
    },
    /// Asks the plugin's host half to carry out `action`, whose answer
    /// is the picture `key` the interface keeps
    /// ([`crate::tree::Node::Image`]).
    #[n(27)]
    Fetch {
        #[n(0)]
        key: String,
        #[cbor(n(1), with = "heiko_ai::cbor_json")]
        action: Value,
    },
}

impl Request {
    /// Whether it is for the window whose click asked it, rather than
    /// for every interface (ADR 0046): what a phone carries out itself
    /// when the computer ran its click.
    pub fn for_window(&self) -> bool {
        matches!(
            self,
            Self::Navigate(_)
                | Self::Alert { .. }
                | Self::Composer(_)
                | Self::RunDetails
                | Self::OpenPane
                | Self::Submit
                | Self::Refresh
                | Self::OpenRun(_)
                | Self::OpenUrl(_)
                | Self::Reveal(_)
                | Self::Open(_)
                | Self::Copy(_)
                | Self::Note(_)
                | Self::SetupDone
                | Self::LocalUi { .. }
                | Self::TransientUi { .. }
                | Self::PageUi { .. }
                | Self::TrackAction { .. }
                | Self::SaveUi { .. }
        )
    }
}

/// Where a [`Handle`]'s requests go: the interface, which carries out
/// what `plugin` asked once the plugin's handler returns.
pub type Sink = Rc<dyn Fn(&'static str, Request)>;
pub type ActionSink = Rc<dyn Fn(&'static str, Value)>;

/// A plugin's way back to the interface from what it carries out: an
/// action, a reply, a command or a key.
#[derive(Clone)]
pub struct Handle {
    plugin: &'static str,
    sink: Sink,
    action: Option<ActionSink>,
}

impl Handle {
    pub fn new(plugin: &'static str, sink: Sink) -> Self {
        Self {
            plugin,
            sink,
            action: None,
        }
    }

    /// Separates the primary effect of an action from its incidental requests.
    pub fn with_action_sink(mut self, sink: ActionSink) -> Self {
        self.action = Some(sink);
        self
    }

    /// The plugin the handle speaks for.
    pub fn plugin(&self) -> &'static str {
        self.plugin
    }

    pub fn request(&self, request: Request) {
        (self.sink)(self.plugin, request);
    }

    /// Asks the plugin's host half for the picture or tree `key` with
    /// `action`; the answer goes to what the interface keeps of them.
    pub fn fetch(&self, key: String, action: Value) {
        self.request(Request::Fetch { key, action });
    }

    /// Sets `key` of the plugin's UI state to `value`, or forgets it.
    pub fn set_ui(&self, key: impl Into<String>, value: Option<Value>) {
        self.request(Request::Ui {
            key: key.into(),
            value,
        });
    }

    /// Starts an action tracked in this window and page under `key`.
    pub fn track_action(
        &self,
        action: impl Serialize,
        key: impl Into<String>,
        data: Value,
    ) {
        self.request(Request::TrackAction {
            action: serde_json::to_value(action).unwrap_or_default(),
            key: key.into(),
            data,
        });
    }

    /// Sets a window-local UI value without writing it to shared state.
    pub fn set_local_ui(&self, key: impl Into<String>, value: Option<Value>) {
        self.request(Request::LocalUi {
            key: key.into(),
            value,
        });
    }

    /// Sets window-local UI state scoped to the current page.
    pub fn set_transient_ui(
        &self,
        key: impl Into<String>,
        value: Option<Value>,
    ) {
        self.request(Request::TransientUi {
            key: key.into(),
            value,
        });
    }

    /// Sets a window-local value until this page is left.
    pub fn set_page_ui(&self, key: impl Into<String>, value: Option<Value>) {
        self.request(Request::PageUi {
            key: key.into(),
            value,
        });
    }

    /// Saves the editor's current inputs and waits for a correlated host result.
    pub fn save_ui(
        &self,
        action: impl Serialize,
        editor: String,
        drafts: Vec<String>,
        status: String,
    ) {
        self.request(Request::SaveUi {
            action: serde_json::to_value(action).unwrap_or_default(),
            editor,
            drafts,
            status,
        });
    }

    /// Asks the plugin's host half to carry out `action`.
    pub fn act(&self, action: impl Serialize) {
        let action = serde_json::to_value(action).unwrap_or_default();
        self.request(Request::Act(action));
    }

    /// Marks the host effect that implements the user's current action.
    /// Untracked callers receive an ordinary action request.
    pub fn act_for_action(&self, action: impl Serialize) {
        let Ok(action) = serde_json::to_value(action) else {
            return;
        };
        match &self.action {
            Some(sink) => sink(self.plugin, action),
            None => self.request(Request::Act(action)),
        }
    }

    pub fn navigate(&self, link: Link) {
        self.request(Request::Navigate(link.from(self.plugin)));
    }

    pub fn alert(&self, title: impl Into<String>, message: impl Into<String>) {
        self.request(Request::Alert {
            title: title.into(),
            message: message.into(),
        });
    }

    /// Saves the plugin's settings everywhere.
    pub fn save_settings(&self, settings: &impl Serialize) {
        self.save_settings_in(None, settings);
    }

    /// Saves the plugin's settings everywhere, or as `project`'s own
    /// copy.
    pub fn save_settings_in(
        &self,
        project: Option<&str>,
        settings: &impl Serialize,
    ) {
        let value = serde_json::to_value(settings).unwrap_or_default();
        self.request(Request::Settings {
            project: project.map(str::to_owned),
            value: Some(value),
        });
    }

    /// Drops `project`'s own copy of the plugin's settings: its runs
    /// take the value everywhere again.
    pub fn drop_settings(&self, project: &str) {
        self.request(Request::Settings {
            project: Some(project.to_owned()),
            value: None,
        });
    }

    pub fn record(&self, run: &RunId, body: impl Serialize) {
        let body = serde_json::to_value(body).unwrap_or_default();
        self.request(Request::Record {
            run: run.clone(),
            body,
        });
    }

    pub fn steer(&self, run: &RunId, text: impl Into<String>) {
        self.request(Request::Steer {
            run: run.clone(),
            text: text.into(),
        });
    }

    pub fn send(&self, run: Option<&RunId>, text: impl Into<String>) {
        self.request(Request::Send {
            run: run.cloned(),
            text: text.into(),
        });
    }

    /// Starts a run in `project`'s first repository.
    pub fn start(&self, project: impl Into<String>, text: impl Into<String>) {
        self.request(Request::Start {
            project: project.into(),
            repo: None,
            text: text.into(),
        });
    }

    /// Starts a run in `project`'s repository named `repo`.
    pub fn start_in(
        &self,
        project: impl Into<String>,
        repo: impl Into<String>,
        text: impl Into<String>,
    ) {
        self.request(Request::Start {
            project: project.into(),
            repo: Some(repo.into()),
            text: text.into(),
        });
    }

    pub fn composer(&self, text: impl Into<String>) {
        self.request(Request::Composer(text.into()));
    }

    pub fn run_details(&self) {
        self.request(Request::RunDetails);
    }

    /// Opens the pane of the run in view ([`crate::points::PANE`]).
    pub fn open_pane(&self) {
        self.request(Request::OpenPane);
    }

    pub fn refresh(&self) {
        self.request(Request::Refresh);
    }

    /// Shows `text` over the composer for a moment.
    pub fn note(&self, text: impl Into<String>) {
        self.request(Request::Note(text.into()));
    }

    pub fn open_run(&self, run: &RunId) {
        self.request(Request::OpenRun(run.clone()));
    }

    /// Opens `url` in the person's browser: a sign-in.
    pub fn open_url(&self, url: impl Into<String>) {
        self.request(Request::OpenUrl(url.into()));
    }

    /// Shows `path` in the system's file manager: a folder the plugin
    /// keeps.
    pub fn reveal(&self, path: impl Into<std::path::PathBuf>) {
        self.request(Request::Reveal(path.into()));
    }

    /// Opens `path` with the system's application for it: a whole
    /// output kept on disk.
    pub fn open(&self, path: impl Into<std::path::PathBuf>) {
        self.request(Request::Open(path.into()));
    }

    /// Puts `text` on the clipboard.
    pub fn copy(&self, text: impl Into<String>) {
        self.request(Request::Copy(text.into()));
    }

    pub fn cancel(&self, run: &RunId) {
        self.request(Request::Cancel(run.clone()));
    }

    /// Ends the plugin's step of first-run setup, the one on screen.
    pub fn setup_done(&self) {
        self.request(Request::SetupDone);
    }
}

/// A settings pane's parameter: the project whose copy it shows, by id.
pub const SCOPE: &str = "scope";

/// A settings pane's parameter: the plugin's own entry it is of.
pub const ENTRY: &str = "entry";

/// An event sent to the active plugin page after applying a host update.
pub enum PageUpdate<'a> {
    DataChanged,
    ActionFinished {
        request: &'a str,
        error: Option<&'a str>,
    },
}

/// What a contribution, a page or a command reaches as it runs: the
/// plugin's values, the run, the page's parameters and UI state to read,
/// and a [`Handle`] for what an action, a command or a key asks. A view
/// only reads it, and gives back a tree (ADR 0045).
pub struct ViewCx<'a, P: UiPlugin> {
    pub plugin: &'a P,
    /// The plugin's state in the run drawn, when there is one.
    pub state: Option<&'a P::State>,
    pub data: &'a P::Data,
    pub settings: &'a P::Settings,
    /// The plugin's data for each project, by id: see
    /// [`Self::project`] and [`Self::projects`].
    projects: &'a BTreeMap<String, &'a crate::PluginValue>,
    /// The run drawn, when there is one.
    pub run: Option<&'a RunInfo>,
    /// A page's parameters; empty elsewhere.
    pub params: &'a BTreeMap<String, String>,
    /// Whether the window has the phone's layout.
    pub compact: bool,
    /// The window's width, in pixels: where a table no longer fits.
    pub width: f32,
    pub handle: Handle,
    runs: &'a dyn Fn() -> Vec<(RunInfo, crate::PluginValue)>,
    cards: &'a dyn Fn(&RunId) -> Vec<crate::CardInfo>,
    /// Every plugin's data, by plugin: see [`Self::data_of`].
    others: &'a BTreeMap<String, crate::PluginValue>,
    /// The plugin's UI state: see [`Self::ui_value`].
    ui_state: &'a BTreeMap<String, Value>,
    transient_ui: &'a BTreeMap<String, Value>,
}

/// No plugin's data, for a view made without it.
static NO_OTHERS: BTreeMap<String, crate::PluginValue> = BTreeMap::new();
/// No UI state, for a view made without it.
static NO_UI_STATE: BTreeMap<String, Value> = BTreeMap::new();

impl<'a, P: UiPlugin> ViewCx<'a, P> {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        plugin: &'a P,
        state: Option<&'a P::State>,
        data: &'a P::Data,
        settings: &'a P::Settings,
        projects: &'a BTreeMap<String, &'a crate::PluginValue>,
        run: Option<&'a RunInfo>,
        params: &'a BTreeMap<String, String>,
        compact: bool,
        width: f32,
        handle: Handle,
        runs: &'a dyn Fn() -> Vec<(RunInfo, crate::PluginValue)>,
        cards: &'a dyn Fn(&RunId) -> Vec<crate::CardInfo>,
    ) -> Self {
        Self {
            plugin,
            state,
            data,
            settings,
            projects,
            run,
            params,
            compact,
            width,
            handle,
            runs,
            cards,
            others: &NO_OTHERS,
            ui_state: &NO_UI_STATE,
            transient_ui: &NO_UI_STATE,
        }
    }

    /// The same view, reading the plugin's UI state from `ui_state`.
    pub fn with_ui_state(
        mut self,
        ui_state: &'a BTreeMap<String, Value>,
    ) -> Self {
        self.ui_state = ui_state;
        self
    }

    /// The same view, reading its window's page-scoped state.
    pub fn with_transient_ui(
        mut self,
        ui: &'a BTreeMap<String, Value>,
    ) -> Self {
        self.transient_ui = ui;
        self
    }

    /// A page-scoped value from this window.
    pub fn transient_ui_value(&self, key: &str) -> Option<&'a Value> {
        self.transient_ui.get(key)
    }

    /// `key` of the plugin's UI state, as every interface has it
    /// (ADR 0045); set it with [`Handle::set_ui`].
    pub fn ui_value(&self, key: &str) -> Option<&'a Value> {
        self.ui_state.get(key)
    }

    /// The plugin's whole UI state.
    pub fn ui_state(&self) -> &'a BTreeMap<String, Value> {
        self.ui_state
    }

    /// The same view, reading other plugins' data from `others`.
    pub fn with_others(
        mut self,
        others: &'a BTreeMap<String, crate::PluginValue>,
    ) -> Self {
        self.others = others;
        self
    }

    /// What the plugin `plugin` knows across projects, as JSON: one
    /// plugin reads another's data without depending on its crate, so
    /// it reads only what it needs and takes none as nothing there.
    pub fn data_of(&self, plugin: &str) -> Option<&'a serde_json::Value> {
        self.others.get(plugin).map(crate::PluginValue::json)
    }

    /// The scope a settings pane shows: a project's id, or none
    /// for everywhere.
    pub fn scope(&self) -> Option<&str> {
        self.params.get(SCOPE).map(String::as_str)
    }

    /// The entry a settings pane is of, for a plugin that lists its own
    /// (`PluginInfo::entries`).
    pub fn entry(&self) -> Option<&str> {
        self.params.get(ENTRY).map(String::as_str)
    }

    /// Saves `settings` in the scope the settings pane shows.
    pub fn save_settings(&self, settings: &P::Settings) {
        self.handle.save_settings_in(self.scope(), settings);
    }

    /// The tool calls of `run`, in order.
    pub fn cards(&self, run: &RunId) -> Vec<crate::CardInfo> {
        (self.cards)(run)
    }

    /// Every run the interface has, with the plugin's state in it.
    pub fn runs(&self) -> Vec<(RunInfo, P::State)> {
        (self.runs)()
            .into_iter()
            .map(|(run, state)| (run, state.get::<P::State>().clone()))
            .collect()
    }

    /// The plugin's data for the project with the id `id`.
    pub fn project(&self, id: &str) -> Option<&'a P::ProjectData> {
        self.projects
            .get(id)
            .map(|value| value.get::<P::ProjectData>())
    }

    /// The plugin's data for each project, by id.
    pub fn projects(
        &self,
    ) -> impl Iterator<Item = (&'a str, &'a P::ProjectData)> {
        self.projects
            .iter()
            .map(|(id, value)| (id.as_str(), value.get::<P::ProjectData>()))
    }

    /// The page's parameter `name`, or nothing.
    pub fn param(&self, name: &str) -> Option<&str> {
        self.params.get(name).map(String::as_str)
    }
}

//! Shared declarations and installed Luau packages. The registry owns
//! compilation. Readers consume the same typed catalog on each device.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::Seam;

/// The host plugin's name, shared by the registry and both clients.
pub const MANAGER: &str = "heiko-luau-plugins";

/// What a plugin may reach. The host refuses anything else.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Uses {
    /// Tools its tool handlers may call, by name.
    #[serde(default)]
    pub tools: Vec<String>,
    #[serde(default)]
    pub decide: bool,
    #[serde(default)]
    pub infer: bool,
    /// The hosts its HTTP requests may reach, by name: `ntfy.sh`.
    #[serde(default)]
    pub network: Vec<String>,
    /// The secrets those requests may name, kept for the plugin alone.
    #[serde(default)]
    pub secrets: Vec<String>,
    /// The model `infer` asks in hooks outside any run; `title` asks the
    /// run's own when it names none.
    #[serde(default)]
    pub model: Option<String>,
    /// A store of its own in each project (`ctx.store`).
    #[serde(default)]
    pub store: bool,
    /// A full-text BM25 search index of its own (`heiko.search`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub search: bool,
    /// The run's conversation, read whole (`ctx.transcript()`).
    #[serde(default)]
    pub transcript: bool,
    /// Its jobs wake chats (`ctx.chats.wake`), and reach its store in
    /// every project (ADR 0050, gap D).
    #[serde(default)]
    pub chats: bool,
    /// Reaches autonomous-agent runtime control (`cmd.agents.*`, ADR 0071).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub agents: bool,
    /// The folders its tools read, read-only (`ctx.files`, ADR 0050, gap
    /// G): [`WORKSPACE`] for the run's own, `~` or `~/x` under the home
    /// folder, [`PACKAGE`] or [`DATA`] and folders in them (gap K), or an
    /// absolute path.
    #[serde(default)]
    pub files: Vec<String>,
    /// The folders of [`Self::files`] it writes too (`{ "folder", write
    /// = true }`, ADR 0050, gap L): its own in heiko's folders, with no
    /// Allow; any other with an Allow of its own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub writes: Vec<String>,
}

/// What `uses.files` names the run's workspace by.
pub const WORKSPACE: &str = "workspace";

/// What `uses.files` names the plugin's own package by, wherever it is
/// installed (ADR 0050, gap K); `package/x` is a folder in it.
pub const PACKAGE: &str = "package";

/// What `uses.files` names heiko's data folder by; `data/x` is a folder in
/// it.
pub const DATA: &str = "data";

/// What `uses.files` names the person's skills folder by, as the host has
/// it (`~/.agents/skills`).
pub const SKILLS: &str = "skills";

/// What `uses.files` names heiko's own directory for the run's repository
/// by, beside its rules and archive (ADR 0050, gap L); `repository/x` is
/// a folder in it.
pub const REPOSITORY: &str = "repository";

/// Whether `folder` of `uses.files` is one of `plugin`'s own, or in one.
/// A folder through `.` or `..` is none: `data/p/..` is the whole data
/// folder.
pub fn is_own_folder(plugin: &str, folder: &str) -> bool {
    !plugin.is_empty()
        && !has_dot_segment(folder)
        && [format!("{DATA}/{plugin}"), format!("{REPOSITORY}/{plugin}")]
            .iter()
            .any(|own| {
                folder == own
                    || folder
                        .strip_prefix(own.as_str())
                        .is_some_and(|rest| rest.starts_with('/'))
            })
}

/// Whether `folder` of `uses.files` goes through `.` or `..`, which no
/// folder a plugin names may.
pub fn has_dot_segment(folder: &str) -> bool {
    folder
        .split(['/', '\\'])
        .any(|segment| matches!(segment, "." | ".."))
}

/// What a folder of `uses.files` is, in words for the Allow.
pub fn folder_words(folder: &str) -> String {
    let under = |root: &str| {
        folder
            .strip_prefix(root)
            .and_then(|rest| rest.strip_prefix('/'))
    };
    if folder == WORKSPACE {
        "reading the run's workspace".to_owned()
    } else if folder == PACKAGE || under(PACKAGE).is_some() {
        "reading its own package".to_owned()
    } else if folder == SKILLS {
        "reading your skills folder".to_owned()
    } else if folder == DATA {
        "reading heiko's data folder".to_owned()
    } else if let Some(rest) = under(DATA) {
        format!("reading `{rest}` in heiko's data folder")
    } else if folder == REPOSITORY {
        "reading heiko's folder for the repository".to_owned()
    } else if let Some(rest) = under(REPOSITORY) {
        format!("reading `{rest}` in heiko's folder for the repository")
    } else {
        format!("reading files in `{folder}`")
    }
}

impl Uses {
    /// What `self` reaches, in words, for package summaries. Writing its own
    /// folders is omitted (ADR 0050, gap L).
    pub fn describe(&self, plugin: &str) -> Vec<String> {
        let mut reaches: Vec<String> = self
            .tools
            .iter()
            .map(|tool| format!("the `{tool}` tool"))
            .collect();
        if self.decide {
            reaches.push("The decider".into());
        }
        if self.infer {
            reaches.push("`infer`".into());
        }
        if self.store {
            reaches.push("a store of its own".into());
        }
        if self.search {
            reaches.push("a full-text search index of its own".into());
        }
        if self.transcript {
            reaches.push("reading the run's conversation".into());
        }
        reaches.extend(self.files.iter().map(|folder| folder_words(folder)));
        reaches.extend(
            self.writes
                .iter()
                .filter(|folder| !is_own_folder(plugin, folder))
                .map(|folder| {
                    folder_words(folder).replacen("reading", "writing", 1)
                }),
        );
        if self.chats {
            reaches.push("waking chats".into());
        }
        if self.agents {
            reaches.push("reaching autonomous agents".into());
        }
        reaches.extend(
            self.network.iter().map(|host| format!("reaching `{host}`")),
        );
        reaches.extend(
            self.secrets
                .iter()
                .map(|secret| format!("the secret `{secret}`")),
        );
        reaches
    }
}

/// A tool a plugin adds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    /// The JSON Schema of its arguments.
    pub parameters: Value,
    /// It describes its calls as steps (ADR 0064).
    #[serde(default)]
    pub step: bool,
    /// The argument a call is about, which its line shows while it runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    /// What it does, which colors its name (ADR 0060).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<heiko_ui_data::theme::ToolKind>,
    /// The boolean setting it is offered while it is on: the model sees
    /// it only then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<String>,
    /// Only the model calls it, never a script: a call that waits for
    /// the person (`heiko.ask`) would end with the script.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub model_only: bool,
    /// Only scripts (`codemode`) and other tools call it, never the
    /// model directly.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub nested: bool,
}

impl ToolSpec {
    /// Whether a run on `settings` offers it.
    pub fn offered(&self, settings: &Value) -> bool {
        self.when
            .as_ref()
            .is_none_or(|key| settings[key.as_str()] == Value::Bool(true))
    }
}

/// Which hooks a plugin has.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize,
)]
pub struct Hooks {
    #[serde(default)]
    pub start: bool,
    #[serde(default)]
    pub before_tool: bool,
    #[serde(default)]
    pub before_request: bool,
    #[serde(default)]
    pub after_tool_result: bool,
    #[serde(default)]
    pub rewrite_context: bool,
    #[serde(default)]
    pub rewritten: bool,
    #[serde(default)]
    pub before_stop: bool,
    #[serde(default)]
    pub turn_end: bool,
    #[serde(default)]
    pub on_event: bool,
    /// `title`: a run's title, for `heiko.title`.
    #[serde(default)]
    pub title: bool,
    /// `notify`: where heiko's notices go, for `heiko.notify`.
    #[serde(default)]
    pub notify: bool,
    /// `pr_draft`: composes a pull request draft, for `heiko.pr-draft`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pr_draft: bool,
    /// `project_data`: what it keeps of a project, for its sidebar entry
    /// and pages there.
    #[serde(default)]
    pub project_data: bool,
    /// `recover`: what it lets go of for runs heiko found cut off as it
    /// started.
    #[serde(default)]
    pub recover: bool,
    /// Accept a peer request into this agent's local issue tracker.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub receive_work: bool,
    /// The local tracker records a durable assignment.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub run_started: bool,
    /// The local tracker receives a pull request update.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub run_published: bool,
    #[serde(default)]
    pub run_end: bool,
    #[serde(default)]
    pub view: bool,
    /// `settings.view`: a settings page of its own. It reaches nothing.
    #[serde(default)]
    pub settings_view: bool,
    /// `app`: what it keeps of the whole app, its tools' folders read
    /// (ADR 0050, gap K).
    #[serde(default)]
    pub app: bool,
    /// `page`: the page its `nav` opens, drawn of what `app` keeps.
    #[serde(default)]
    pub page: bool,
    /// `setup`: its step of first-run setup, drawn of what `app` keeps
    /// (ADR 0050, gap E); one of heiko's own only.
    #[serde(default)]
    pub setup: bool,
    /// `models`: its section of the Models screen, drawn of what `app`
    /// keeps.
    #[serde(default)]
    pub models: bool,
}

/// The run's events `on_event` may hear, as `events` names them.
pub const EVENTS: [&str; 12] = [
    "run_start",
    "run_end",
    "turn_start",
    "turn_end",
    "tool_start",
    "tool_end",
    "retry",
    "steered",
    "continued",
    "context_rewritten",
    "plugin_charged",
    "plugin_error",
];

/// The slots a Luau plugin may fill (ADR 0045), as `fills` names them.
pub const SLOTS: [&str; 4] = [
    crate::title::TITLE.name(),
    crate::notify::NOTIFY.name(),
    crate::forge::FORGE.name(),
    crate::pr_draft::PR_DRAFT.name(),
];

/// One of its slash commands: run on the run it is typed in, as its
/// action `/name`, with the text after it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandSpec {
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// What follows the name, as the composer's menu shows it.
    #[serde(default)]
    pub args: String,
    /// One of the interface's icons, by name; empty for the plugin mark.
    #[serde(default)]
    pub icon: String,
    /// What the composer's popover shows while it is written.
    #[serde(default)]
    pub popover: Option<CommandPopover>,
}

/// A command's popover: its pieces with a decider key saved and without.
/// Their inputs' drafts reach the command's `run` as `ctx.drafts`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandPopover {
    pub decide: Value,
    pub no_decide: Value,
}

/// Its entry under each project in the sidebar, which opens one of
/// its pages for that project.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectNav {
    pub label: String,
    /// The page it opens, one of `pages`.
    pub page: String,
    #[serde(default)]
    pub icon: String,
}

/// What each Luau plugin's `project_data` gave of one project, by plugin:
/// what its sidebar entry and pages there read.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ProjectValues(pub BTreeMap<String, Value>);

/// Validated single-component job identifier (ASCII alphanumerics, `-`, `_`,
/// `1..=64` bytes, no path separators or dots).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct JobName(String);

impl JobName {
    pub fn is_valid(name: &str) -> bool {
        (1..=64).contains(&name.len())
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    }

    pub fn new(name: impl Into<String>) -> Result<Self, String> {
        let name = name.into();
        if Self::is_valid(&name) {
            Ok(Self(name))
        } else {
            Err(format!(
                "job `{name}` must name a job with letters, digits, `-` or `_`"
            ))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for JobName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for JobName {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl std::ops::Deref for JobName {
    type Target = str;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl PartialEq<str> for JobName {
    fn eq(&self, other: &str) -> bool {
        self.0 == other
    }
}

impl PartialEq<&str> for JobName {
    fn eq(&self, other: &&str) -> bool {
        self.0 == *other
    }
}

impl<'de> Deserialize<'de> for JobName {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Self, D::Error> {
        let name = String::deserialize(deserializer)?;
        Self::new(name).map_err(serde::de::Error::custom)
    }
}

/// Validated job cadence in seconds (`>= 1`).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct JobInterval(std::num::NonZeroU64);

impl JobInterval {
    pub const MIN: u64 = SHORTEST_EVERY;

    pub fn new(seconds: u64) -> Result<Self, String> {
        std::num::NonZeroU64::new(seconds).map(Self).ok_or_else(|| {
            format!(
                "job runs `every` {seconds} seconds; the shortest is {}",
                Self::MIN
            )
        })
    }

    pub const fn get(self) -> u64 {
        self.0.get()
    }
}

/// Validated per-plugin `before_stop` continuation limit (`1..=20`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(transparent)]
pub struct ContinuationLimit(u8);

impl ContinuationLimit {
    pub const MIN: u8 = 1;
    pub const MAX: u8 = 20;

    pub fn new(value: u8) -> Result<Self, String> {
        if (Self::MIN..=Self::MAX).contains(&value) {
            Ok(Self(value))
        } else {
            Err(format!(
                "`continues` is a whole number from {} to {}",
                Self::MIN,
                Self::MAX
            ))
        }
    }

    pub const fn get(self) -> u8 {
        self.0
    }
}

impl<'de> Deserialize<'de> for ContinuationLimit {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Self, D::Error> {
        let value = u8::deserialize(deserializer)?;
        Self::new(value).map_err(serde::de::Error::custom)
    }
}

/// One of its jobs: work it does by itself, every `every` seconds, while
/// heiko runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobSpec {
    pub name: JobName,
    pub every: JobInterval,
    /// What it does, as the jobs it shows say.
    #[serde(default)]
    pub label: String,
}

/// The shortest a job may wait between runs, in seconds: a tick, for
/// what comes due by the second.
pub const SHORTEST_EVERY: u64 = 1;

/// A job that waits less than this between runs is a tick: it runs
/// outside the person's jobs, and keeps when it ran in memory alone.
pub const TICK_UNDER: u64 = 60;

/// Its entry in the sidebar, which opens its page: the page `page` of
/// the app, of `pages`, when it names one (ADR 0050, gap L).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Nav {
    pub label: String,
    /// One of the interface's icons, by its file's name; a plug when it
    /// names none it knows.
    #[serde(default)]
    pub icon: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<String>,
}

/// What a plugin that fills `heiko.forge` says of the forge: its name, its
/// clones' directory, the host repositories clone from, the secret that
/// signs in, and which of `FORGE_HOOKS` it has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForgeFill {
    pub name: String,
    pub id: crate::forge::ForgeId,
    pub host: String,
    pub token: String,
    #[serde(default)]
    pub hooks: Vec<String>,
}

/// Which sessions load the plugin's hooks and tools. The host resolves
/// the owner before Luau receives the run description.
#[derive(
    Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Audience {
    #[default]
    All,
    Interactive,
    Agent,
}

impl Audience {
    pub fn includes(self, agent: bool) -> bool {
        match self {
            Self::All => true,
            Self::Interactive => !agent,
            Self::Agent => agent,
        }
    }

    fn is_all(&self) -> bool {
        matches!(self, Self::All)
    }
}

/// What a plugin declares, read without running its hooks.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Declaration {
    /// From its `heiko.toml`, as the description is (ADR 0051).
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub uses: Uses,
    /// `{ schema, default }`, when it has settings.
    #[serde(default)]
    pub settings: Option<Value>,
    #[serde(default)]
    pub tools: Vec<ToolSpec>,
    #[serde(default)]
    pub hooks: Hooks,
    #[serde(default)]
    pub actions: Vec<String>,
    /// The run's events `on_event` hears, of [`EVENTS`].
    #[serde(default)]
    pub events: Vec<String>,
    #[serde(default, skip_serializing_if = "Audience::is_all")]
    pub audience: Audience,
    /// The slots it fills, of [`SLOTS`].
    #[serde(default)]
    pub fills: Vec<String>,
    /// What it fills `heiko.forge` with.
    #[serde(default)]
    pub forge: Option<ForgeFill>,
    /// Its entry in the sidebar.
    #[serde(default)]
    pub nav: Option<Nav>,
    /// Its slash commands.
    #[serde(default)]
    pub commands: Vec<CommandSpec>,
    /// Its jobs.
    #[serde(default)]
    pub jobs: Vec<JobSpec>,
    /// Its pages of a project, by name (`pages`).
    #[serde(default)]
    pub pages: Vec<String>,
    /// Its entry under each project in the sidebar.
    #[serde(default)]
    pub project_nav: Option<ProjectNav>,
    /// What the effort picker's Auto says, with a decider key saved and
    /// without (`picker_auto`).
    #[serde(default)]
    pub picker_auto: Option<PickerAuto>,
    /// Times its `before_stop` may keep a run going (`continues`), when
    /// it says.
    #[serde(default)]
    pub continues: Option<ContinuationLimit>,
    /// Its `commands` are `{ list, run }`: listed from what `app` keeps,
    /// each run as the action `/name` (ADR 0050, gap K).
    #[serde(default)]
    pub listed_commands: bool,
    /// Its entry in each project's menu, opening one of its pages of
    /// that project (`project_menu`, ADR 0050, gap L).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_menu: Option<ProjectNav>,
    /// The inputs its pages and its run's forms read as typed
    /// (`drafts`): each page is drawn again as what one holds changes,
    /// and an action from its run's views gets them as `args.drafts`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub drafts: Vec<String>,
    /// Optional semantic accent token for the plugin's name and notes
    /// (declared in `heiko.toml` or `heiko.plugin`, ADR 0068).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accent: Option<heiko_ui_data::theme::Accent>,
}

/// The words under the effort picker's Auto, as a plugin that picks the
/// effort says them.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PickerAuto {
    /// With a decider key saved.
    pub decide: String,
    /// Without one.
    pub no_decide: String,
}

impl Declaration {
    /// The seams its tools and hooks step in at, as the Plugins screen
    /// lists them.
    pub fn seams(&self) -> Vec<Seam> {
        let hooks = &self.hooks;
        [
            (!self.tools.is_empty(), Seam::Tools),
            (hooks.start, Seam::Start),
            (hooks.before_tool, Seam::BeforeTool),
            (hooks.before_request, Seam::BeforeRequest),
            (hooks.after_tool_result, Seam::AfterTool),
            (hooks.rewrite_context, Seam::Rewrite),
            (hooks.rewrite_context, Seam::StartIdle),
            (hooks.rewritten, Seam::Rewritten),
            (hooks.before_stop, Seam::BeforeStop),
            (hooks.turn_end || hooks.on_event, Seam::OnEvent),
            (hooks.run_end, Seam::Finish),
        ]
        .into_iter()
        .filter_map(|(has, seam)| has.then_some(seam))
        .collect()
    }

    /// A plugin named `name` that declares nothing: what one never
    /// allowed before may reach.
    pub fn named(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            ..Self::default()
        }
    }

    /// Its settings' defaults, or an empty object.
    pub fn default_settings(&self) -> Value {
        self.settings
            .as_ref()
            .and_then(|settings| settings.get("default"))
            .cloned()
            .unwrap_or_else(|| Value::Object(Default::default()))
    }
}

pub use crate::luau::{TestKind, TestResult};

/// Where a plugin of the plugins repository stands (ADR 0027).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Standing {
    /// Its version at trunk is the one runs get.
    Active,
    /// Its tests fail at trunk: the version before stays active.
    Failing,
    /// It does not load at trunk: the version before stays active.
    Broken { error: String },
    /// Explicitly disabled by the person: neither shipped nor overridden
    /// versions run until re-enabled.
    Disabled,
}

/// Where an active plugin came from (shipped built-in vs user-installed).
#[derive(Debug, Clone, PartialEq)]
pub enum PluginOrigin {
    /// One of the Luau plugins heiko ships (running as shipped or overridden
    /// by a fork in the plugins repository, ADR 0066). Only built-in plugins
    /// may contribute first-run setup steps.
    BuiltIn {
        setup: Option<Value>,
        overridden: bool,
    },
    /// A user-authored plugin in the plugins repository.
    User,
}

/// Lifecycle state of a plugin entry in [`Overview`].
#[derive(Debug, Clone, PartialEq)]
pub enum EntryState {
    /// Its version at trunk is active and supplies declarations, app views,
    /// and (for built-ins) setup steps.
    Active {
        declaration: Box<Declaration>,
        app: Option<Box<AppView>>,
        origin: PluginOrigin,
    },
    /// Explicitly disabled by the person: neither shipped nor overridden
    /// versions run until re-enabled.
    Disabled {
        built_in: bool,
        overrides_built_in: bool,
    },
    /// Its tests fail at trunk: the version before stays active if
    /// `keeps_earlier` is true.
    Failing {
        declaration: Box<Declaration>,
        keeps_earlier: bool,
        built_in: bool,
        overrides_built_in: bool,
    },
    /// It does not load at trunk: the version before stays active if
    /// `keeps_earlier` is true.
    Broken {
        error: String,
        keeps_earlier: bool,
        built_in: bool,
        overrides_built_in: bool,
    },
}

/// A plugin of the plugins repository, as the Plugins screen shows it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(from = "WireEntry", into = "WireEntry")]
pub struct Entry {
    /// Its folder.
    pub name: String,
    pub description: String,
    /// The version declared in its manifest.
    pub version: String,
    pub state: EntryState,
    pub tests: Vec<TestResult>,
}

impl Entry {
    /// A package can be enabled while its current build is failing.
    pub fn enabled(&self) -> bool {
        !matches!(self.state, EntryState::Disabled { .. })
    }

    /// Summary standing for wire encoding and test assertions.
    pub fn standing(&self) -> Standing {
        match &self.state {
            EntryState::Active { .. } => Standing::Active,
            EntryState::Disabled { .. } => Standing::Disabled,
            EntryState::Failing { .. } => Standing::Failing,
            EntryState::Broken { error, .. } => Standing::Broken {
                error: error.clone(),
            },
        }
    }

    /// Declaration at trunk, when the plugin loaded.
    pub fn declaration(&self) -> Option<&Declaration> {
        match &self.state {
            EntryState::Active { declaration, .. }
            | EntryState::Failing { declaration, .. } => Some(declaration),
            EntryState::Disabled { .. } | EntryState::Broken { .. } => None,
        }
    }

    /// App view, when active and holding one.
    pub fn app(&self) -> Option<&AppView> {
        match &self.state {
            EntryState::Active { app, .. } => app.as_deref(),
            _ => None,
        }
    }

    /// Whether this entry is one of the shipped built-in plugins.
    pub fn is_built_in(&self) -> bool {
        match &self.state {
            EntryState::Active { origin, .. } => {
                matches!(origin, PluginOrigin::BuiltIn { .. })
            }
            EntryState::Disabled { built_in, .. }
            | EntryState::Failing { built_in, .. }
            | EntryState::Broken { built_in, .. } => *built_in,
        }
    }

    /// Whether a package in the plugins repository overrides this shipped
    /// built-in (ADR 0066).
    pub fn overrides_built_in(&self) -> bool {
        match &self.state {
            EntryState::Active { origin, .. } => matches!(
                origin,
                PluginOrigin::BuiltIn {
                    overridden: true,
                    ..
                }
            ),
            EntryState::Disabled {
                overrides_built_in, ..
            }
            | EntryState::Failing {
                overrides_built_in, ..
            }
            | EntryState::Broken {
                overrides_built_in, ..
            } => *overrides_built_in,
        }
    }

    /// Whether an earlier version stays active while this trunk version is not.
    pub fn keeps_earlier(&self) -> bool {
        match &self.state {
            EntryState::Failing { keeps_earlier, .. }
            | EntryState::Broken { keeps_earlier, .. } => *keeps_earlier,
            EntryState::Active { .. } | EntryState::Disabled { .. } => false,
        }
    }

    /// Transitions this entry to [`EntryState::Disabled`], preserving its
    /// built-in / override provenance and clearing any active runtime state.
    pub fn disable(&mut self) {
        let built_in = self.is_built_in();
        let overrides_built_in = self.overrides_built_in();
        self.state = EntryState::Disabled {
            built_in,
            overrides_built_in,
        };
    }
}

#[derive(Serialize, Deserialize)]
struct WireAppView {
    value: Value,
    #[serde(default)]
    commands: Vec<CommandSpec>,
    #[serde(default)]
    page: Option<Value>,
    #[serde(default)]
    setup: Option<Value>,
    #[serde(default)]
    models: Option<Value>,
    #[serde(default)]
    roots: Vec<String>,
    #[serde(default)]
    error: Option<String>,
}

impl WireAppView {
    fn from_parts(view: AppView, setup: Option<Value>) -> Self {
        Self {
            value: view.value,
            commands: view.commands,
            page: view.page,
            setup,
            models: view.models,
            roots: view.roots,
            error: view.error,
        }
    }

    fn into_parts(self) -> (AppView, Option<Value>) {
        (
            AppView {
                value: self.value,
                commands: self.commands,
                page: self.page,
                models: self.models,
                roots: self.roots,
                error: self.error,
            },
            self.setup,
        )
    }
}

#[derive(Serialize, Deserialize)]
struct WireEntry {
    name: String,
    description: String,
    #[serde(default)]
    version: String,
    standing: Standing,
    declaration: Option<Declaration>,
    tests: Vec<TestResult>,
    keeps_earlier: bool,
    #[serde(default)]
    built_in: bool,
    #[serde(default)]
    overrides_built_in: bool,
    #[serde(default)]
    app: Option<WireAppView>,
}

impl From<Entry> for WireEntry {
    fn from(entry: Entry) -> Self {
        let standing = entry.standing();
        let keeps_earlier = entry.keeps_earlier();
        let built_in = entry.is_built_in();
        let overrides_built_in = entry.overrides_built_in();
        let (declaration, app) = match entry.state {
            EntryState::Active {
                declaration,
                app,
                origin,
            } => {
                let setup = match origin {
                    PluginOrigin::BuiltIn { setup, .. } => setup,
                    PluginOrigin::User => None,
                };
                let wire_app = match (app, setup) {
                    (Some(view), setup) => {
                        Some(WireAppView::from_parts(*view, setup))
                    }
                    (None, Some(setup)) => Some(WireAppView::from_parts(
                        AppView::default(),
                        Some(setup),
                    )),
                    (None, None) => None,
                };
                (Some(*declaration), wire_app)
            }
            EntryState::Failing { declaration, .. } => {
                (Some(*declaration), None)
            }
            EntryState::Disabled { .. } | EntryState::Broken { .. } => {
                (None, None)
            }
        };
        Self {
            name: entry.name,
            description: entry.description,
            version: entry.version,
            standing,
            declaration,
            tests: entry.tests,
            keeps_earlier,
            built_in,
            overrides_built_in,
            app,
        }
    }
}

impl From<WireEntry> for Entry {
    fn from(wire: WireEntry) -> Self {
        let state = match wire.standing {
            Standing::Active => {
                let declaration = wire
                    .declaration
                    .unwrap_or_else(|| Declaration::named(&wire.name));
                let (app, setup) = match wire.app {
                    Some(app) => {
                        let (view, setup) = app.into_parts();
                        (Some(Box::new(view)), setup)
                    }
                    None => (None, None),
                };
                let origin = if wire.built_in {
                    PluginOrigin::BuiltIn {
                        setup,
                        overridden: wire.overrides_built_in,
                    }
                } else {
                    PluginOrigin::User
                };
                EntryState::Active {
                    declaration: Box::new(declaration),
                    app,
                    origin,
                }
            }
            Standing::Disabled => EntryState::Disabled {
                built_in: wire.built_in,
                overrides_built_in: wire.overrides_built_in,
            },
            Standing::Failing => EntryState::Failing {
                declaration: Box::new(
                    wire.declaration
                        .unwrap_or_else(|| Declaration::named(&wire.name)),
                ),
                keeps_earlier: wire.keeps_earlier,
                built_in: wire.built_in,
                overrides_built_in: wire.overrides_built_in,
            },
            Standing::Broken { error } => EntryState::Broken {
                error,
                keeps_earlier: wire.keeps_earlier,
                built_in: wire.built_in,
                overrides_built_in: wire.overrides_built_in,
            },
        };
        Self {
            name: wire.name,
            description: wire.description,
            version: wire.version,
            state,
            tests: wire.tests,
        }
    }
}

/// What a plugin's `app` keeps, and what it draws and lists of it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AppView {
    /// What `app` gave; its `nav` gives the sidebar entry's `detail`,
    /// and its `inbox` its items in every project's inbox.
    pub value: Value,
    /// What `commands.list` gave of it.
    #[serde(default)]
    pub commands: Vec<CommandSpec>,
    /// What `page` drew of it: the page `nav` opens.
    #[serde(default)]
    pub page: Option<Value>,
    /// What `models` drew: its section of the Models screen.
    #[serde(default)]
    pub models: Option<Value>,
    /// The folders `uses.files` names, where they are: what
    /// `heiko.interface("reveal")` may show.
    #[serde(default)]
    pub roots: Vec<String>,
    /// Why `app` failed, when it did.
    #[serde(default)]
    pub error: Option<String>,
}

/// The plugins repository as the host last read it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Overview {
    /// Trunk's commit, once read.
    pub commit: Option<String>,
    pub plugins: Vec<Entry>,
    /// Why the repository could not be read, if it could not.
    pub error: Option<String>,
    /// The editable plugin source, when available.
    #[serde(default)]
    pub source: Option<crate::RepoId>,
    /// The host's active Luau title policies, independently of plugin enablement.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title_policy: Option<crate::title::TitlePolicy>,
}

impl Overview {
    /// Takes one read of trunk's commit: whether trunk moved, so its
    /// plugins are to be loaded again. A read that worked clears what the
    /// last one that failed said; one that failed says why until one
    /// works.
    pub fn trunk_read(&mut self, read: Result<&str, String>) -> bool {
        match read {
            Ok(trunk) if self.commit.as_deref() == Some(trunk) => {
                self.error = None;
                false
            }
            Ok(_) => true,
            Err(error) => {
                self.error = Some(error);
                false
            }
        }
    }
}

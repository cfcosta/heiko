//! heiko-luau-plugins: plugins written in Luau, run in codemode's sandbox,
//! as one heiko plugin
//! ([ADR 0027](../../../docs/decisions/0027-luau-plugins.md)). This is
//! its interface half: what every interface shows of a plugin. Loading
//! plugins and running their hooks is `heiko-luau-plugins-host`'s
//! (ADR 0030).
//!
//! A Luau plugin is a package (ADR 0051): `heiko.toml`, `src/plugin.luau`,
//! which returns `heiko.plugin { ... }`, modules beside it, tests under
//! `tests/` and
//! a README. The host reads what it declares ([`Declaration`]) and runs
//! each of its hooks in a fresh codemode VM.
//!
//! - [`Declaration`], [`Uses`], [`ToolSpec`], [`Hooks`]: what a plugin
//!   says it is, as every interface shows it.

pub mod names;
pub mod packages;
pub mod pane;
pub mod repository;
pub mod settings;
pub mod ui;

use std::collections::BTreeMap;

use heiko_ui_plugin::Seam;
use serde::{Deserialize, Serialize};
use serde_json::Value;
pub use ui::LuauPluginsUi;

/// The host plugin's name, for both its halves.
pub const NAME: &str = "heiko-luau-plugins";

/// The name the host lists the plugins repository by.
pub const REPO: &str = "heiko-plugins";

/// The kind of heiko's own repository the plugins repository is
/// (`RepoKind::kind`).
pub const KIND: &str = "plugins";

/// The skill heiko ships for writing plugins.
pub const SKILL: &str = "heiko-plugins";

/// The `heiko` module every plugin requires: the declaration, the
/// answers hooks give, the view pieces.
pub const HEIKO_MODULE: &str = include_str!("heiko.luau");

/// The dependency-free SDK helpers shared with the client VM.
pub const HEIKO_PURE_MODULE: &str = {
    const ROLE: &str = "\nreturn install_pure\n";
    const SOURCE: [u8; heiko_ui_client::luau_sdk::PURE.len() + ROLE.len()] =
        heiko_ui_client::luau_sdk::with_prelude(ROLE);
    match std::str::from_utf8(&SOURCE) {
        Ok(source) => source,
        Err(_) => panic!("the host SDK is UTF-8"),
    }
};
/// Commands, awaiting them, and a plugin's actor (ADR 0056), which
/// `heiko` installs into itself.
pub const HEIKO_ACTOR_MODULE: &str = include_str!("heiko_actor.luau");

/// The package whose files are the standard part of `heiko`
/// (`heiko.text`, `heiko.count`, `heiko.values`, `heiko.store`, `heiko.files`,
/// `heiko.http`, `heiko.decide`, `heiko.infer`, `heiko.now`, `heiko.now_ms`,
/// `heiko.time`, `heiko.compaction`, `heiko.tests`; ADR 0058), in heiko's
/// packages folder.
pub const STD: &str = "heiko-std";
/// Its parts: `src/<part>.luau` there, installed into `heiko` as the
/// module `heiko_<part>`. No plugin may name a file of its own so.
pub const STD_PARTS: [&str; 12] = [
    "text",
    "count",
    "values",
    "store",
    "search",
    "files",
    "http",
    "decide",
    "infer",
    "clock",
    "compaction",
    "tests",
];

/// The `heiko_test` module the tests run with: `heiko.test`, apart from
/// `heiko`, which every hook loads.
pub const HEIKO_TEST_MODULE: &str = include_str!("heiko_test.luau");

/// Isolated UI fixtures used by the screen test harness.
pub const HEIKO_CLIENT_TEST_MODULE: &str =
    include_str!("heiko_client_test.luau");

/// Property-testing, state-machine, and concurrent hook helpers required by
/// `heiko_test` (`heiko_test_hegel`).
pub const HEIKO_TEST_HEGEL_MODULE: &str = include_str!("heiko_test_hegel.luau");

/// Luau type declarations (`heiko.d.luau`) for editor LSPs (`luau-lsp`) and
/// plugin authors, printed or written by `heiko-plugin types`.
pub const HEIKO_TYPES: &str = include_str!("heiko.d.luau");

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
    /// `agent_policy`: autonomous agent scheduling, coalescing, daily cap,
    /// batching, and hop rules, for `heiko.agent-policy`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub agent_policy: bool,
    /// `project_data`: what it keeps of a project, for its sidebar entry
    /// and pages there.
    #[serde(default)]
    pub project_data: bool,
    /// `recover`: what it lets go of for runs heiko found cut off as it
    /// started.
    #[serde(default)]
    pub recover: bool,
    /// `run_started`: the issue it gives a run of a project that started
    /// (ADR 0075), on its store there.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub run_started: bool,
    /// `run_landed`: what it does as a run of a project lands.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub run_landed: bool,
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
pub const SLOTS: [&str; 6] = [
    heiko_ui_plugin::title::TITLE.name(),
    heiko_ui_plugin::notify::NOTIFY.name(),
    heiko_ui_plugin::forge::FORGE.name(),
    heiko_ui_plugin::pr_draft::PR_DRAFT.name(),
    heiko_ui_plugin::agent_policy::AGENT_POLICY.name(),
    heiko_ui_plugin::sub_agent_policy::SUB_AGENT_POLICY.name(),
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
/// signs in, and which of [`FORGE_HOOKS`] it has.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForgeFill {
    pub name: String,
    pub id: String,
    pub host: String,
    pub token: String,
    #[serde(default)]
    pub hooks: Vec<String>,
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
    /// If non-empty, only activate in runs whose repository kind matches
    /// (e.g. `["agent"]`, ADR 0071).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub repo_kinds: Vec<String>,
    /// The slots it fills, of [`SLOTS`].
    #[serde(default)]
    pub fills: Vec<String>,
    /// What it fills `heiko.sub-agent-policy` with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sub_agent_policy:
        Option<heiko_ui_plugin::sub_agent_policy::SubAgentConfig>,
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
    /// The keys it binds, using key specs (e.g. `ctrl-2`, `alt-g`),
    /// each to one of its pages of the project the person is in
    /// (`keys`, ADR 0068).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub keys: BTreeMap<String, String>,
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

pub use heiko_ui_plugin::luau::{TestKind, TestResult};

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
#[derive(Debug, Clone, PartialEq)]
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

impl Serialize for Entry {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let (
            standing,
            declaration,
            keeps_earlier,
            built_in,
            overrides_built_in,
            app,
        ) = match &self.state {
            EntryState::Active {
                declaration,
                app,
                origin,
            } => {
                let (built_in, overrides_built_in, setup) = match origin {
                    PluginOrigin::BuiltIn { setup, overridden } => {
                        (true, *overridden, setup.clone())
                    }
                    PluginOrigin::User => (false, false, None),
                };
                let wire_app = match (app, setup) {
                    (Some(app), setup) => Some(WireAppView {
                        value: app.value.clone(),
                        commands: app.commands.clone(),
                        page: app.page.clone(),
                        setup,
                        models: app.models.clone(),
                        roots: app.roots.clone(),
                        error: app.error.clone(),
                    }),
                    (None, Some(setup)) => Some(WireAppView {
                        value: Value::Null,
                        commands: Vec::new(),
                        page: None,
                        setup: Some(setup),
                        models: None,
                        roots: Vec::new(),
                        error: None,
                    }),
                    (None, None) => None,
                };
                (
                    Standing::Active,
                    Some((**declaration).clone()),
                    false,
                    built_in,
                    overrides_built_in,
                    wire_app,
                )
            }
            EntryState::Disabled {
                built_in,
                overrides_built_in,
            } => (
                Standing::Disabled,
                None,
                false,
                *built_in,
                *overrides_built_in,
                None,
            ),
            EntryState::Failing {
                declaration,
                keeps_earlier,
                built_in,
                overrides_built_in,
            } => (
                Standing::Failing,
                Some((**declaration).clone()),
                *keeps_earlier,
                *built_in,
                *overrides_built_in,
                None,
            ),
            EntryState::Broken {
                error,
                keeps_earlier,
                built_in,
                overrides_built_in,
            } => (
                Standing::Broken {
                    error: error.clone(),
                },
                None,
                *keeps_earlier,
                *built_in,
                *overrides_built_in,
                None,
            ),
        };
        WireEntry {
            name: self.name.clone(),
            description: self.description.clone(),
            version: self.version.clone(),
            standing,
            declaration,
            tests: self.tests.clone(),
            keeps_earlier,
            built_in,
            overrides_built_in,
            app,
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Entry {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Self, D::Error> {
        let wire = WireEntry::deserialize(deserializer)?;
        let state = match wire.standing {
            Standing::Active => {
                let declaration = wire
                    .declaration
                    .unwrap_or_else(|| Declaration::named(&wire.name));
                let (app, setup) = match wire.app {
                    Some(app) => (
                        Some(AppView {
                            value: app.value,
                            commands: app.commands,
                            page: app.page,
                            models: app.models,
                            roots: app.roots,
                            error: app.error,
                        }),
                        app.setup,
                    ),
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
                    app: app.map(Box::new),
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
        Ok(Self {
            name: wire.name,
            description: wire.description,
            version: wire.version,
            state,
            tests: wire.tests,
        })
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
    /// The projects the host lists, as a page names them: a project's
    /// name is not in its id.
    #[serde(default)]
    pub projects: Vec<ProjectName>,
    /// The project the plugins repository is, once the host lists it:
    /// its id is given, never made from its name.
    #[serde(default)]
    pub own_project: Option<String>,
    /// The host's active Luau title policies, independently of plugin enablement.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title_policy: Option<heiko_ui_plugin::title::TitlePolicy>,
}

/// A project the host lists: its id, and what the switcher calls it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectName {
    pub id: String,
    pub name: String,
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

/// What the plugins page asks the host.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "act", rename_all = "snake_case")]
pub enum Act {
    /// Enables or disables `plugin` (built-in or user plugin, ADR 0066).
    SetEnabled { plugin: String, enabled: bool },
    /// Changes the host's preference among already approved title policies.
    SetTitlePolicy {
        choice: heiko_ui_plugin::title::TitlePolicyChoice,
    },
    /// Copies the shipped built-in `plugin` into the plugins repository so the
    /// person can customize and override it (ADR 0066).
    ForkBuiltIn { plugin: String },
    /// Removes a forked override of built-in `plugin` from the plugins
    /// repository, restoring the shipped built-in (ADR 0066).
    RevertBuiltIn { plugin: String },
    /// Draws `plugin`'s settings page (`settings.view`) of `settings`,
    /// its inputs' ids starting with `fields`; the answer is a fetched
    /// tree ([`pane::settings_view`]).
    SettingsView {
        plugin: String,
        settings: Value,
        fields: String,
    },
    /// Keeps `value` as `plugin`'s secret `name`, which only its HTTP
    /// requests reach.
    SetSecret {
        plugin: String,
        name: String,
        value: String,
    },
    /// Draws `plugin`'s page `page` of `params`: of the project whose
    /// id `project` is among them, or of the app without one (ADR 0050,
    /// gap L);
    /// the answer is a fetched tree.
    Page {
        plugin: String,
        page: String,
        params: BTreeMap<String, String>,
        /// Whether a decider key is saved, as the interface sees it.
        #[serde(default)]
        decide: bool,
        /// What the inputs its `drafts` names hold, by id.
        #[serde(default)]
        drafts: BTreeMap<String, String>,
    },
    /// Draws `plugin`'s step of first-run setup with the repositories
    /// `picked` so far, `{ name, folder, remote }` each (ADR 0050, gap
    /// L); the answer is a fetched tree, the step's body.
    Setup { plugin: String, picked: Vec<Value> },
    /// Carries out `plugin`'s `actions[action]` with `args` from one of
    /// its pages of the project with the id `project`: no run's state,
    /// its store there.
    ProjectAction {
        plugin: String,
        project: String,
        action: String,
        args: Value,
    },
    /// Carries out `plugin`'s `actions[action]` with `args` from its page
    /// of the app (ADR 0050, gap K): no run, no repository.
    AppAction {
        plugin: String,
        action: String,
        args: Value,
    },
    /// The bytes of `plugin`'s blob `blob` in the project with the id
    /// `project`, for a `ui.image` the interface draws: `{ data }` in
    /// base64, or `{ error }`.
    Blob {
        plugin: String,
        project: String,
        blob: Value,
    },
    /// The person's answer to what the call `call` of `run` asked them
    /// to allow (`heiko.allow`): from whichever device answers first.
    Answer {
        run: String,
        call: String,
        allowed: bool,
        #[serde(default)]
        reason: String,
    },
    /// Carries out `plugin`'s `actions[action]` with `args`, on the state
    /// it has in `run`, under the person's `settings` for it; the answer
    /// is an [`ActionDone`], which the interface records with the run.
    Action {
        plugin: String,
        action: String,
        args: Value,
        run: String,
        /// The project the run belongs to, by id, for the plugin's
        /// store.
        #[serde(default)]
        project: Option<String>,
        /// The repositories the run works in, by id, its home first.
        #[serde(default)]
        repos: Vec<String>,
        state: Value,
        settings: Option<Value>,
        /// Whether the run is going on, as the interface sees it.
        #[serde(default)]
        live: bool,
        /// Whether a decider key is saved, as the interface sees it.
        #[serde(default)]
        decide: bool,
    },
}

/// What a plugin's action left, for the interface to record with the
/// run it was carried out on: the state, the view drawn from it, the
/// lines it logged, and why it failed, if it did.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActionDone {
    pub plugin: String,
    pub run: String,
    /// The model it left (ADR 0056): on a run not going on, the model the
    /// host's mailbox of it has, which every action of it went through.
    pub state: Value,
    /// Whether the interface records that model. An action on a run going
    /// on records nothing here: the run's mailbox kept what it did.
    #[serde(default)]
    pub changed: bool,
    pub view: Option<Value>,
    pub logs: Vec<String>,
    pub error: Option<(String, String)>,
    /// What the interface does once it is done (`heiko.interface`):
    /// `{ action, args }`, one of heiko's button actions.
    #[serde(default)]
    pub interface: Option<Value>,
}

impl ActionDone {
    /// The records to store with the run, in order.
    pub fn records(&self) -> Vec<Record> {
        let plugin = || self.plugin.clone();
        let mut records = Vec::new();
        if self.changed {
            records.push(Record::State {
                plugin: plugin(),
                state: self.state.clone(),
            });
            if let Some(view) = &self.view {
                records.push(Record::View {
                    plugin: plugin(),
                    view: view.clone(),
                });
            }
        }
        if !self.logs.is_empty() {
            records.push(Record::Log {
                plugin: plugin(),
                lines: self.logs.clone(),
            });
        }
        if let Some((hook, error)) = &self.error {
            records.push(Record::Error {
                plugin: plugin(),
                hook: hook.clone(),
                error: error.clone(),
            });
        }
        records
    }
}

/// The host of an `https://` URL, rejecting userinfo (`@`), backslashes, and
/// empty or malformed hosts.
pub fn https_host(url: &str) -> Option<&str> {
    let rest = url.strip_prefix("https://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.is_empty()
        || authority.contains('@')
        || authority.contains('\\')
        || authority.bytes().any(|b| b.is_ascii_control() || b == b' ')
    {
        return None;
    }
    let host = if let Some(bracketed) = authority.strip_prefix('[') {
        bracketed.split(']').next()?
    } else {
        authority.split(':').next()?
    };
    (!host.is_empty()).then_some(host)
}

/// Whether `declaration` (with `built_in` status) is permitted to invoke the
/// kernel interface action `action` (without the `"heiko."` prefix) with
/// `args`.
pub fn allows_interface_action(
    declaration: &Declaration,
    built_in: bool,
    action: &str,
    args: &Value,
) -> Result<(), String> {
    let host_allowed = |url: &str| -> Result<(), String> {
        let Some(host) = https_host(url) else {
            return Err(format!("`{url}` is not a valid https:// URL"));
        };
        if declaration
            .uses
            .network
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(host))
        {
            Ok(())
        } else {
            Err(format!(
                "this plugin does not reach `{host}`: add it to `uses.network`"
            ))
        }
    };
    match action {
        "start" => {
            if declaration.uses.chats {
                Ok(())
            } else {
                Err("`heiko.start` requires `uses.chats`".into())
            }
        }
        "send" | "steer" => {
            if declaration.uses.chats
                || !declaration.commands.is_empty()
                || declaration.listed_commands
            {
                Ok(())
            } else {
                Err(format!(
                    "`heiko.{action}` requires `uses.chats` or declared commands"
                ))
            }
        }
        "open_url" => {
            let url = args["url"].as_str().unwrap_or_default();
            if url.is_empty() {
                return Err("`heiko.open_url` needs a url".into());
            }
            host_allowed(url)
        }
        "copy" => {
            let url = args["url"].as_str().unwrap_or_default();
            if !url.is_empty() {
                host_allowed(url)?;
            }
            Ok(())
        }
        "setup_done" => {
            if built_in && declaration.hooks.setup {
                Ok(())
            } else {
                Err("`heiko.setup_done` is reserved for built-in setup plugins"
                    .into())
            }
        }
        _ => Ok(()),
    }
}

/// Each plugin's last state as `records` leave it, oldest first: what a
/// run reads back of what it and its interfaces stored.
pub fn last_states<'a>(
    records: impl IntoIterator<Item = &'a Value>,
) -> std::collections::HashMap<String, Value> {
    let mut last = std::collections::HashMap::new();
    for record in records {
        if let Ok(Record::State { plugin, state }) =
            serde_json::from_value::<Record>(record.clone())
        {
            last.insert(plugin, state);
        }
    }
    last
}

/// Each plugin's last view as `records` leave it, oldest first.
pub fn last_views<'a>(
    records: impl IntoIterator<Item = &'a Value>,
) -> std::collections::HashMap<String, Value> {
    let mut last = std::collections::HashMap::new();
    for record in records {
        if let Ok(Record::View { plugin, view }) =
            serde_json::from_value::<Record>(record.clone())
        {
            last.insert(plugin, view);
        }
    }
    last
}

/// A plugin's journal still open where `records` end (ADR 0056): the
/// model when no hook awaited, the version that took it, and the
/// messages taken since, in order.
#[derive(Debug, Clone, PartialEq)]
pub struct Journal {
    pub model: Value,
    pub digest: String,
    pub messages: Vec<Value>,
}

/// Each plugin's journal still open where `records` end, oldest first: a
/// hook of it was under way when its run stopped.
pub fn open_journals<'a>(
    records: impl IntoIterator<Item = &'a Value>,
) -> std::collections::HashMap<String, Journal> {
    let mut open = std::collections::HashMap::new();
    for record in records {
        match serde_json::from_value::<Record>(record.clone()) {
            Ok(Record::Checkpoint {
                plugin,
                model,
                digest,
            }) => {
                open.insert(
                    plugin,
                    Journal {
                        model,
                        digest,
                        messages: Vec::new(),
                    },
                );
            }
            Ok(Record::Taken { plugin, message }) => {
                if let Some(journal) = open.get_mut(&plugin) {
                    journal.messages.push(message);
                }
            }
            Ok(Record::Quiet { plugin }) => {
                open.remove(&plugin);
            }
            _ => {}
        }
    }
    open
}

/// A Luau plugin's settings page as the host drew it, for the settings
/// it shows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SettingsPage {
    pub plugin: String,
    pub settings: Value,
    /// The view tree, or why it could not be drawn.
    pub page: Result<Value, String>,
}

/// What the person set for each Luau plugin, by plugin: heiko-luau-plugins'
/// own settings, kept everywhere or as a project's copy (ADR 0029).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct LuauSettings {
    #[serde(default)]
    pub plugins: BTreeMap<String, Value>,
}

/// What the host publishes about a run's Luau plugins, as heiko-luau-plugins'
/// records: live and stored runs, on the computer and the phone, fold
/// them the same way.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Record {
    /// A plugin's state for the run, whole, after a hook changed it.
    State { plugin: String, state: Value },
    /// The journal of a plugin's mailbox opens (ADR 0056): a hook of it
    /// awaits, and `model` is the model when none did, which the version
    /// `digest` names. What it takes from here is kept, so a restart can
    /// take it again to where it was.
    Checkpoint {
        plugin: String,
        model: Value,
        digest: String,
    },
    /// A message the mailbox took while its journal is open.
    Taken { plugin: String, message: Value },
    /// No hook of it awaits any more: the journal closes.
    Quiet { plugin: String },
    /// What its `view` drew from that state.
    View { plugin: String, view: Value },
    /// Lines it wrote with `ctx.log`.
    Log { plugin: String, lines: Vec<String> },
    /// A hook failed: it counted as allowing, or as stopping.
    Error {
        plugin: String,
        hook: String,
        error: String,
    },
    /// `before_tool` let a call through, flagged for review.
    Flag {
        plugin: String,
        call_id: String,
        reason: String,
    },
    /// The plugin is off for the rest of the run, and why.
    Off { plugin: String, why: String },
    /// Its rewrite of the context is the one the run is about to show:
    /// what it says it did (`heiko.rewrite{ says, body }`), drawn as the
    /// rewrite's row under its own name, opening onto `body` when given.
    Rewrote {
        plugin: String,
        #[serde(default)]
        says: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        body: Option<Value>,
    },
    /// A call of its tool asks the person to allow what it would do
    /// (`heiko.allow`): a card says `title` and `text`.
    Asked {
        plugin: String,
        call_id: String,
        title: String,
        text: String,
    },
    /// What came of the ask.
    Answered {
        plugin: String,
        call_id: String,
        outcome: Outcome,
    },
}

/// What came of what a call asked the person to allow.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// Still waiting for them.
    Waiting,
    Allowed,
    Denied,
    /// No one can answer it any more: its run ended first.
    Withdrawn,
}

/// A call's ask, as its records leave it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ask {
    pub plugin: String,
    pub title: String,
    pub text: String,
    pub outcome: Outcome,
}

/// `text` as a `&'static str`, each once: the few names a setup step or
/// a forge gives as the interface wants them.
pub fn interned(text: &str) -> &'static str {
    static SEEN: std::sync::Mutex<Vec<&'static str>> =
        std::sync::Mutex::new(Vec::new());
    let mut seen = SEEN.lock().expect("not poisoned");
    if let Some(known) = seen.iter().find(|known| **known == text) {
        return known;
    }
    let leaked: &'static str = Box::leak(text.to_owned().into_boxed_str());
    seen.push(leaked);
    leaked
}

#[cfg(test)]
mod overview {
    use super::Overview;

    /// Trunk could not be read once, then could, at the commit loaded
    /// before: the error goes, though nothing is loaded again.
    #[test]
    fn a_trunk_read_that_works_clears_the_last_error() {
        let mut overview = Overview {
            commit: Some("abc".into()),
            ..Overview::default()
        };
        assert!(!overview.trunk_read(Err("the repository is locked".into())));
        assert!(overview.error.is_some());
        assert!(!overview.trunk_read(Ok("abc")));
        assert_eq!(overview.error, None);
        assert!(overview.trunk_read(Ok("def")), "trunk moved");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn declaring(
        tools: &[&str],
        decide: bool,
        before_tool: bool,
    ) -> Declaration {
        Declaration {
            name: "p".into(),
            description: String::new(),
            uses: Uses {
                tools: tools.iter().map(|t| t.to_string()).collect(),
                decide,
                infer: false,
                network: Vec::new(),
                secrets: Vec::new(),
                model: None,
                store: false,
                search: false,
                transcript: false,
                chats: false,
                agents: false,
                files: Vec::new(),
                writes: Vec::new(),
            },
            settings: None,
            tools: Vec::new(),
            hooks: Hooks {
                before_tool,
                ..Hooks::default()
            },
            actions: Vec::new(),
            events: Vec::new(),
            repo_kinds: Vec::new(),
            fills: Vec::new(),
            sub_agent_policy: None,
            forge: None,
            nav: None,
            commands: Vec::new(),
            jobs: Vec::new(),
            pages: Vec::new(),
            project_nav: None,
            picker_auto: None,
            continues: None,
            listed_commands: false,
            project_menu: None,
            drafts: Vec::new(),
            keys: BTreeMap::new(),
            accent: None,
        }
    }

    /// Each hook is the seam it steps in at, and a plugin's tools are
    /// `Tools`: `turn_end` hears the run's events.
    #[test]
    fn its_seams_are_its_tools_and_hooks() {
        let mut declaration = declaring(&[], false, false);
        assert!(declaration.seams().is_empty());
        declaration.hooks = Hooks {
            start: true,
            before_tool: true,
            before_request: true,
            after_tool_result: true,
            rewrite_context: true,
            rewritten: true,
            before_stop: true,
            turn_end: true,
            on_event: true,
            title: true,
            notify: true,
            pr_draft: true,
            agent_policy: true,
            project_data: true,
            recover: true,
            run_started: true,
            run_landed: true,
            run_end: true,
            view: true,
            settings_view: true,
            app: false,
            page: false,
            setup: false,
            models: false,
        };
        assert_eq!(
            declaration.seams(),
            [
                Seam::Start,
                Seam::BeforeTool,
                Seam::BeforeRequest,
                Seam::AfterTool,
                Seam::Rewrite,
                Seam::StartIdle,
                Seam::Rewritten,
                Seam::BeforeStop,
                Seam::OnEvent,
                Seam::Finish
            ]
        );
    }

    /// Pin: zero-capability plugins cannot invoke privileged kernel actions
    /// (`start`, `send`, `steer`, `open_url`, `copy.url`, `setup_done`),
    /// `cancel` remains allowed without extra capabilities, and URL host
    /// spoofing is rejected.
    #[test]
    fn privileged_interface_actions_require_declared_capabilities() {
        let bare = Declaration::default();
        assert!(
            allows_interface_action(&bare, false, "start", &Value::Null)
                .is_err()
        );
        assert!(
            allows_interface_action(&bare, false, "send", &Value::Null)
                .is_err()
        );
        assert!(
            allows_interface_action(&bare, false, "steer", &Value::Null)
                .is_err()
        );
        assert!(
            allows_interface_action(&bare, false, "cancel", &Value::Null)
                .is_ok()
        );
        assert!(
            allows_interface_action(
                &bare,
                false,
                "open_url",
                &serde_json::json!({ "url": "https://github.com/login" })
            )
            .is_err()
        );
        assert!(
            allows_interface_action(
                &bare,
                false,
                "copy",
                &serde_json::json!({ "text": "ok", "url": "https://evil.com" })
            )
            .is_err()
        );
        assert!(
            allows_interface_action(
                &bare,
                false,
                "copy",
                &serde_json::json!({ "text": "just text" })
            )
            .is_ok()
        );
        assert!(
            allows_interface_action(&bare, false, "setup_done", &Value::Null)
                .is_err()
        );

        let mut net = Declaration::default();
        net.uses.network = vec!["github.com".into()];
        assert!(
            allows_interface_action(
                &net,
                false,
                "open_url",
                &serde_json::json!({ "url": "https://github.com/login/device" })
            )
            .is_ok()
        );
        // Userinfo / backslash spoofing must fail.
        assert!(
            allows_interface_action(
                &net,
                false,
                "open_url",
                &serde_json::json!({ "url": "https://github.com@evil.com/phish" })
            )
            .is_err()
        );
        assert!(
            allows_interface_action(
                &net,
                false,
                "open_url",
                &serde_json::json!({ "url": "https://github.com\\evil.com/" })
            )
            .is_err()
        );
    }
}

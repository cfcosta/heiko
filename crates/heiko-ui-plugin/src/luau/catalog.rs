//! Shared declarations and installed Luau packages. The registry owns
//! compilation. Readers consume the same typed catalog on each device.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::Seam;

/// The host plugin's name, shared by the registry and both clients.
pub const MANAGER: &str = "heiko-luau-plugins";
pub const MANAGER_PAGE: &str = "luau-plugins";
/// The param that names the page of a package on [`MANAGER_PAGE`].
pub const PAGE_PARAM: &str = "page";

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
    /// Reaches GitHub's API through the host-managed forge token (ADR 0095).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub github: bool,
    /// The hosts its HTTP requests may reach, by name: `ntfy.sh`.
    #[serde(default)]
    pub network: Vec<String>,
    /// The secrets those requests may name, kept for the plugin alone.
    #[serde(default)]
    pub secrets: Vec<heiko_identity::SecretName>,
    /// The model `infer` asks in hooks outside any run.
    #[serde(default)]
    pub model: Option<String>,
    /// A store of its own in each workspace (`ctx.store`).
    #[serde(default)]
    pub store: bool,
    /// A full-text BM25 search index of its own (`heiko.search`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub search: bool,
    /// The run's conversation, read whole (`ctx.transcript()`).
    #[serde(default)]
    pub transcript: bool,
    /// May steer an existing session within the current owner.
    #[serde(default)]
    pub chats: bool,
    /// Jobs may select another owner's store or index for this plugin.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub owner_stores: bool,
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

/// What `uses.files` names the agent's own skills folder by, which only
/// heiko's own plugins reach.
pub const SKILLS: &str = "skills";

/// What `uses.files` names the person's skills folder by, as the host has
/// it (`~/.agents/skills`): every agent reads it, and none writes it.
pub const SHARED_SKILLS: &str = "shared-skills";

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
        "reading the agent's skills folder".to_owned()
    } else if folder == SHARED_SKILLS {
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
            reaches.push("steering conversations".into());
        }
        if self.owner_stores {
            reaches.push("using this plugin's stores across workspaces".into());
        }
        if self.agents {
            reaches.push("reaching autonomous agents".into());
        }
        if self.github {
            reaches.push("reaching GitHub's API".into());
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
    /// Which sessions can see this tool within the plugin's audience.
    #[serde(default, skip_serializing_if = "Audience::is_all")]
    pub audience: Audience,
    /// How the model accesses the tool, directly or through Codemode.
    #[serde(default)]
    pub exposure: heiko_agent::tool::Exposure,
    /// The model must get its whole output, so it calls the tool itself
    /// and not from a script.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub whole: bool,
    /// Codemode gets the typed value when the author declares a result.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_schema: Option<Value>,
}

impl ToolSpec {
    /// Check both when listing tools and when resolving a live call.
    pub fn offered(
        &self,
        settings: &Value,
        owner: &crate::agents::SessionOwner,
        uses: &Uses,
    ) -> bool {
        // A delegated worker only gets explicitly scoped tools from
        // a plugin that can act on behalf of a named agent.
        if owner.is_assigned()
            && uses.agents
            && self.audience != Audience::Assigned
        {
            return false;
        }
        self.audience.includes(owner)
            && self
                .when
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
    /// `notify`: where heiko's notices go, for `heiko.notify`.
    #[serde(default)]
    pub notify: bool,
    /// `pr_draft`: composes a pull request draft, for `heiko.pr-draft`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pr_draft: bool,
    /// `owner_data`: what it keeps of a workspace, for its sidebar entry
    /// and pages there.
    #[serde(default)]
    pub owner_data: bool,
    /// `recover`: what it lets go of for runs heiko found cut off as it
    /// started.
    #[serde(default)]
    pub recover: bool,
    /// Accept a peer request into this agent's local issue tracker.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub receive_work: bool,
    /// Read an owner-local brief without materializing the board.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub work_issue: bool,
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
pub const SLOTS: [&str; 3] = [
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

/// Output by package name for one agent.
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
#[serde(transparent)]
#[cbor(transparent)]
pub struct OwnerValues(
    #[cbor(n(0), with = "heiko_cbor_json::btree")] pub BTreeMap<String, Value>,
);

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct JobName(String);

impl JobName {
    pub fn new(name: impl Into<String>) -> Result<Self, String> {
        let name = name.into();
        if (1..=64).contains(&name.len())
            && name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        {
            Ok(Self(name))
        } else {
            Err(format!(
                "job `{name}` needs 1–64 ASCII letters, digits, `-` or `_`"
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

impl<'de> Deserialize<'de> for JobName {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Self, D::Error> {
        let name = String::deserialize(deserializer)?;
        Self::new(name).map_err(serde::de::Error::custom)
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
    pub every: std::num::NonZeroU64,
    /// What it does, as the jobs it shows say.
    pub label: String,
}

impl JobSpec {
    /// Ticks run in the background. Slower jobs have visible controls.
    pub fn is_tick(&self) -> bool {
        self.every.get() < 60
    }
}

/// Its entry in the sidebar, which opens its page: the page `page` of
/// the app, of `pages`, when it names one (ADR 0050, gap L).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Nav<Page = Option<String>> {
    #[serde(default)]
    pub label: String,
    /// One of the interface's icons, by its file's name; a plug when it
    /// names none it knows.
    #[serde(default)]
    pub icon: String,
    pub page: Page,
}

/// What a plugin that fills `heiko.forge` says of the forge: its name, its
/// clones' directory, the host repositories clone from, the secret that
/// signs in, and which of `FORGE_HOOKS` it has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForgeFill {
    pub name: String,
    pub id: crate::forge::ForgeId,
    pub host: String,
    pub token: heiko_identity::SecretName,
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
    Agent,
    /// A one-off work session can claim an issue. A persistent Inbox cannot.
    Work,
    Inbox,
    Assigned,
}

impl Audience {
    pub fn includes(self, owner: &crate::agents::SessionOwner) -> bool {
        match self {
            Self::Work => {
                !owner.is_inbox() && !owner.is_assigned() && !owner.is_app()
            }
            Self::Inbox => owner.is_inbox(),
            Self::Assigned => owner.is_assigned(),
            _ => self.workspace(owner.id()),
        }
    }

    /// A page action has a workspace owner, never an Inbox turn.
    pub fn workspace(self, owner: crate::OwnerId) -> bool {
        match self {
            Self::All => true,
            Self::Agent => matches!(owner, crate::OwnerId::Agent(_)),
            Self::Inbox | Self::Work | Self::Assigned => false,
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
    /// Its pages, by name (`pages`).
    #[serde(default)]
    pub pages: Vec<String>,
    /// A sidebar entry for an owner must address a named page.
    #[serde(default)]
    pub owner_nav: Option<Nav<String>>,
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

pub use heiko_ui_client::bridge::state::plugin_details::{
    PackageSource,
    Standing,
};

pub use crate::luau::{TestKind, TestResult};

/// Only a built-in or its override may provide setup steps.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "source", rename_all = "snake_case", deny_unknown_fields)]
pub enum PluginOrigin {
    /// One of the Luau plugins heiko ships (running as shipped or overridden
    /// by a fork in the plugins repository, ADR 0066). Only built-in plugins
    /// may contribute first-run setup steps.
    BuiltIn {
        setup: Option<Value>,
        overridden: bool,
    },
    /// A user-authored plugin in the plugins repository.
    // An empty record enforces deny_unknown_fields. Serde discards
    // extra fields on an internally tagged unit variant.
    User {},
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum EntryState {
    Active {
        declaration: std::sync::Arc<Declaration>,
        app: Option<std::sync::Arc<AppView>>,
        origin: PluginOrigin,
    },
    Disabled {
        source: PackageSource,
    },
    Failing {
        source: PackageSource,
    },
    Broken {
        error: String,
        source: PackageSource,
    },
}

/// A plugin of the plugins repository, as the Plugins screen shows it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    /// Its folder.
    pub name: String,
    pub description: String,
    /// The version declared in its manifest.
    pub version: String,
    pub state: EntryState,
    pub tests: Vec<TestResult>,
}

/// The parts of one running package that can contribute to the UI.
#[derive(Clone, Copy, Debug)]
pub struct ActivePackage<'a> {
    pub name: &'a str,
    pub declaration: &'a Declaration,
    pub app: Option<&'a AppView>,
    pub origin: &'a PluginOrigin,
}

impl Entry {
    fn active(&self) -> Option<ActivePackage<'_>> {
        let EntryState::Active {
            declaration,
            app,
            origin,
        } = &self.state
        else {
            return None;
        };
        Some(ActivePackage {
            name: &self.name,
            declaration,
            app: app.as_deref(),
            origin,
        })
    }

    /// A package can be enabled while its current build is failing.
    pub fn enabled(&self) -> bool {
        !matches!(self.state, EntryState::Disabled { .. })
    }

    pub fn standing(&self) -> Standing {
        match &self.state {
            EntryState::Active { .. } => Standing::Active,
            EntryState::Disabled { .. } => Standing::Disabled,
            EntryState::Failing { .. } => Standing::Failing,
            EntryState::Broken { .. } => Standing::Broken,
        }
    }

    /// Declaration at trunk, when the plugin loaded.
    pub fn declaration(&self) -> Option<&Declaration> {
        Some(self.active()?.declaration)
    }

    /// App view, when active and holding one.
    pub fn app(&self) -> Option<&AppView> {
        self.active()?.app
    }

    pub fn source(&self) -> PackageSource {
        match &self.state {
            EntryState::Active { origin, .. } => match origin {
                PluginOrigin::User {} => PackageSource::User,
                PluginOrigin::BuiltIn {
                    overridden: true, ..
                } => PackageSource::Override,
                PluginOrigin::BuiltIn {
                    overridden: false, ..
                } => PackageSource::BuiltIn,
            },
            EntryState::Disabled { source }
            | EntryState::Broken { source, .. }
            | EntryState::Failing { source } => *source,
        }
    }
}

/// What a plugin's `app` keeps, and what it draws and lists of it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AppView {
    /// What `app` gave; its `nav` gives the sidebar entry's `detail`.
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
}

impl Overview {
    pub fn active(&self) -> impl Iterator<Item = ActivePackage<'_>> {
        self.plugins.iter().filter_map(Entry::active)
    }

    pub fn package(&self, name: &str) -> Option<ActivePackage<'_>> {
        self.active().find(|p| p.name == name)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn only_an_active_built_in_can_carry_setup() {
        let state = json!({"kind":"active", "origin":{"source":"built_in","overridden":false,"setup":{"step":"signin"}}, "declaration":{"name":"provider"}});
        let entry: EntryState = serde_json::from_value(state.clone()).unwrap();
        assert!(matches!(
            &entry,
            EntryState::Active {
                origin: PluginOrigin::BuiltIn { setup: Some(_), .. },
                app: None,
                ..
            }
        ));
        assert_eq!(
            entry,
            serde_json::from_value(serde_json::to_value(&entry).unwrap())
                .unwrap()
        );

        let mut missing = state.clone();
        missing.as_object_mut().unwrap().remove("declaration");
        let mut user = state;
        user["origin"] = json!({"source":"user","setup":{"step":"signin"}});
        for invalid in [
            missing,
            user,
            json!({"kind":"disabled","source":"user","app":{}}),
            json!({"kind":"broken","error":"syntax","source":"override","app":{}}),
            json!({"kind":"failing","source":"user","declaration":{"name":"bad"}}),
        ] {
            assert!(
                serde_json::from_value::<EntryState>(invalid.clone()).is_err(),
                "{invalid}"
            );
        }
    }
}

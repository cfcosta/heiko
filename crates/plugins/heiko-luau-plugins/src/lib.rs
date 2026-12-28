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

#[cfg(feature = "host")]
pub mod actor;
#[cfg(feature = "host")]
pub mod agent;
#[cfg(feature = "host")]
pub mod agents_bridge;
#[cfg(feature = "host")]
pub mod built_in;
#[cfg(feature = "host")]
pub mod chats;
#[cfg(feature = "host")]
mod command_op;
mod interface;
mod issue_book;
pub use interface::InterfaceAction;
#[cfg(feature = "host")]
pub mod desktop;
#[cfg(feature = "host")]
pub mod files;
#[cfg(feature = "host")]
pub mod forms;
#[cfg(feature = "host")]
mod half;
#[cfg(feature = "host")]
pub mod hegel;
#[cfg(feature = "host")]
pub mod infer;
#[cfg(feature = "host")]
pub mod jobs;
#[cfg(feature = "host")]
pub mod looping;
#[cfg(feature = "host")]
pub mod mailbox;
pub mod names;
pub mod packages;
pub mod pane;
#[cfg(feature = "host")]
pub mod place;
#[cfg(feature = "host")]
pub mod pool;
#[cfg(feature = "host")]
pub mod registry;
#[cfg(feature = "host")]
pub mod remote;
pub mod repository;
#[cfg(feature = "host")]
pub mod rewrite;
#[cfg(feature = "host")]
pub mod runtime;
#[cfg(feature = "host")]
pub mod scaffold;
#[cfg(feature = "host")]
pub mod search;
pub mod settings;
#[cfg(feature = "host")]
pub mod skill;
#[cfg(feature = "host")]
pub mod slots;
#[cfg(feature = "host")]
pub mod source_roles;
#[cfg(feature = "host")]
pub mod store;
#[cfg(feature = "host")]
pub mod testing;
pub mod ui;

use std::collections::BTreeMap;

#[cfg(feature = "host")]
pub use half::{LuauPackageRuntime, LuauPluginsHost};
#[cfg(test)]
use heiko_ui_plugin::Seam;
use serde::{Deserialize, Serialize};
use serde_json::Value;
pub use ui::LuauPluginsUi;

/// The host plugin's name, for both its halves.
pub const NAME: &str = "heiko-luau-plugins";

/// The name the host lists the plugins repository by.
pub const REPO: &str = "heiko-plugins";

/// Label for the plugin authoring repository.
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

pub use heiko_ui_plugin::{Scope, luau::catalog::*};

/// The only queries that can draw a remote view.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "view", rename_all = "snake_case", deny_unknown_fields)]
pub enum Fetch {
    Settings {
        plugin: String,
        settings: Value,
        fields: String,
    },
    Page {
        plugin: String,
        page: String,
        scope: Scope,
        params: ui::PageParams,
        /// Whether a decider key is saved, as the interface sees it.
        #[serde(default)]
        decide: bool,
        /// What the inputs its `drafts` names hold, by id.
        #[serde(default)]
        drafts: BTreeMap<String, String>,
    },
}

/// What the plugins page asks the host.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "act", rename_all = "snake_case", deny_unknown_fields)]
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
    /// Keeps `value` as `plugin`'s secret `name`, which only its HTTP
    /// requests reach.
    SetSecret {
        plugin: String,
        name: String,
        value: String,
    },
    /// A page runs outside a session. The required scope selects exactly
    /// one data store and never grants authority to act as its owner.
    PageAction {
        plugin: String,
        scope: Scope,
        action: String,
        args: Value,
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
    /// Resolve the session, settings and state on the host. Standalone
    /// commands have no session and retain no model.
    Action {
        plugin: String,
        action: String,
        args: Value,
        run: Option<heiko_agent::tool::RunId>,
    },
}

/// Only the requested interface effect and an error cross the wire.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ActionReply {
    plugin: String,
    run: Option<heiko_agent::tool::RunId>,
    error: Option<String>,
    interface: Option<InterfaceAction>,
}

/// Host-local result. A live mailbox already persisted its model.
#[derive(Debug)]
pub struct ActionDone {
    pub plugin: String,
    pub state: Value,
    pub changed: bool,
    pub view: Option<Value>,
    pub logs: Vec<String>,
    pub error: Option<(String, String)>,
    pub interface: Option<InterfaceAction>,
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
            audience: Default::default(),
            fills: Vec::new(),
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
            project_data: true,
            recover: true,
            receive_work: true,
            run_started: true,
            run_published: true,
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
        let parse = |decl: &Declaration, built_in, name: &str, args: &Value| {
            InterfaceAction::parse(decl, built_in, name, args)
        };
        let bare = Declaration::default();
        assert!(parse(&bare, false, "unknown", &Value::Null).is_err());
        assert!(parse(&bare, false, "send", &Value::Null).is_err());
        assert!(parse(&bare, false, "steer", &Value::Null).is_err());
        assert!(parse(&bare, false, "cancel", &Value::Null).is_ok());
        assert!(
            parse(
                &bare,
                false,
                "open_url",
                &serde_json::json!({ "url": "https://github.com/login" })
            )
            .is_err()
        );
        assert!(
            parse(
                &bare,
                false,
                "copy",
                &serde_json::json!({ "text": "ok", "url": "https://evil.com" })
            )
            .is_err()
        );
        assert!(
            parse(
                &bare,
                false,
                "copy",
                &serde_json::json!({ "text": "just text" })
            )
            .is_ok()
        );
        assert!(parse(&bare, false, "setup_done", &Value::Null).is_err());

        let mut net = Declaration::default();
        net.uses.network = vec!["github.com".into()];
        assert!(
            parse(
                &net,
                false,
                "open_url",
                &serde_json::json!({ "url": "https://github.com/login/device" })
            )
            .is_ok()
        );
        // Userinfo / backslash spoofing must fail.
        assert!(
            parse(
                &net,
                false,
                "open_url",
                &serde_json::json!({ "url": "https://github.com@evil.com/phish" })
            )
            .is_err()
        );
        assert!(
            parse(
                &net,
                false,
                "open_url",
                &serde_json::json!({ "url": "https://github.com\\evil.com/" })
            )
            .is_err()
        );
    }
}

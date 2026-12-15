//! Toolkit-free plugin registry, catalog metadata, and remote plugin call
//! types (ADR 0017, ADR 0046).

use std::{
    collections::BTreeMap,
    sync::{LazyLock, OnceLock},
};

use heiko_ui_plugin::{PointCx, Registry};
use serde_json::Value;

/// The plugins this process has: the ones it [`install`]ed, or none, as
/// a phone has (ADR 0046). The kernel names no plugin: heiko-plugins lists
/// them, and the computer installs them.
pub fn registry() -> &'static Registry {
    static NONE: LazyLock<Registry> = LazyLock::new(Registry::new);
    INSTALLED.get().unwrap_or(&NONE)
}

static INSTALLED: OnceLock<Registry> = OnceLock::new();

/// Whether a host installed its plugins.
pub fn installed() -> bool {
    INSTALLED.get().is_some()
}

/// Makes `registry` the plugins this process has: a host gives the ones
/// heiko-plugins lists their host halves (`Registry::host`) and installs
/// them before it asks any for its host state.
///
/// # Panics
///
/// When a registry was installed already: a process has one host.
pub fn install(registry: Registry) {
    if INSTALLED.set(registry).is_err() {
        panic!("the plugins were installed already");
    }
}

/// Installs `build()` if no registry has been installed yet, without panicking
/// when multiple test threads initialize concurrently.
pub fn install_if_unset(build: impl FnOnce() -> Registry) {
    let _ = INSTALLED.get_or_init(build);
}

/// What a run on `prompt` is about, as the first plugin that reads it as
/// its own command says: `/goal the tests pass` is about the tests
/// passing.
pub fn read_prompt(prompt: &str) -> Option<String> {
    registry()
        .plugins()
        .find_map(|plugin| plugin.read_prompt(prompt))
}

/// The plugins a phone knows from the computer's catalog, having none of
/// its own (ADR 0046): each one's name, and whether its rewrites keep the
/// transcript.
static KNOWN: std::sync::Mutex<Vec<(&'static str, bool)>> =
    std::sync::Mutex::new(Vec::new());

/// Plugin-declared semantic accents learned from the latest catalog
/// (top-level plugins and nested Luau entries, ADR 0068).
static ACCENTS: std::sync::Mutex<
    std::collections::BTreeMap<String, heiko_ui_data::theme::Accent>,
> = std::sync::Mutex::new(std::collections::BTreeMap::new());

/// `name`, kept for the process: a plugin's name as the registry has
/// it, or as a phone learned it from the computer.
pub fn intern(name: &str) -> &'static str {
    use std::{collections::BTreeSet, sync::Mutex};

    static NAMES: Mutex<BTreeSet<&'static str>> = Mutex::new(BTreeSet::new());
    if let Some(plugin) = registry().get(name) {
        return plugin.name();
    }
    let mut names = NAMES
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(known) = names.get(name) {
        return known;
    }
    let kept: &'static str = Box::leak(name.to_owned().into_boxed_str());
    names.insert(kept);
    kept
}

/// Learns the plugins the computer has, from its catalog.
pub fn know(plugins: &[crate::catalog::PluginInfo]) {
    let known = plugins
        .iter()
        .filter(|plugin| plugin.ui)
        .map(|plugin| (intern(&plugin.name), plugin.rewrites_keep_transcript))
        .collect();
    *KNOWN
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = known;
    let mut accents = std::collections::BTreeMap::new();
    for plugin in plugins {
        if let Some(accent) = plugin.accent {
            accents.insert(plugin.name.clone(), accent);
        }
        for entry in &plugin.entries {
            if let Some(accent) = entry.accent {
                accents.insert(entry.name.clone(), accent);
            }
        }
    }
    *ACCENTS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = accents;
}

/// The semantic accent `plugin` declared in its manifest/declaration,
/// if any (ADR 0068).
pub fn accent(plugin: &str) -> Option<heiko_ui_data::theme::Accent> {
    if let Some(accent) = ACCENTS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(plugin)
        .copied()
    {
        return Some(accent);
    }
    registry()
        .get(plugin)
        .and_then(|registered| registered.declaration().accent)
}

/// What a phone knows of `plugin` from the computer, if anything.
fn known(plugin: &str) -> Option<bool> {
    KNOWN
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .iter()
        .find(|(name, _)| *name == plugin)
        .map(|(_, keeps)| *keeps)
}

/// Whether `plugin` has its UI, here or on the computer: what it
/// publishes says what it does.
pub fn has_ui(plugin: &str) -> bool {
    registry().get(plugin).is_some() || known(plugin).is_some()
}

/// Whether `plugin`'s context rewrites keep the transcript.
pub fn keeps_transcript(plugin: &str) -> bool {
    match registry().get(plugin) {
        Some(plugin) => plugin.rewrites_keep_transcript(),
        None => known(plugin).unwrap_or(false),
    }
}

/// Where a plugin's tree was drawn: the run and the page's parameters
/// its actions are carried out with.
#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    serde::Serialize,
    serde::Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct Origin {
    #[n(0)]
    pub run: Option<heiko_agent::tool::RunId>,
    #[n(1)]
    pub params: BTreeMap<String, String>,
}

impl Origin {
    /// Where a contribution at `at` is drawn.
    pub fn at(at: &impl PointCx) -> Self {
        Self {
            run: at.run().map(|run| run.id.clone()),
            params: BTreeMap::new(),
        }
    }
}

/// What a phone asks the computer to carry out for a plugin (ADR 0046).
#[derive(
    Debug,
    Clone,
    PartialEq,
    serde::Serialize,
    serde::Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(tag = "call", rename_all = "snake_case")]
pub enum PluginCall {
    /// A button, a switch, an input's Enter or a key in its tree.
    #[n(0)]
    Action {
        #[n(0)]
        action: String,
        #[cbor(n(1), with = "heiko_ai::cbor_json")]
        args: Value,
    },
    /// A slash command typed in the composer, in the project `project`.
    #[n(1)]
    Command {
        #[n(0)]
        name: String,
        #[n(1)]
        args: String,
        #[n(2)]
        project: Option<String>,
    },
    /// A key it binds, pressed in the project `project`.
    #[n(2)]
    Key {
        #[n(0)]
        key: String,
        #[n(1)]
        project: Option<String>,
    },
}

/// Self-contained fake [`heiko_ui_plugin::UiPlugin`] fixtures for unit tests in
/// `heiko-ui-state`, so tests exercise the plugin registry, folding, and prompt
/// hooks without depending on concrete workspace plugin crates.
#[cfg(test)]
pub(crate) mod test_fixtures {
    use std::collections::BTreeMap;

    use heiko_ui_plugin::{
        CardMark,
        Declaration,
        Dropped,
        Fold,
        OutputCut,
        Registry,
        RunCx,
        UiPlugin,
        manifest::Manifest,
    };
    use serde::{Deserialize, Serialize};
    use serde_json::Value;

    pub const FAKE_VIEW: &str = "fake-view";
    pub const FAKE_STORE: &str = "fake-store";
    pub const FAKE_COMPUTER_ONLY: &str = "fake-computer-only";

    /// Installs the fake test plugins once per process.
    pub fn install() {
        super::install_if_unset(|| {
            Registry::new()
                .with(FakeViewPlugin)
                .with(FakeStorePlugin)
                .with(FakeComputerOnlyPlugin)
        });
    }

    #[derive(Debug, Clone, Serialize, Deserialize)]
    #[serde(tag = "kind", rename_all = "snake_case")]
    pub enum FakeViewRecord {
        Cut { call: String, cut: OutputCut },
        Dropped { call: String, dropped: Dropped },
        Mark { call: String, mark: CardMark },
        Note { key: String },
        Noop,
    }

    #[derive(Debug, Clone, Default, Serialize, Deserialize)]
    pub struct FakeViewState;

    impl Fold for FakeViewState {
        type Record = FakeViewRecord;

        fn apply(&mut self, record: Self::Record, run: &mut dyn RunCx) {
            match record {
                FakeViewRecord::Cut { call, cut } => {
                    run.cut(&call, cut);
                }
                FakeViewRecord::Dropped { call, dropped } => {
                    run.dropped(&call, dropped);
                }
                FakeViewRecord::Mark { call, mark } => {
                    run.mark(&call, mark);
                }
                FakeViewRecord::Note { key } => {
                    run.transcript(&key);
                }
                FakeViewRecord::Noop => {}
            }
        }
    }

    pub struct FakeViewPlugin;

    impl UiPlugin for FakeViewPlugin {
        type State = FakeViewState;
        type Data = ();
        type ProjectData = ();
        type Settings = ();

        fn name(&self) -> &'static str {
            FAKE_VIEW
        }

        fn read_prompt(&self, prompt: &str) -> Option<String> {
            let rest = prompt.strip_prefix("/goal")?.trim();
            let rest = if let Some(after) = rest.strip_prefix("--continuations")
            {
                after
                    .trim_start()
                    .split_once(char::is_whitespace)
                    .map_or("", |(_, tail)| tail.trim())
            } else {
                rest
            };
            (!rest.is_empty()).then(|| rest.to_owned())
        }

        fn declaration(&self) -> Declaration {
            Declaration::new()
        }

        fn manifest(&self) -> Manifest<Self> {
            Manifest::new()
        }
    }

    #[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
    pub struct FakeStoreState {
        pub store: BTreeMap<String, Value>,
    }

    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub struct FakeStoreRecord {
        #[serde(default)]
        pub set: BTreeMap<String, Value>,
        #[serde(default)]
        pub delete: Vec<String>,
    }

    impl Fold for FakeStoreState {
        type Record = FakeStoreRecord;

        fn apply(&mut self, record: Self::Record, _run: &mut dyn RunCx) {
            for (key, value) in record.set {
                self.store.insert(key, value);
            }
            for key in record.delete {
                self.store.remove(&key);
            }
        }
    }

    pub struct FakeStorePlugin;

    impl UiPlugin for FakeStorePlugin {
        type State = FakeStoreState;
        type Data = ();
        type ProjectData = ();
        type Settings = ();

        fn name(&self) -> &'static str {
            FAKE_STORE
        }

        fn declaration(&self) -> Declaration {
            Declaration::new()
        }

        fn manifest(&self) -> Manifest<Self> {
            Manifest::new()
        }
    }

    pub struct FakeComputerOnlyPlugin;

    impl UiPlugin for FakeComputerOnlyPlugin {
        type State = ();
        type Data = ();
        type ProjectData = ();
        type Settings = ();

        fn name(&self) -> &'static str {
            FAKE_COMPUTER_ONLY
        }

        fn declaration(&self) -> Declaration {
            Declaration::new().computer_only()
        }

        fn manifest(&self) -> Manifest<Self> {
            Manifest::new()
        }
    }
}

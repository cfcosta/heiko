//! Desktop host for Heiko’s personal workspace and named agents.
//!
//! [`host::Host`] runs sessions on Tokio, supplies the configured
//! providers and plugin services and persists the results. A session
//! can work in one checkout or run without a repository. The Rune
//! frontend and paired phones receive host updates through the
//! workspace state and [`mirror`].

pub mod accounts;
pub mod host;
pub mod hosted;
pub mod mirror;
pub mod notify;
pub mod serve;
#[cfg(test)]
pub(crate) mod test_support;

// The interface's modules, by the paths the host has always used.
use heiko_ui_state::{
    catalog,
    models,
    phones,
    plugins,
    pull_request,
    setup,
    titles,
    update,
    view,
    workspace,
};

/// Minimal fake plugin registry for unit tests that exercise only the host.
#[cfg(test)]
pub(crate) mod test_plugins {
    use heiko_ui_plugin::{
        Declaration,
        Fold,
        Registry,
        RunCx,
        UiPlugin,
        manifest::Manifest,
    };
    use serde::{Deserialize, Serialize};
    use serde_json::Value;

    #[derive(Debug, Clone, Default, Serialize, Deserialize)]
    struct FakeState {
        records: Vec<Value>,
    }

    impl Fold for FakeState {
        type Record = Value;

        fn apply(&mut self, record: Self::Record, _run: &mut dyn RunCx) {
            self.records.push(record);
        }
    }

    struct FakeLuauPlugin;

    impl UiPlugin for FakeLuauPlugin {
        type State = FakeState;
        type Data = ();
        type Settings = ();

        fn name(&self) -> &'static str {
            "heiko-luau-plugins"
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

    /// Installs the fake test registry once per unit-test process.
    pub(crate) fn install() {
        crate::plugins::install_if_unset(|| {
            Registry::new().with(FakeLuauPlugin)
        });
    }
}

//! heiko on the computer: the host that runs agents in the repositories
//! cloned from the forge or added in place, drives heiko-ui-remote's
//! interface, and mirrors it to phones ([`mirror`]) for the plugin that
//! carries it (heiko-phones).
//!
//! [`host::Host`] is the wiring for a real coding agent: a tokio runtime
//! beside the Rune frontend, every plugin through the registry with its host half
//! (installed by the `heiko` app), models through what fills
//! `heiko.provider`, and the run store. The `heiko` app (`cargo run -p heiko`) always starts it,
//! and opens setup to sign in while there is no model to run on
//! ([`host::Host::signed_in`]). With `--demo`, [`demo`]
//! replays a scripted session, its plugins answering through their real
//! host halves.

pub mod accounts;
pub mod host;
pub mod hosted;
mod legacy_page;
mod legacy_page_actions;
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
        type ProjectData = ();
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

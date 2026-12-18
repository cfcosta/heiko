//! Shared thread-safe state holder for CLI-backed `heiko.provider` plugins.

use std::{path::PathBuf, sync::RwLock};

use heiko_ui_plugin::provider::ModelOption;

use crate::{
    config::{CliData, CliSettings, DISABLED},
    process::BinaryProbe,
};

#[derive(Debug, Clone)]
struct CliProviderState {
    probe: BinaryProbe,
    /// The configured binary (`CliSettings::binary`) `probe` was made
    /// for: none for the CLI looked for by its name.
    probed_binary: Option<String>,
    discovered_models: Vec<ModelOption>,
}

impl CliProviderState {
    /// Whether the CLI the person's `settings` ask for was found and
    /// runs. A probe made for another binary than the one they name
    /// says nothing of theirs.
    fn available(&self, settings: &CliSettings) -> bool {
        self.probed_binary == settings.binary
            && self.probe.path.is_some()
            && self.probe.error.is_none()
    }
}

/// Why a provider cannot run between a save that names another binary
/// and the probe of that binary.
pub const NOT_PROBED: &str = "Checking the configured binary";

/// Shared state backing a CLI provider's `HostHalf` and `Provider` impl:
/// what the last probe found. Whether the provider is on, and which
/// binary it runs, are the person's saved [`CliSettings`], which every
/// question is asked with.
pub struct CliProviderCore {
    state: RwLock<CliProviderState>,
}

impl CliProviderCore {
    /// A provider whose `probe` was made for the configured `binary`.
    pub fn new(probe: BinaryProbe, binary: Option<String>) -> Self {
        Self {
            state: RwLock::new(CliProviderState {
                probe,
                probed_binary: binary,
                discovered_models: Vec::new(),
            }),
        }
    }

    /// Whether the last probe was made for the binary `settings` name.
    pub fn probed_for(&self, settings: &CliSettings) -> bool {
        self.state.read().expect("not poisoned").probed_binary
            == settings.binary
    }

    /// Returns the resolved executable path when enabled and healthy.
    pub fn active_binary(&self, settings: &CliSettings) -> Option<PathBuf> {
        let guard = self.state.read().expect("not poisoned");
        if !settings.enabled || !guard.available(settings) {
            return None;
        }
        guard.probe.path.clone()
    }

    /// Keeps `probe`, made for the configured `binary`, and the models
    /// the CLI it found lists. A CLI that lists none keeps the models
    /// the same binary listed before.
    pub fn update_probe(
        &self,
        probe: BinaryProbe,
        binary: Option<String>,
        discovered: Vec<ModelOption>,
    ) {
        let mut guard = self.state.write().expect("not poisoned");
        if !discovered.is_empty() || guard.probed_binary != binary {
            guard.discovered_models = discovered;
        }
        guard.probe = probe;
        guard.probed_binary = binary;
    }

    /// Replaces the live-discovered model list if non-empty, returning
    /// whether the list changed.
    pub fn update_discovered_models(&self, parsed: Vec<ModelOption>) -> bool {
        if parsed.is_empty() {
            return false;
        }
        let mut guard = self.state.write().expect("not poisoned");
        let changed = guard.discovered_models != parsed;
        guard.discovered_models = parsed;
        changed
    }

    /// Returns the active model list (live-discovered if present, else
    /// `fallback`), or empty when disabled/unavailable.
    pub fn models(
        &self,
        settings: &CliSettings,
        fallback: fn() -> Vec<ModelOption>,
    ) -> Vec<ModelOption> {
        let guard = self.state.read().expect("not poisoned");
        if !settings.enabled || !guard.available(settings) {
            return Vec::new();
        }
        if !guard.discovered_models.is_empty() {
            guard.discovered_models.clone()
        } else {
            fallback()
        }
    }

    /// Why a provider the person set up cannot run, with the models it
    /// would offer (`fallback` while its CLI listed none): none while it
    /// runs, and none for a CLI that was only looked for by its name and
    /// not found, which the person never set up.
    ///
    /// The person set it up when its CLI was found, or when they named
    /// its binary. Turned off, it says so; otherwise it says what the
    /// probe did: the configured binary that is missing or cannot be
    /// run, or the CLI that failed to answer.
    pub fn not_ready(
        &self,
        settings: &CliSettings,
        fallback: fn() -> Vec<ModelOption>,
    ) -> Option<(String, Vec<ModelOption>)> {
        let guard = self.state.read().expect("not poisoned");
        let probed = guard.probed_binary == settings.binary;
        let found = probed && guard.probe.path.is_some();
        if settings.binary.is_none() && !found {
            return None;
        }
        let reason = if !settings.enabled {
            DISABLED.to_owned()
        } else if !probed {
            NOT_PROBED.to_owned()
        } else {
            guard.probe.error.clone()?
        };
        let models = if guard.discovered_models.is_empty() {
            fallback()
        } else {
            guard.discovered_models.clone()
        };
        Some((reason, models))
    }

    /// Snapshot of UI data for the Models and Setup screens.
    pub fn data(
        &self,
        settings: &CliSettings,
        fallback_count: usize,
    ) -> CliData {
        let guard = self.state.read().expect("not poisoned");
        let available = guard.available(settings);
        let model_count = if !available || !settings.enabled {
            0
        } else if !guard.discovered_models.is_empty() {
            guard.discovered_models.len()
        } else {
            fallback_count
        };
        CliData {
            available,
            binary_path: guard
                .probe
                .path
                .as_ref()
                .map(|p| p.display().to_string()),
            version: guard.probe.version.clone(),
            model_count,
            error: guard.probe.error.clone(),
            enabled: settings.enabled,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::DISABLED;

    const FALLBACK: usize = 2;

    fn model(id: &str) -> ModelOption {
        ModelOption {
            id: id.to_owned(),
            name: None,
            context: 200_000,
            reasoning: false,
            efforts: Vec::new(),
            speeds: Vec::new(),
            provider: String::new(),
            provider_label: String::new(),
            tier: None,
        }
    }

    fn fallback() -> Vec<ModelOption> {
        (0..FALLBACK)
            .map(|at| model(&format!("cli/model-{at}")))
            .collect()
    }

    /// What probing finds for `binary` on the test's machine: the CLI by
    /// its name when `named` and none is configured, the file at
    /// `/bin/good`, and nothing at any other path.
    fn probe(binary: Option<&str>, named: bool) -> BinaryProbe {
        let found = |path: &str| BinaryProbe {
            path: Some(PathBuf::from(path)),
            version: Some("1.2.3".to_owned()),
            error: None,
        };
        match binary {
            None if named => found("/usr/bin/cli"),
            None => BinaryProbe {
                error: Some("`cli` was not found on PATH".to_owned()),
                ..Default::default()
            },
            Some("/bin/good") => found("/bin/good"),
            Some(other) => BinaryProbe {
                error: Some(format!(
                    "Configured binary `{other}` was not found"
                )),
                ..Default::default()
            },
        }
    }

    fn settings(enabled: bool, binary: Option<&str>) -> CliSettings {
        CliSettings {
            enabled,
            binary: binary.map(str::to_owned),
        }
    }

    // `enabled` was saved and never read: the provider kept a flag of
    // its own, true at every start. A provider the person turned off
    // has a CLI that runs, and offers nothing.
    #[test]
    fn a_provider_turned_off_offers_nothing() {
        let core = CliProviderCore::new(probe(None, true), None);
        let on = settings(true, None);
        assert_eq!(core.active_binary(&on), Some("/usr/bin/cli".into()));
        assert_eq!(core.models(&on, fallback).len(), FALLBACK);

        let off = settings(false, None);
        assert_eq!(core.active_binary(&off), None);
        assert_eq!(core.models(&off, fallback), Vec::new());
        // Its panel still says what it is, to turn it on again.
        let data = core.data(&off, FALLBACK);
        assert!(data.available && !data.enabled);
        assert_eq!(data.model_count, 0);
        assert_eq!(data.binary_path.as_deref(), Some("/usr/bin/cli"));
    }

    // `binary` was saved and never read: the CLI found by name ran
    // whatever it said. Until the configured binary is probed the
    // provider is not ready, and then it runs that one.
    #[test]
    fn the_cli_found_by_name_does_not_stand_in_for_a_configured_binary() {
        let core = CliProviderCore::new(probe(None, true), None);
        let good = settings(true, Some("/bin/good"));
        assert!(!core.probed_for(&good));
        assert_eq!(core.active_binary(&good), None);
        assert_eq!(core.models(&good, fallback), Vec::new());
        assert!(!core.data(&good, FALLBACK).available);

        core.update_probe(
            probe(good.binary.as_deref(), true),
            good.binary.clone(),
            Vec::new(),
        );
        assert!(core.probed_for(&good));
        assert_eq!(core.active_binary(&good), Some("/bin/good".into()));
        assert_eq!(core.models(&good, fallback).len(), FALLBACK);
    }

    #[test]
    fn a_configured_binary_that_is_missing_is_not_ready_and_says_why() {
        let gone = settings(true, Some("/bin/gone"));
        let core = CliProviderCore::new(
            probe(gone.binary.as_deref(), true),
            gone.binary.clone(),
        );
        assert_eq!(core.active_binary(&gone), None);
        assert_eq!(core.models(&gone, fallback), Vec::new());
        let data = core.data(&gone, FALLBACK);
        assert!(!data.available);
        assert_eq!(
            data.error.as_deref(),
            Some("Configured binary `/bin/gone` was not found")
        );
    }

    // The models one binary listed were kept when the settings named
    // another that lists none.
    #[test]
    fn another_binary_does_not_keep_the_models_the_last_one_listed() {
        let core = CliProviderCore::new(probe(None, true), None);
        let listed = vec![model("cli/listed")];
        core.update_probe(probe(None, true), None, listed.clone());
        assert_eq!(core.models(&settings(true, None), fallback), listed);
        // The same binary, listing none this time, keeps them.
        core.update_probe(probe(None, true), None, Vec::new());
        assert_eq!(core.models(&settings(true, None), fallback), listed);

        let good = settings(true, Some("/bin/good"));
        core.update_probe(
            probe(good.binary.as_deref(), true),
            good.binary.clone(),
            Vec::new(),
        );
        assert_eq!(core.models(&good, fallback), fallback());
    }

    // A provider the person set up and that cannot run says why, with
    // the models it would offer, for the Models screen to list them
    // off. Each reason, and the provider that says nothing.
    #[test]
    fn a_provider_turned_off_says_disabled_with_its_models() {
        let core = CliProviderCore::new(probe(None, true), None);
        assert_eq!(core.not_ready(&settings(true, None), fallback), None);
        assert_eq!(
            core.not_ready(&settings(false, None), fallback),
            Some(("Disabled".to_owned(), fallback()))
        );
    }

    #[test]
    fn a_configured_binary_that_is_missing_says_so_with_its_models() {
        let gone = settings(true, Some("/bin/gone"));
        let core = CliProviderCore::new(
            probe(gone.binary.as_deref(), true),
            gone.binary.clone(),
        );
        assert_eq!(
            core.not_ready(&gone, fallback),
            Some((
                "Configured binary `/bin/gone` was not found".to_owned(),
                fallback()
            ))
        );
        // Turned off as well, that is what it says.
        let off = settings(false, Some("/bin/gone"));
        assert_eq!(
            core.not_ready(&off, fallback).map(|(reason, _)| reason),
            Some("Disabled".to_owned())
        );
    }

    #[test]
    fn a_configured_binary_that_cannot_be_run_says_so() {
        let plain = settings(true, Some("/bin/plain"));
        let found = BinaryProbe {
            path: None,
            version: None,
            error: Some(
                "Configured binary `/bin/plain` is not executable".to_owned(),
            ),
        };
        let core = CliProviderCore::new(found, plain.binary.clone());
        assert_eq!(
            core.not_ready(&plain, fallback).map(|(reason, _)| reason),
            Some("Configured binary `/bin/plain` is not executable".to_owned())
        );
    }

    #[test]
    fn a_binary_not_probed_yet_says_it_is_being_checked() {
        let core = CliProviderCore::new(probe(None, true), None);
        let good = settings(true, Some("/bin/good"));
        assert_eq!(
            core.not_ready(&good, fallback).map(|(reason, _)| reason),
            Some(NOT_PROBED.to_owned())
        );
    }

    // A CLI that was only looked for by its name and is not there was
    // never set up: it lists no model, on or off.
    #[test]
    fn a_cli_that_is_not_installed_lists_nothing() {
        let core = CliProviderCore::new(probe(None, false), None);
        assert_eq!(core.not_ready(&settings(true, None), fallback), None);
        assert_eq!(core.not_ready(&settings(false, None), fallback), None);
    }

    #[derive(Debug, Clone, hegel::PrettyPrintable)]
    enum Op {
        Enable(bool),
        Binary(Option<&'static str>),
        Probe,
    }

    /// Whatever the person saves and whenever the host probes, the
    /// provider is ready exactly when it is on and the last probe was
    /// made for the binary the settings name and found a CLI that runs;
    /// it offers models exactly then, and its panel counts those.
    #[hegel::test(test_cases = 200)]
    fn a_provider_is_ready_only_as_its_saved_settings_say(tc: hegel::TestCase) {
        use hegel::generators::{self as gs, Generator as _};

        let named = tc.draw(gs::booleans());
        let binaries = vec![None, Some("/bin/good"), Some("/bin/gone")];
        let ops: Vec<Op> = tc.draw(
            gs::vecs(hegel::one_of!(
                gs::booleans().map(Op::Enable),
                gs::sampled_from(binaries).map(Op::Binary),
                gs::just(Op::Probe),
            ))
            .max_size(12),
        );

        let mut saved = CliSettings::default();
        let mut probed: Option<String> = None;
        let core = CliProviderCore::new(probe(None, named), None);
        for op in ops {
            match op {
                Op::Enable(enabled) => saved.enabled = enabled,
                Op::Binary(binary) => {
                    saved.binary = binary.map(str::to_owned);
                }
                Op::Probe => {
                    probed = saved.binary.clone();
                    core.update_probe(
                        probe(saved.binary.as_deref(), named),
                        saved.binary.clone(),
                        Vec::new(),
                    );
                }
            }
            let runs = probe(saved.binary.as_deref(), named).path;
            let ready =
                saved.enabled && probed == saved.binary && runs.is_some();
            let active = core.active_binary(&saved);
            assert_eq!(active, runs.filter(|_| ready));
            let models = core.models(&saved, fallback);
            assert_eq!(!models.is_empty(), ready);
            let data = core.data(&saved, FALLBACK);
            assert_eq!(data.enabled, saved.enabled);
            assert_eq!(data.model_count, models.len());
            assert_eq!(core.probed_for(&saved), probed == saved.binary);
            // It says why it cannot run exactly when it is set up (its
            // binary named, or its CLI found by name) and not ready, and
            // then it lists the models it would offer.
            let found = probed == saved.binary
                && probe(saved.binary.as_deref(), named).path.is_some();
            let set_up = saved.binary.is_some() || found;
            let not_ready = core.not_ready(&saved, fallback);
            assert_eq!(not_ready.is_some(), set_up && !ready);
            if let Some((reason, listed)) = not_ready {
                assert_eq!(listed, fallback());
                let expected = if !saved.enabled {
                    DISABLED.to_owned()
                } else if probed != saved.binary {
                    NOT_PROBED.to_owned()
                } else {
                    probe(saved.binary.as_deref(), named)
                        .error
                        .expect("a probe that found nothing says why")
                };
                assert_eq!(reason, expected);
            }
        }
    }
}

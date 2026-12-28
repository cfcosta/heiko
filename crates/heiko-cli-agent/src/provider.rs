//! Shared thread-safe state holder for CLI-backed `heiko.provider` plugins.

use std::{path::PathBuf, sync::RwLock};

use heiko_ui_plugin::provider::ModelOption;

use crate::{
    config::{CliData, CliSettings, DISABLED},
    process::BinaryProbe,
};

/// Outcome of the last probe for a configured `target` (`CliSettings::binary`,
/// or `None` for lookup by default CLI name).
#[derive(Debug, Clone)]
enum ProbeState {
    /// Executable was resolved and answered `--version`.
    Ready {
        target: Option<String>,
        path: PathBuf,
        version: Option<String>,
        models: Vec<ModelOption>,
    },
    /// Executable was resolved on disk, but failed to answer `--version`.
    Unhealthy {
        target: Option<String>,
        path: PathBuf,
        error: String,
        models: Vec<ModelOption>,
    },
    /// Executable could not be resolved (missing on `PATH` or not executable).
    Missing {
        target: Option<String>,
        error: String,
    },
}

impl ProbeState {
    fn from_probe(
        target: Option<String>,
        probe: BinaryProbe,
        models: Vec<ModelOption>,
    ) -> Self {
        match probe {
            BinaryProbe::Ready { path, version } => Self::Ready {
                target,
                path,
                version,
                models,
            },
            BinaryProbe::Unhealthy { path, error } => Self::Unhealthy {
                target,
                path,
                error,
                models,
            },
            BinaryProbe::Missing { error } => Self::Missing { target, error },
        }
    }

    fn target(&self) -> Option<&str> {
        match self {
            Self::Ready { target, .. }
            | Self::Unhealthy { target, .. }
            | Self::Missing { target, .. } => target.as_deref(),
        }
    }

    fn matches_target(&self, settings: &CliSettings) -> bool {
        self.target() == settings.binary.as_deref()
    }

    fn discovered_models(&self) -> &[ModelOption] {
        match self {
            Self::Ready { models, .. } | Self::Unhealthy { models, .. } => {
                models
            }
            Self::Missing { .. } => &[],
        }
    }

    fn resolved_models(
        &self,
        fallback: fn() -> Vec<ModelOption>,
    ) -> Vec<ModelOption> {
        let discovered = self.discovered_models();
        if discovered.is_empty() {
            fallback()
        } else {
            discovered.to_vec()
        }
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
    state: RwLock<ProbeState>,
}

impl CliProviderCore {
    /// A provider whose `probe` was made for the configured `binary`.
    pub fn new(probe: BinaryProbe, binary: Option<String>) -> Self {
        Self {
            state: RwLock::new(ProbeState::from_probe(
                binary,
                probe,
                Vec::new(),
            )),
        }
    }

    /// Whether the last probe was made for the binary `settings` name.
    pub fn probed_for(&self, settings: &CliSettings) -> bool {
        self.state
            .read()
            .expect("not poisoned")
            .matches_target(settings)
    }

    /// Returns the resolved executable path when enabled and healthy.
    pub fn active_binary(&self, settings: &CliSettings) -> Option<PathBuf> {
        if !settings.enabled {
            return None;
        }
        let guard = self.state.read().expect("not poisoned");
        match &*guard {
            ProbeState::Ready { target, path, .. }
                if *target == settings.binary =>
            {
                Some(path.clone())
            }
            _ => None,
        }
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
        let models = if !discovered.is_empty() {
            discovered
        } else if guard.target() == binary.as_deref() {
            guard.discovered_models().to_vec()
        } else {
            Vec::new()
        };
        *guard = ProbeState::from_probe(binary, probe, models);
    }

    /// Replaces the live-discovered model list if non-empty, returning
    /// whether the list changed.
    pub fn update_discovered_models(&self, parsed: Vec<ModelOption>) -> bool {
        if parsed.is_empty() {
            return false;
        }
        let mut guard = self.state.write().expect("not poisoned");
        match &mut *guard {
            ProbeState::Ready { models, .. }
            | ProbeState::Unhealthy { models, .. } => {
                let changed = *models != parsed;
                *models = parsed;
                changed
            }
            ProbeState::Missing { .. } => false,
        }
    }

    /// Returns the active model list (live-discovered if present, else
    /// `fallback`), or empty when disabled/unavailable.
    pub fn models(
        &self,
        settings: &CliSettings,
        fallback: fn() -> Vec<ModelOption>,
    ) -> Vec<ModelOption> {
        if !settings.enabled {
            return Vec::new();
        }
        let guard = self.state.read().expect("not poisoned");
        match &*guard {
            ProbeState::Ready { target, .. } if *target == settings.binary => {
                guard.resolved_models(fallback)
            }
            _ => Vec::new(),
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
        if !guard.matches_target(settings) {
            settings.binary.as_ref()?;
            let reason = if settings.enabled {
                NOT_PROBED
            } else {
                DISABLED
            };
            return Some((reason.to_owned(), fallback()));
        }
        match &*guard {
            ProbeState::Ready { .. } if settings.enabled => None,
            ProbeState::Ready { .. } => {
                Some((DISABLED.to_owned(), guard.resolved_models(fallback)))
            }
            ProbeState::Unhealthy { error, .. } => {
                let reason = if settings.enabled {
                    error.clone()
                } else {
                    DISABLED.to_owned()
                };
                Some((reason, guard.resolved_models(fallback)))
            }
            ProbeState::Missing { error, .. } => {
                settings.binary.as_ref()?;
                let reason = if settings.enabled {
                    error.clone()
                } else {
                    DISABLED.to_owned()
                };
                Some((reason, fallback()))
            }
        }
    }

    /// Snapshot of UI data for the Models and Setup screens.
    pub fn data(
        &self,
        settings: &CliSettings,
        fallback_count: usize,
    ) -> CliData {
        let guard = self.state.read().expect("not poisoned");
        let probed = guard.matches_target(settings);
        match &*guard {
            ProbeState::Ready {
                path,
                version,
                models,
                ..
            } => {
                let available = probed;
                let model_count = if !available || !settings.enabled {
                    0
                } else if models.is_empty() {
                    fallback_count
                } else {
                    models.len()
                };
                CliData {
                    available,
                    binary_path: Some(path.display().to_string()),
                    version: version.clone(),
                    model_count,
                    error: None,
                    enabled: settings.enabled,
                }
            }
            ProbeState::Unhealthy { path, error, .. } => CliData {
                available: false,
                binary_path: Some(path.display().to_string()),
                version: None,
                model_count: 0,
                error: Some(error.clone()),
                enabled: settings.enabled,
            },
            ProbeState::Missing { error, .. } => CliData {
                available: false,
                binary_path: None,
                version: None,
                model_count: 0,
                error: Some(error.clone()),
                enabled: settings.enabled,
            },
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
    /// `/bin/good`, an unhealthy executable at `/bin/broken`, and nothing
    /// at any other path.
    fn probe(binary: Option<&str>, named: bool) -> BinaryProbe {
        let ready = |path: &str| BinaryProbe::Ready {
            path: PathBuf::from(path),
            version: Some("1.2.3".to_owned()),
        };
        match binary {
            None if named => ready("/usr/bin/cli"),
            None => BinaryProbe::Missing {
                error: "`cli` was not found on PATH".to_owned(),
            },
            Some("/bin/good") => ready("/bin/good"),
            Some("/bin/broken") => BinaryProbe::Unhealthy {
                path: PathBuf::from("/bin/broken"),
                error: "`/bin/broken` failed: bad exit".to_owned(),
            },
            Some(other) => BinaryProbe::Missing {
                error: format!("Configured binary `{other}` was not found"),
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
        let found = BinaryProbe::Missing {
            error: "Configured binary `/bin/plain` is not executable"
                .to_owned(),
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

    #[test]
    fn an_unhealthy_cli_found_by_name_reports_its_error_and_keeps_path() {
        let broken = BinaryProbe::Unhealthy {
            path: PathBuf::from("/usr/bin/cli"),
            error: "`/usr/bin/cli` failed: exit 1".to_owned(),
        };
        let core = CliProviderCore::new(broken, None);
        let on = settings(true, None);
        assert_eq!(core.active_binary(&on), None);
        assert_eq!(core.models(&on, fallback), Vec::new());

        let data = core.data(&on, FALLBACK);
        assert!(!data.available);
        assert_eq!(data.binary_path.as_deref(), Some("/usr/bin/cli"));
        assert_eq!(data.version, None);
        assert_eq!(data.model_count, 0);
        assert_eq!(
            data.error.as_deref(),
            Some("`/usr/bin/cli` failed: exit 1")
        );

        assert_eq!(
            core.not_ready(&on, fallback),
            Some(("`/usr/bin/cli` failed: exit 1".to_owned(), fallback()))
        );
        assert_eq!(
            core.not_ready(&settings(false, None), fallback),
            Some((DISABLED.to_owned(), fallback()))
        );
    }

    #[test]
    fn updating_discovered_models_tracks_changes_and_ignores_empty_or_missing()
    {
        let core = CliProviderCore::new(probe(None, true), None);
        let on = settings(true, None);
        let m1 = vec![model("cli/live-1")];
        let m2 = vec![model("cli/live-2"), model("cli/live-3")];

        assert!(!core.update_discovered_models(Vec::new()));
        assert_eq!(core.models(&on, fallback), fallback());

        assert!(core.update_discovered_models(m1.clone()));
        assert_eq!(core.models(&on, fallback), m1);
        assert_eq!(core.data(&on, FALLBACK).model_count, 1);

        assert!(!core.update_discovered_models(m1));
        assert!(core.update_discovered_models(m2.clone()));
        assert_eq!(core.models(&on, fallback), m2);
        assert_eq!(core.data(&on, FALLBACK).model_count, 2);

        // A missing binary cannot hold live-discovered models.
        let missing = CliProviderCore::new(probe(None, false), None);
        assert!(!missing.update_discovered_models(m2));
    }

    #[derive(Debug, Clone, hegel::PrettyPrintable)]
    enum Op {
        Enable(bool),
        Binary(Option<&'static str>),
        Probe,
        DiscoverModels(bool),
    }

    /// Whatever the person saves and whenever the host probes, the
    /// provider is ready exactly when it is on and the last probe was
    /// made for the binary the settings name and found a CLI that runs;
    /// it offers models exactly then, and its panel counts those.
    #[hegel::test(test_cases = 200)]
    fn a_provider_is_ready_only_as_its_saved_settings_say(tc: hegel::TestCase) {
        use hegel::generators::{self as gs, Generator as _};

        let named = tc.draw(gs::booleans());
        let binaries = vec![
            None,
            Some("/bin/good"),
            Some("/bin/broken"),
            Some("/bin/gone"),
        ];
        let ops: Vec<Op> = tc.draw(
            gs::vecs(hegel::one_of!(
                gs::booleans().map(Op::Enable),
                gs::sampled_from(binaries).map(Op::Binary),
                gs::just(Op::Probe),
                gs::booleans().map(Op::DiscoverModels),
            ))
            .max_size(14),
        );

        let discovered = vec![model("cli/live-a")];
        let mut saved = CliSettings::default();
        let mut probed: Option<String> = None;
        let mut last_probe = probe(None, named);
        let mut live_models: Vec<ModelOption> = Vec::new();
        let core = CliProviderCore::new(last_probe.clone(), None);
        for op in ops {
            match op {
                Op::Enable(enabled) => saved.enabled = enabled,
                Op::Binary(binary) => {
                    saved.binary = binary.map(str::to_owned);
                }
                Op::Probe => {
                    let next_probe = probe(saved.binary.as_deref(), named);
                    let same_target = probed == saved.binary;
                    probed = saved.binary.clone();
                    if matches!(next_probe, BinaryProbe::Missing { .. })
                        || !same_target
                    {
                        live_models.clear();
                    }
                    last_probe = next_probe.clone();
                    core.update_probe(next_probe, saved.binary.clone(), vec![]);
                }
                Op::DiscoverModels(non_empty) => {
                    let input = if non_empty {
                        discovered.clone()
                    } else {
                        Vec::new()
                    };
                    let changed = core.update_discovered_models(input.clone());
                    if non_empty
                        && !matches!(last_probe, BinaryProbe::Missing { .. })
                    {
                        assert_eq!(changed, live_models != input);
                        live_models = input;
                    } else {
                        assert!(!changed);
                    }
                }
            }

            let probed_matches = probed == saved.binary;
            let ready_path = last_probe.ready_path().map(PathBuf::from);
            let ready = saved.enabled && probed_matches && ready_path.is_some();
            let expected_models = if live_models.is_empty() {
                fallback()
            } else {
                live_models.clone()
            };

            let active = core.active_binary(&saved);
            assert_eq!(active, ready_path.filter(|_| ready));

            let models = core.models(&saved, fallback);
            if ready {
                assert_eq!(models, expected_models);
            } else {
                assert!(models.is_empty());
            }

            let data = core.data(&saved, FALLBACK);
            assert_eq!(data.enabled, saved.enabled);
            assert_eq!(data.model_count, models.len());
            assert_eq!(
                data.available,
                probed_matches && last_probe.ready_path().is_some()
            );
            assert_eq!(
                data.binary_path,
                last_probe.path().map(|p| p.display().to_string())
            );
            assert_eq!(data.version.as_deref(), last_probe.version());
            assert_eq!(data.error.as_deref(), last_probe.error());
            assert_eq!(core.probed_for(&saved), probed_matches);

            // It says why it cannot run exactly when it is set up (its
            // binary named, or its CLI found by name) and not ready, and
            // then it lists the models it would offer.
            let found = probed_matches && last_probe.path().is_some();
            let set_up = saved.binary.is_some() || found;
            let not_ready = core.not_ready(&saved, fallback);
            assert_eq!(not_ready.is_some(), set_up && !ready);
            if let Some((reason, listed)) = not_ready {
                let expected_listed = if probed_matches {
                    expected_models
                } else {
                    fallback()
                };
                assert_eq!(listed, expected_listed);
                let expected_reason = if !saved.enabled {
                    DISABLED.to_owned()
                } else if !probed_matches {
                    NOT_PROBED.to_owned()
                } else {
                    last_probe
                        .error()
                        .expect("a probe that is not ready says why")
                        .to_owned()
                };
                assert_eq!(reason, expected_reason);
            }
        }
    }
}

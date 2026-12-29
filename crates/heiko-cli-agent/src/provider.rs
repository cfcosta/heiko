//! The CLI that answered the last probe and the catalog it supplied.

use std::{
    num::NonZeroUsize,
    sync::{Arc, RwLock},
};

use heiko_ui_plugin::provider::ModelOption;

use crate::{
    config::{CliData, CliSettings, DISABLED},
    process::{BinaryProbe, Executable, ProbeFailure},
};

const NOT_PROBED: &str = "Checking the configured binary";

struct Catalog {
    configured: Option<String>,
    probe: Result<Arc<Executable>, ProbeFailure>,
    models: Arc<[ModelOption]>,
}

impl Catalog {
    /// A changed setting immediately retires the old executable, even
    /// before the next catalog refresh has a chance to run the new one.
    fn active(
        &self,
        settings: &CliSettings,
    ) -> Option<(&Arc<Executable>, NonZeroUsize)> {
        if !settings.enabled || self.configured != settings.binary {
            return None;
        }
        Some((
            self.probe.as_ref().ok()?,
            NonZeroUsize::new(self.models.len())?,
        ))
    }

    fn data(&self, settings: &CliSettings) -> CliData {
        if let Some((exe, model_count)) = self.active(settings) {
            return CliData::Ready {
                binary_path: exe.path.display().to_string(),
                version: exe.version.clone(),
                model_count,
            };
        }
        let current =
            (self.configured == settings.binary).then_some(&self.probe);
        let binary_path = current
            .and_then(|probe| match probe {
                Ok(exe) => Some(&exe.path),
                Err(failure) => failure.path.as_ref(),
            })
            .map(|p| p.display().to_string());
        if !settings.enabled {
            return CliData::Disabled { binary_path };
        }
        let error = match current {
            None => return CliData::Checking,
            Some(Err(failure)) => failure.error.clone(),
            Some(Ok(_)) => "The CLI offered no models".to_owned(),
        };
        CliData::Unavailable { binary_path, error }
    }
}

/// The settings writer owns the desired CLI. The probe owns the executable
/// and its models, which can only be used together.
pub struct CliProviderCore {
    catalog: RwLock<Catalog>,
    fallback: Arc<[ModelOption]>,
}

impl CliProviderCore {
    pub fn new(
        probe: BinaryProbe,
        configured: Option<String>,
        fallback: Vec<ModelOption>,
    ) -> Self {
        let fallback: Arc<[_]> = fallback.into();
        Self {
            catalog: RwLock::new(Catalog {
                configured,
                probe: probe.map(Arc::new),
                models: fallback.clone(),
            }),
            fallback,
        }
    }

    pub fn probed_for(&self, settings: &CliSettings) -> bool {
        self.catalog.read().expect("not poisoned").configured == settings.binary
    }

    pub fn active_binary(
        &self,
        settings: &CliSettings,
    ) -> Option<Arc<Executable>> {
        let catalog = self.catalog.read().expect("not poisoned");
        catalog.active(settings).map(|(exe, _)| exe.clone())
    }

    pub fn update_probe(
        &self,
        probe: BinaryProbe,
        configured: Option<String>,
        discovered: Vec<ModelOption>,
    ) {
        let mut old = self.catalog.write().expect("not poisoned");
        // PATH can resolve to a different executable without a settings edit.
        let models = match (&old.probe, &probe) {
            (_, Ok(_)) if !discovered.is_empty() => discovered.into(),
            (Ok(prev), Ok(next))
                if old.configured == configured && prev.as_ref() == next =>
            {
                old.models.clone()
            }
            _ => self.fallback.clone(),
        };
        *old = Catalog {
            configured,
            probe: probe.map(Arc::new),
            models,
        };
    }

    /// Model discovery ran without the lock. Only the exact probe that
    /// started that request may receive its response, even on a path reuse.
    pub fn update_discovered_models(
        &self,
        source: &Arc<Executable>,
        models: Vec<ModelOption>,
    ) -> bool {
        let mut catalog = self.catalog.write().expect("not poisoned");
        if models.is_empty()
            || models == *catalog.models
            || !catalog
                .probe
                .as_ref()
                .is_ok_and(|current| Arc::ptr_eq(current, source))
        {
            return false;
        }
        catalog.models = models.into();
        true
    }

    pub fn models(&self, settings: &CliSettings) -> Vec<ModelOption> {
        let catalog = self.catalog.read().expect("not poisoned");
        match catalog.active(settings) {
            Some(_) => catalog.models.to_vec(),
            None => Vec::new(),
        }
    }

    /// Unconfigured CLIs absent from PATH have no entries on the Models page.
    pub fn not_ready(
        &self,
        settings: &CliSettings,
    ) -> Option<(String, Vec<ModelOption>)> {
        let catalog = self.catalog.read().expect("not poisoned");
        let data = catalog.data(settings);
        if settings.binary.is_none() && data.binary_path().is_none() {
            return None;
        }
        let reason = match data {
            CliData::Ready { .. } => return None,
            CliData::Checking => NOT_PROBED.to_owned(),
            CliData::Disabled { .. } => DISABLED.to_owned(),
            CliData::Unavailable { error, .. } => error,
        };
        let models = if catalog.configured == settings.binary {
            &catalog.models
        } else {
            &self.fallback
        };
        Some((reason, models.to_vec()))
    }

    pub fn data(&self, settings: &CliSettings) -> CliData {
        self.catalog.read().expect("not poisoned").data(settings)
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
        let found = |path: &str| {
            Ok(Executable {
                path: path.into(),
                version: Some("1.2.3".to_owned()),
            })
        };
        match binary {
            None if named => found("/usr/bin/cli"),
            None => Err(ProbeFailure {
                path: None,
                error: "`cli` was not found on PATH".to_owned(),
            }),
            Some("/bin/good") => found("/bin/good"),
            Some(other) => Err(ProbeFailure {
                path: None,
                error: format!("Configured binary `{other}` was not found"),
            }),
        }
    }

    fn core(probe: BinaryProbe, configured: Option<String>) -> CliProviderCore {
        CliProviderCore::new(probe, configured, fallback())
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
        let core = core(probe(None, true), None);
        let on = settings(true, None);
        assert_eq!(
            core.active_binary(&on).map(|exe| exe.path.clone()),
            Some("/usr/bin/cli".into())
        );
        assert_eq!(core.models(&on).len(), FALLBACK);

        let off = settings(false, None);
        assert_eq!(core.active_binary(&off), None);
        assert_eq!(core.models(&off), Vec::new());
        // Its panel still says what it is, to turn it on again.
        let data = core.data(&off);
        assert_eq!(
            data,
            CliData::Disabled {
                binary_path: Some("/usr/bin/cli".into())
            }
        );
    }

    // `binary` was saved and never read: the CLI found by name ran
    // whatever it said. Until the configured binary is probed the
    // provider is not ready, and then it runs that one.
    #[test]
    fn the_cli_found_by_name_does_not_stand_in_for_a_configured_binary() {
        let core = core(probe(None, true), None);
        let good = settings(true, Some("/bin/good"));
        assert!(!core.probed_for(&good));
        assert_eq!(core.active_binary(&good), None);
        assert_eq!(core.models(&good), Vec::new());
        assert_eq!(core.data(&good), CliData::Checking);

        core.update_probe(
            probe(good.binary.as_deref(), true),
            good.binary.clone(),
            Vec::new(),
        );
        assert!(core.probed_for(&good));
        assert_eq!(
            core.active_binary(&good).map(|exe| exe.path.clone()),
            Some("/bin/good".into())
        );
        assert_eq!(core.models(&good).len(), FALLBACK);
    }

    #[test]
    fn a_configured_binary_that_is_missing_is_not_ready_and_says_why() {
        let gone = settings(true, Some("/bin/gone"));
        let core =
            core(probe(gone.binary.as_deref(), true), gone.binary.clone());
        assert_eq!(core.active_binary(&gone), None);
        assert_eq!(core.models(&gone), Vec::new());
        let data = core.data(&gone);
        assert_eq!(
            data,
            CliData::Unavailable {
                binary_path: None,
                error: "Configured binary `/bin/gone` was not found".to_owned()
            }
        );
    }

    // The models one binary listed were kept when the settings named
    // another that lists none.
    #[test]
    fn another_binary_does_not_keep_the_models_the_last_one_listed() {
        let core = core(probe(None, true), None);
        let listed = vec![model("cli/listed")];
        core.update_probe(probe(None, true), None, listed.clone());
        assert_eq!(core.models(&settings(true, None)), listed);
        // The same binary, listing none this time, keeps them.
        core.update_probe(probe(None, true), None, Vec::new());
        assert_eq!(core.models(&settings(true, None)), listed);

        let good = settings(true, Some("/bin/good"));
        core.update_probe(
            probe(good.binary.as_deref(), true),
            good.binary.clone(),
            Vec::new(),
        );
        assert_eq!(core.models(&good), fallback());
    }

    #[test]
    fn only_the_probe_that_started_model_discovery_accepts_its_result() {
        let on = settings(true, None);
        let core = core(probe(None, true), None);
        let first = core.active_binary(&on).unwrap();
        let listed = vec![model("cli/listed")];
        assert!(core.update_discovered_models(&first, listed.clone()));
        // Another lookup of the same path carries forward its existing
        // models, but invalidates pending requests from the previous probe.
        core.update_probe(probe(None, true), None, vec![]);
        assert!(
            !core.update_discovered_models(&first, vec![model("cli/late")])
        );
        assert_eq!(core.models(&on), listed);

        // The same PATH setting can also find an entirely different CLI.
        core.update_probe(probe(Some("/bin/good"), true), None, vec![]);
        assert_eq!(core.models(&on), fallback());
    }

    #[test]
    fn an_executable_without_models_cannot_finish_setup_or_accept_runs() {
        let core = CliProviderCore::new(probe(None, true), None, vec![]);
        let on = settings(true, None);
        assert!(core.active_binary(&on).is_none());
        let CliData::Unavailable { error, .. } = core.data(&on) else {
            panic!("a working binary with no models is not ready");
        };
        assert_eq!(core.not_ready(&on), Some((error, vec![])));
    }

    // A provider the person set up and that cannot run says why, with
    // the models it would offer, for the Models screen to list them
    // off. Each reason, and the provider that says nothing.
    #[test]
    fn a_provider_turned_off_says_disabled_with_its_models() {
        let core = core(probe(None, true), None);
        assert_eq!(core.not_ready(&settings(true, None)), None);
        assert_eq!(
            core.not_ready(&settings(false, None)),
            Some(("Disabled".to_owned(), fallback()))
        );
    }

    #[test]
    fn a_configured_binary_that_is_missing_says_so_with_its_models() {
        let gone = settings(true, Some("/bin/gone"));
        let core =
            core(probe(gone.binary.as_deref(), true), gone.binary.clone());
        assert_eq!(
            core.not_ready(&gone),
            Some((
                "Configured binary `/bin/gone` was not found".to_owned(),
                fallback()
            ))
        );
        // Turned off as well, that is what it says.
        let off = settings(false, Some("/bin/gone"));
        assert_eq!(
            core.not_ready(&off).map(|(reason, _)| reason),
            Some("Disabled".to_owned())
        );
    }

    #[test]
    fn a_configured_binary_that_cannot_be_run_says_so() {
        let plain = settings(true, Some("/bin/plain"));
        let found = Err(ProbeFailure {
            path: None,
            error: "Configured binary `/bin/plain` is not executable"
                .to_owned(),
        });
        let core = core(found, plain.binary.clone());
        assert_eq!(
            core.not_ready(&plain).map(|(reason, _)| reason),
            Some("Configured binary `/bin/plain` is not executable".to_owned())
        );
    }

    #[test]
    fn a_binary_not_probed_yet_says_it_is_being_checked() {
        let core = core(probe(None, true), None);
        let good = settings(true, Some("/bin/good"));
        assert_eq!(
            core.not_ready(&good).map(|(reason, _)| reason),
            Some(NOT_PROBED.to_owned())
        );
    }

    // A CLI that was only looked for by its name and is not there was
    // never set up: it lists no model, on or off.
    #[test]
    fn a_cli_that_is_not_installed_lists_nothing() {
        let core = core(probe(None, false), None);
        assert_eq!(core.not_ready(&settings(true, None)), None);
        assert_eq!(core.not_ready(&settings(false, None)), None);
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
        let core = core(probe(None, named), None);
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
            let runs = probe(saved.binary.as_deref(), named)
                .ok()
                .map(|exe| exe.path);
            let ready =
                saved.enabled && probed == saved.binary && runs.is_some();
            let active = core.active_binary(&saved).map(|exe| exe.path.clone());
            assert_eq!(active, runs.filter(|_| ready));
            let models = core.models(&saved);
            assert_eq!(!models.is_empty(), ready);
            let data = core.data(&saved);
            assert_eq!(data.ready(), ready);
            assert_eq!(
                matches!(data, CliData::Disabled { .. }),
                !saved.enabled
            );
            if let CliData::Ready { model_count, .. } = data {
                assert_eq!(model_count.get(), models.len());
            }
            assert_eq!(core.probed_for(&saved), probed == saved.binary);
            // It says why it cannot run exactly when it is set up (its
            // binary named, or its CLI found by name) and not ready, and
            // then it lists the models it would offer.
            let found = probed == saved.binary
                && probe(saved.binary.as_deref(), named).is_ok();
            let set_up = saved.binary.is_some() || found;
            let not_ready = core.not_ready(&saved);
            assert_eq!(not_ready.is_some(), set_up && !ready);
            if let Some((reason, listed)) = not_ready {
                assert_eq!(listed, fallback());
                let expected = if !saved.enabled {
                    DISABLED.to_owned()
                } else if probed != saved.binary {
                    NOT_PROBED.to_owned()
                } else {
                    probe(saved.binary.as_deref(), named)
                        .expect_err("a probe that found nothing says why")
                        .error
                };
                assert_eq!(reason, expected);
            }
        }
    }
}

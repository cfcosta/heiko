//! What runs reach models with, as the host tells the interface: the
//! provider's label, why it stopped a run and its models (ADR 0045),
//! and the person's
//! choices.

use super::*;

/// Outcome of syncing live model catalogs across all signed-in providers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModelSyncReport {
    /// True if at least one provider's model catalog changed.
    pub changed: bool,
    /// `(provider_id, error_message)` for providers whose live sync failed
    /// (their cached catalog was left untouched).
    pub errors: Vec<(String, String)>,
}

impl Host {
    /// Syncs live model catalogs across all registered providers concurrently.
    ///
    /// Passes all user-configured/saved model IDs (agent defaults and hidden
    /// models) so filtered providers like OpenRouter can refresh metadata for
    /// user-referenced models too. Broadcasts a catalog update whenever any
    /// provider's model list changes.
    pub async fn sync_models(&self) -> ModelSyncReport {
        let saved_ids: Vec<String> = {
            let settings = self.settings.lock().expect("not poisoned");
            let mut ids: Vec<String> = settings
                .models
                .defaults
                .iter()
                .map(|(_, choice)| choice.model.clone())
                .filter(|id| !id.is_empty())
                .collect();
            for hidden in &settings.models.hidden {
                if !hidden.is_empty() && !ids.contains(hidden) {
                    ids.push(hidden.clone());
                }
            }
            ids
        };
        let providers = self.providers();
        let results = futures_util::future::join_all(
            providers.into_iter().map(|(id, provider)| {
                let saved = saved_ids.clone();
                async move {
                    let res = provider.sync_models(&saved).await;
                    (id, res)
                }
            }),
        )
        .await;
        let mut report = ModelSyncReport::default();
        for (id, res) in results {
            match res {
                Ok(true) => report.changed = true,
                Ok(false) => {}
                Err(error) => report.errors.push((id, error)),
            }
        }
        if report.changed {
            self.catalog_changed();
        }
        report
    }

    /// Why a provider last stopped a run, in its words, while runs use
    /// it: a usage limit, a sign-in it no longer takes, a restriction.
    pub fn stopped(&self) -> Option<heiko_ui_plugin::provider::Stopped> {
        self.providers()
            .into_iter()
            .find_map(|(_, provider)| provider.stopped())
    }

    /// Why the provider owning `run`'s model stopped it, if any. Never
    /// attributes another provider's stopped state (e.g. a ChatGPT usage
    /// limit) to a run using a different provider (e.g. Antigravity CLI).
    pub(crate) fn stopped_for(
        &self,
        run: &RunId,
    ) -> Option<heiko_ui_plugin::provider::Stopped> {
        let model = self
            .session(run, |local| local.choice.model.clone())
            .filter(|model| !model.is_empty());
        match model {
            Some(model) => self
                .providers()
                .into_iter()
                .find(|(_, provider)| {
                    provider.is_ready() && provider.owns_model(&model)
                })
                .and_then(|(_, provider)| provider.stopped()),
            None => self.stopped(),
        }
    }

    pub(super) fn access_label(&self) -> String {
        let labels: Vec<String> = self
            .providers()
            .into_iter()
            .filter_map(|(_, provider)| provider.label())
            .collect();
        if labels.is_empty() {
            "signed out".to_owned()
        } else {
            labels.join(" + ")
        }
    }

    /// The models the picker offers across every signed-in provider, and
    /// the user's choices.
    pub fn models(&self) -> Models {
        let all = self.providers();
        let mut options = Vec::new();
        let mut providers = Vec::new();
        let mut unready = Vec::new();
        let mut signed_in_labels = Vec::new();
        let mut any_signed_in = false;
        for (id, provider) in all {
            let signed_in = provider.is_ready();
            let label =
                provider.label().unwrap_or_else(|| "signed out".to_owned());
            if signed_in {
                any_signed_in = true;
                signed_in_labels.push(label.clone());
            }
            if !signed_in && let Some(not_ready) = provider.not_ready() {
                unready.push(heiko_ui_state::models::UnreadyProvider {
                    id: id.clone(),
                    label: not_ready.label,
                    reason: not_ready.reason,
                    models: not_ready.models,
                });
            }
            for mut option in provider.models() {
                if option.provider.is_empty() {
                    option.provider = id.clone();
                }
                if option.provider_label.is_empty() {
                    option.provider_label = label.clone();
                }
                options.push(option);
            }
            let supports_infer = provider.llm().is_some();
            providers.push(heiko_ui_state::models::ProviderAccess {
                id,
                label,
                signed_in,
                supports_infer,
            });
        }
        let label = if signed_in_labels.is_empty() {
            "signed out".to_owned()
        } else {
            signed_in_labels.join(" + ")
        };
        let infer_plugins = self
            .provided(heiko_ui_plugin::Services::default())
            .get::<heiko_ui_plugin::model::InferPlugins>()
            .map_or_else(Vec::new, heiko_ui_plugin::model::InferPlugins::list);
        Models {
            options,
            unready,
            settings: self
                .settings
                .lock()
                .expect("not poisoned")
                .models
                .clone(),
            access: AccessInfo {
                label,
                signed_in: any_signed_in,
                providers,
            },
            agents: vec![(
                "coder".into(),
                "Runs you start from the composer.".into(),
            )],
            infer_plugins,
        }
    }

    /// Keeps and saves the user's model choices.
    pub async fn save_settings(
        &self,
        settings: ModelSettings,
    ) -> anyhow::Result<()> {
        self.change_settings(|saved| saved.models = settings).await
    }

    /// Changes the user's model choices as kept now, and saves them.
    pub(super) async fn change_settings(
        &self,
        change: impl FnOnce(&mut StoredSettings),
    ) -> anyhow::Result<()> {
        change(&mut self.settings.lock().expect("not poisoned"));
        self.persist_settings().await
    }

    /// Changes the user's model choices as kept now, at once: changes
    /// made in the order the window made them end as the window does.
    /// Saving them is [`Host::save_kept_settings`].
    pub fn change_settings_now(&self, change: impl FnOnce(&mut ModelSettings)) {
        change(&mut self.settings.lock().expect("not poisoned").models);
    }

    /// Saves the user's model choices as kept now.
    pub async fn save_kept_settings(&self) -> anyhow::Result<()> {
        self.persist_settings().await
    }
}

//! What runs reach models with, as the host tells the interface: the
//! provider's label, why it stopped a run and its models (ADR 0045),
//! and the person's
//! choices.

use super::*;

impl Host {
    /// Why a provider last stopped a run, in its words, while runs use
    /// it: a usage limit, a sign-in it no longer takes, a restriction.
    pub fn stopped(&self) -> Option<heiko_ui_plugin::provider::Stopped> {
        self.providers()
            .into_iter()
            .find_map(|(_, provider)| provider.stopped())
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
        let mut signed_in_labels = Vec::new();
        let mut any_signed_in = false;
        for (id, provider) in all {
            let signed_in = provider.llm().is_some();
            let label =
                provider.label().unwrap_or_else(|| "signed out".to_owned());
            if signed_in {
                any_signed_in = true;
                signed_in_labels.push(label.clone());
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
            providers.push(heiko_ui_remote::models::ProviderAccess {
                id,
                label,
                signed_in,
            });
        }
        let label = if signed_in_labels.is_empty() {
            "signed out".to_owned()
        } else {
            signed_in_labels.join(" + ")
        };
        Models {
            options,
            settings: self.settings.lock().expect("not poisoned").clone(),
            access: AccessInfo {
                label,
                signed_in: any_signed_in,
                providers,
            },
            agents: vec![(
                "coder".into(),
                "Runs you start from the composer.".into(),
            )],
        }
    }

    /// Keeps and saves the user's model choices.
    pub async fn save_settings(
        &self,
        settings: ModelSettings,
    ) -> anyhow::Result<()> {
        self.change_settings(|saved| *saved = settings).await
    }

    /// Changes the user's model choices as kept now, and saves them.
    pub async fn change_settings(
        &self,
        change: impl FnOnce(&mut ModelSettings),
    ) -> anyhow::Result<()> {
        self.change_settings_now(change);
        self.persist_settings().await
    }

    /// Changes the user's model choices as kept now, at once: changes
    /// made in the order the window made them end as the window does.
    /// Saving them is [`Host::save_kept_settings`].
    pub fn change_settings_now(&self, change: impl FnOnce(&mut ModelSettings)) {
        change(&mut self.settings.lock().expect("not poisoned"));
    }

    /// Saves the user's model choices as kept now.
    pub async fn save_kept_settings(&self) -> anyhow::Result<()> {
        self.persist_settings().await
    }
}

//! Host-controlled selection inside the Luau title slot.

use std::fmt;

pub use heiko_ui_plugin::title::TitlePolicy;
use heiko_ui_plugin::title::{LUAU_TITLE_POLICY, TITLE, TitlePolicyChoice};

use super::{Active, Registry};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnavailableTitlePolicy {
    pub package: String,
}

impl fmt::Display for UnavailableTitlePolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Luau title policy {:?} is unavailable", self.package)
    }
}

impl std::error::Error for UnavailableTitlePolicy {}

impl Registry {
    pub(crate) async fn save_title_policy(
        &self,
        choice: TitlePolicyChoice,
    ) -> anyhow::Result<()> {
        let saved = self.0.setup.saved.as_ref().ok_or_else(|| {
            anyhow::anyhow!("This host saves no title policy settings")
        })?;
        let policy = self.title_policy();
        let preferred = match choice {
            TitlePolicyChoice::Select { package } => {
                if !policy.candidates.contains(&package) {
                    return Err(UnavailableTitlePolicy { package }.into());
                }
                Some(package)
            }
            TitlePolicyChoice::Reset => None,
        };
        saved
            .save(
                LUAU_TITLE_POLICY,
                heiko_ui_plugin::SettingsEdit::Defaults(serde_json::to_value(
                    preferred,
                )?),
            )
            .await?;
        (self.0.refresh)();
        Ok(())
    }

    /// Supplies the host's trusted preference independently of package approval.
    pub fn set_title_policy(&self, package: Option<String>) {
        let mut preferred = self.0.title_policy.write().expect("not poisoned");
        if *preferred != package {
            *preferred = package;
            drop(preferred);
            (self.0.refresh)();
        }
    }

    /// Reports the active approved candidates in canonical slot order.
    /// An unavailable explicit preference has no effective package.
    pub fn title_policy(&self) -> TitlePolicy {
        self.select_title().0
    }

    pub(crate) fn title_filler(
        &self,
    ) -> Result<Option<Active>, UnavailableTitlePolicy> {
        let (policy, candidate) = self.select_title();
        if candidate.is_none()
            && let Some(package) = policy.preferred
        {
            return Err(UnavailableTitlePolicy { package });
        }
        Ok(candidate.map(|active| {
            self.with_effective_settings(
                active,
                &self.settings(crate::Scope::App),
            )
        }))
    }

    fn select_title(&self) -> (TitlePolicy, Option<Active>) {
        let preferred = match &self.0.setup.saved {
            Some(settings) => settings
                .read(LUAU_TITLE_POLICY, crate::Scope::App)
                .and_then(|value| value.as_str().map(str::to_owned)),
            None => self.0.title_policy.read().expect("not poisoned").clone(),
        };
        let state = self.0.state.read().expect("not poisoned");
        let mut effective = None;
        let mut candidates = Vec::new();
        for active in state.packages.active() {
            let declaration = &active.loaded.declaration;
            if declaration.fills.iter().any(|slot| slot == TITLE.name()) {
                candidates.push(declaration.name.clone());
                if effective.is_none()
                    && preferred
                        .as_ref()
                        .is_none_or(|name| name == &declaration.name)
                {
                    effective = Some(active.clone());
                }
            }
        }
        (
            TitlePolicy {
                candidates,
                preferred,
                effective: effective
                    .as_ref()
                    .map(|active| active.loaded.declaration.name.clone()),
            },
            effective,
        )
    }
}

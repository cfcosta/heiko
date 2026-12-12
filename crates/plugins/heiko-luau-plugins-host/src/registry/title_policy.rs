//! Host-controlled selection inside the Luau title slot.

use std::fmt;

use heiko_ui_plugin::title::TITLE;

use super::{Active, Registry};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TitlePolicy {
    pub candidates: Vec<String>,
    pub preferred: Option<String>,
    pub effective: Option<String>,
}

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
            self.with_effective_settings(active, &(self.0.settings)())
        }))
    }

    fn select_title(&self) -> (TitlePolicy, Option<Active>) {
        let preferred = self.0.title_policy.read().expect("not poisoned");
        let state = self.0.state.read().expect("not poisoned");
        let mut effective = None;
        let mut candidates = Vec::new();
        for active in &state.active {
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
                preferred: preferred.clone(),
                effective: effective
                    .as_ref()
                    .map(|active| active.loaded.declaration.name.clone()),
            },
            effective,
        )
    }
}

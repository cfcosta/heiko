//! Bounded projection and revision-bound actions for Luau package overview,
//! reach changes, and individual test results (#371).

use serde::{Deserialize, Serialize};

/// Trusted native slot that hosts `declaration.settings` for a plugin entry.
pub const SETTINGS_SLOT: &str = "native/plugin-details-settings";

pub const MAX_PACKAGES: usize = 256;
pub const MAX_TESTS: usize = 256;
pub const MAX_ITEMS: usize = 64;

pub const LUAU_TYPES: &str = include_str!("../luau_types/plugin_details.luau");

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StandingKind {
    Active,
    Waiting,
    Failing,
    Broken,
    Disabled,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TestRow {
    pub id: String,
    pub file: String,
    pub name: String,
    pub passed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub expanded: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackageSummary {
    pub id: String,
    pub revision: String,
    pub name: String,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub standing: StandingKind,
    pub standing_label: String,
    pub keeps_earlier: bool,
    pub overrides_built_in: bool,
    pub built_in: bool,
    pub passed_tests: usize,
    pub failed_tests: usize,
    pub total_tests: usize,
    #[serde(default)]
    pub grown: Vec<String>,
    pub has_approval: bool,
}

impl PackageSummary {
    /// Returns true only when the package is active and has at least one test
    /// with zero failures. Empty suites or failing tests are never verified.
    pub fn is_verified(&self) -> bool {
        self.standing == StandingKind::Active
            && self.total_tests > 0
            && self.failed_tests == 0
            && self.passed_tests == self.total_tests
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DetailView {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package: Option<PackageSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub broken_error: Option<String>,
    #[serde(default)]
    pub steps_in: Vec<String>,
    #[serde(default)]
    pub reaches: Vec<String>,
    #[serde(default)]
    pub tests: Vec<TestRow>,
    pub has_settings_slot: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub missing_entry: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub revision: String,
    pub repo_label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overview_error: Option<String>,
    pub total: usize,
    pub active_count: usize,
    pub waiting_count: usize,
    pub failing_count: usize,
    pub disabled_count: usize,
    #[serde(default)]
    pub packages: Vec<PackageSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<DetailView>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    OpenPackage { id: String },
    BackToOverview {},
    ToggleTest { id: String },
    SetEnabled { id: String, enabled: bool },
    ForkBuiltIn { id: String },
    RevertBuiltIn { id: String },
    Approve { id: String },
    WritePlugin {},
}

impl View {
    fn find_package(&self, id: &str) -> Option<&PackageSummary> {
        self.detail
            .as_ref()
            .and_then(|detail| detail.package.as_ref())
            .filter(|package| package.id == id)
            .or_else(|| self.packages.iter().find(|package| package.id == id))
    }

    pub fn bind(&self, action: Action) -> Option<Binding> {
        let revision = match &action {
            Action::OpenPackage { id } => {
                let package =
                    self.packages.iter().find(|entry| entry.id == *id)?;
                package.revision.clone()
            }
            Action::BackToOverview {} => {
                self.detail.as_ref()?;
                self.revision.clone()
            }
            Action::ToggleTest { id } => {
                let detail = self.detail.as_ref()?;
                detail.tests.iter().find(|test| test.id == *id)?;
                self.revision.clone()
            }
            Action::SetEnabled { id, enabled } => {
                let package = self.find_package(id)?;
                let is_disabled = package.standing == StandingKind::Disabled;
                if is_disabled != *enabled {
                    return None;
                }
                package.revision.clone()
            }
            Action::ForkBuiltIn { id } => {
                let package = self.find_package(id)?;
                if !package.built_in || package.overrides_built_in {
                    return None;
                }
                package.revision.clone()
            }
            Action::RevertBuiltIn { id } => {
                let package = self.find_package(id)?;
                if !package.overrides_built_in {
                    return None;
                }
                package.revision.clone()
            }
            Action::Approve { id } => {
                let detail = self.detail.as_ref()?;
                let package = detail.package.as_ref()?;
                if package.id != *id
                    || package.standing != StandingKind::Waiting
                    || !package.has_approval
                {
                    return None;
                }
                package.revision.clone()
            }
            Action::WritePlugin {} => {
                if self.detail.is_some() {
                    return None;
                }
                self.revision.clone()
            }
        };
        Some(Binding::new(revision, action))
    }
}

crate::common::impl_bound_slice!(View, Action);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_kit::assert_bind_admits_and_rejects_stale;

    fn sample_package(
        id: &str,
        standing: StandingKind,
        passed: usize,
        failed: usize,
    ) -> PackageSummary {
        PackageSummary {
            id: id.into(),
            revision: format!("rev-{id}"),
            name: "alpha".into(),
            description: "Sample package".into(),
            version: Some("1.0.0".into()),
            standing,
            standing_label: "active".into(),
            keeps_earlier: false,
            overrides_built_in: false,
            built_in: true,
            passed_tests: passed,
            failed_tests: failed,
            total_tests: passed + failed,
            grown: Vec::new(),
            has_approval: standing == StandingKind::Waiting,
        }
    }

    #[test]
    fn verified_requires_active_non_empty_and_zero_failures() {
        assert!(sample_package("a", StandingKind::Active, 3, 0).is_verified());
        assert!(!sample_package("b", StandingKind::Active, 0, 0).is_verified());
        assert!(!sample_package("c", StandingKind::Active, 2, 1).is_verified());
        assert!(
            !sample_package("d", StandingKind::Failing, 0, 1).is_verified()
        );
        assert!(
            !sample_package("e", StandingKind::Waiting, 3, 0).is_verified()
        );
        assert!(
            !sample_package("f", StandingKind::Disabled, 3, 0).is_verified()
        );
    }

    #[test]
    fn bind_enforces_state_and_revision_invariants() {
        let pkg = sample_package("pkg-1", StandingKind::Active, 1, 1);
        let view = View {
            revision: "view-rev-1".into(),
            repo_label: "heiko-plugins".into(),
            overview_error: None,
            total: 1,
            active_count: 1,
            waiting_count: 0,
            failing_count: 0,
            disabled_count: 0,
            packages: vec![pkg.clone()],
            detail: Some(DetailView {
                package: Some(pkg),
                broken_error: None,
                steps_in: vec!["as a run starts".into()],
                reaches: vec!["the `read` tool".into()],
                tests: vec![TestRow {
                    id: "test-1".into(),
                    file: "tests/basic.luau".into(),
                    name: "handles input".into(),
                    passed: false,
                    error: Some("assertion failed".into()),
                    expanded: false,
                }],
                has_settings_slot: false,
                missing_entry: None,
            }),
        };

        assert!(view.bind(Action::BackToOverview {}).is_some());
        assert!(view.bind(Action::WritePlugin {}).is_none());
        assert!(
            view.bind(Action::ToggleTest {
                id: "test-1".into()
            })
            .is_some()
        );
        assert!(
            view.bind(Action::ToggleTest {
                id: "unknown".into()
            })
            .is_none()
        );
        assert!(
            view.bind(Action::SetEnabled {
                id: "pkg-1".into(),
                enabled: false,
            })
            .is_some()
        );
        assert!(
            view.bind(Action::SetEnabled {
                id: "pkg-1".into(),
                enabled: true,
            })
            .is_none()
        );
        assert!(
            view.bind(Action::ForkBuiltIn { id: "pkg-1".into() })
                .is_some()
        );
        assert!(
            view.bind(Action::RevertBuiltIn { id: "pkg-1".into() })
                .is_none()
        );

        assert_bind_admits_and_rejects_stale(
            &view,
            Action::OpenPackage { id: "pkg-1".into() },
            "rev-pkg-1",
        );
    }
}

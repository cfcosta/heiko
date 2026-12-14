//! Bounded projection and revision-bound actions for Luau package overview,
//! reach changes, and individual test results (#371).

use serde::{Deserialize, Serialize};

/// Trusted native slot that pins `Allow` to the exact `(plugin, digest, grown)`.
pub const APPROVAL_SLOT: &str = "native/plugin-details-approval";

/// Trusted native slot that hosts `declaration.settings` for a plugin entry.
pub const SETTINGS_SLOT: &str = "native/plugin-details-settings";

pub const MAX_PACKAGES: usize = 256;
pub const MAX_TESTS: usize = 256;
pub const MAX_ITEMS: usize = 64;

pub const LUAU_TYPES: &str = concat!(
    "export type PluginStandingKind = \"active\" | \"waiting\" | \"failing\" | \"broken\" | \"disabled\"\n",
    "export type PluginTestRow = {\n",
    "    read id: string,\n",
    "    read file: string,\n",
    "    read name: string,\n",
    "    read passed: boolean,\n",
    "    read error: string?,\n",
    "    read expanded: boolean,\n",
    "}\n",
    "export type PluginPackageSummary = {\n",
    "    read id: string,\n",
    "    read revision: string,\n",
    "    read name: string,\n",
    "    read description: string,\n",
    "    read version: string?,\n",
    "    read standing: PluginStandingKind,\n",
    "    read standing_label: string,\n",
    "    read keeps_earlier: boolean,\n",
    "    read overrides_built_in: boolean,\n",
    "    read built_in: boolean,\n",
    "    read passed_tests: number,\n",
    "    read failed_tests: number,\n",
    "    read total_tests: number,\n",
    "    read grown: { string },\n",
    "    read has_approval: boolean,\n",
    "}\n",
    "export type PluginDetailView = {\n",
    "    read package: PluginPackageSummary?,\n",
    "    read broken_error: string?,\n",
    "    read steps_in: { string },\n",
    "    read reaches: { string },\n",
    "    read tests: { PluginTestRow },\n",
    "    read has_settings_slot: boolean,\n",
    "    read has_approval_slot: boolean,\n",
    "    read missing_entry: string?,\n",
    "}\n",
    "export type PluginDetails = {\n",
    "    read revision: string,\n",
    "    read repo_label: string,\n",
    "    read overview_error: string?,\n",
    "    read total: number,\n",
    "    read active_count: number,\n",
    "    read waiting_count: number,\n",
    "    read failing_count: number,\n",
    "    read disabled_count: number,\n",
    "    read packages: { PluginPackageSummary },\n",
    "    read detail: PluginDetailView?,\n",
    "}\n",
    "export type PluginDetailsAction =\n",
    "    | { read kind: \"open_package\", read id: string }\n",
    "    | { read kind: \"back_to_overview\" }\n",
    "    | { read kind: \"toggle_test\", read id: string }\n",
    "    | { read kind: \"set_enabled\", read id: string, read enabled: boolean }\n",
    "    | { read kind: \"fork_built_in\", read id: string }\n",
    "    | { read kind: \"revert_built_in\", read id: string }\n",
    "    | { read kind: \"write_plugin\" }\n",
);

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
    pub has_approval_slot: bool,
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
    WritePlugin {},
}

pub type Binding = crate::RevisionBinding<Action>;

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
            Action::WritePlugin {} => {
                if self.detail.is_some() {
                    return None;
                }
                self.revision.clone()
            }
        };
        Some(Binding { action, revision })
    }

    pub fn admits(&self, binding: &Binding) -> bool {
        self.bind(binding.action.clone()).as_ref() == Some(binding)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
                has_approval_slot: false,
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

        let binding = view
            .bind(Action::OpenPackage { id: "pkg-1".into() })
            .unwrap();
        assert!(view.admits(&binding));
        let stale = Binding {
            revision: "stale-rev".into(),
            ..binding
        };
        assert!(!view.admits(&stale));
    }
}

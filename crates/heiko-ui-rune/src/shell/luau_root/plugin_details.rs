//! Projects Luau package overview, reach changes, individual test results,
//! and trusted native approval/settings slots (#371).

use std::collections::{BTreeMap, BTreeSet};

use heiko_ui_client::plugin_details::{
    Action,
    Binding,
    DetailView,
    MAX_ITEMS,
    MAX_PACKAGES,
    MAX_TESTS,
    PackageSummary,
    StandingKind,
    TestRow,
    View,
};
use heiko_ui_kit_rune::{
    pieces::{self, BtnKind, BtnSize},
    theme::{Type, sp, text_style},
};
use heiko_ui_plugin::{ENTRY, tree::Node};
use heiko_ui_state::{
    plugins::Origin,
    route::Route,
    workspace::{WorkspaceEvent, headless::HeadlessWorkspace},
};
use rune::{El, col, row, text};
use serde_json::{Value, json};

use super::{
    ContentFrame,
    canonical_digest as digest,
    display_capped as capped,
    scoped_plugin::{Mounted, Scope},
};
use crate::{
    RuneShellState,
    plugins,
    screens::{local_plugin_page, plugin_page_width},
};

pub(super) const APPROVAL_SLOT: &str =
    heiko_ui_client::plugin_details::APPROVAL_SLOT;
pub(super) const SETTINGS_SLOT: &str =
    heiko_ui_client::plugin_details::SETTINGS_SLOT;
pub(super) const FETCH_PREFIX: &str = "heiko-plugin-details-settings/";

const MANAGER: &str = "heiko-luau-plugins";
const PAGE: &str = "luau-plugins";
const REPO_LABEL: &str = "heiko-plugins";
const PACKAGE_ID_PARAM: &str = "package_id";
const MAX_EXPANDED_TESTS: usize = 256;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ApprovalTarget {
    pub(super) plugin: String,
    pub(super) digest: String,
    pub(super) grown: Vec<String>,
    pub(super) keeps_earlier: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PackageTarget {
    name: String,
    duplicate_name: bool,
}

#[derive(PartialEq)]
struct SettingsChild {
    provider: &'static str,
    tree: Node,
    params: BTreeMap<String, String>,
}

#[derive(PartialEq)]
pub(super) struct PluginDetails {
    pub(super) view: View,
    scope: Scope,
    packages: BTreeMap<String, PackageTarget>,
    approval: Option<ApprovalTarget>,
    settings: Option<SettingsChild>,
}

impl PluginDetails {
    pub(super) fn capture(
        state: &RuneShellState,
        workspace: &HeadlessWorkspace,
        expanded_tests: &BTreeSet<String>,
    ) -> Option<Self> {
        let Route::Plugin {
            plugin,
            page,
            params,
        } = workspace.route()
        else {
            return None;
        };
        if plugin != MANAGER || page != PAGE || params.contains_key("page") {
            return None;
        }

        let managed = workspace
            .synced
            .catalog
            .plugin_data
            .get(MANAGER)
            .map(|value| value.json());
        let raw_entries = managed
            .and_then(|data| data.get("plugins"))
            .and_then(Value::as_array);

        let requested_entry = params.get(ENTRY).map(String::as_str);
        let requested_id = params.get(PACKAGE_ID_PARAM).map(String::as_str);

        // If the requested entry draws its own custom `app.page`, leave it on
        // the existing plugin page path rather than replacing it with details.
        if let Some(entry_name) = requested_entry
            && let Some(entries) = raw_entries
            && let Some(found) = entries.iter().find(|entry| {
                entry.get("name").and_then(Value::as_str) == Some(entry_name)
                    && requested_id
                        .is_none_or(|wanted| entry_id(entry) == wanted)
            })
            && found
                .get("app")
                .and_then(|app| app.get("page"))
                .is_some_and(|page| !page.is_null())
        {
            return None;
        }

        let overview_error = managed
            .and_then(|data| data.get("error"))
            .and_then(Value::as_str)
            .filter(|err| !err.trim().is_empty())
            .map(|err| sanitize_diagnostic(err, 240));

        let mut name_counts: BTreeMap<String, usize> = BTreeMap::new();
        if let Some(entries) = raw_entries {
            for entry in entries.iter().take(MAX_PACKAGES) {
                if let Some(name) = entry.get("name").and_then(Value::as_str) {
                    *name_counts.entry(name.to_owned()).or_insert(0) += 1;
                }
            }
        }

        let mut packages = Vec::new();
        let mut targets = BTreeMap::new();
        let mut active_count = 0usize;
        let mut waiting_count = 0usize;
        let mut failing_count = 0usize;
        let mut disabled_count = 0usize;

        let mut matched_raw: Option<(&Value, PackageSummary)> = None;

        if let Some(entries) = raw_entries {
            for entry in entries.iter().take(MAX_PACKAGES) {
                let Some(summary) = project_summary(entry) else {
                    continue;
                };
                match summary.standing {
                    StandingKind::Active => active_count += 1,
                    StandingKind::Waiting => waiting_count += 1,
                    StandingKind::Failing | StandingKind::Broken => {
                        failing_count += 1;
                    }
                    StandingKind::Disabled => disabled_count += 1,
                }
                let duplicate_name =
                    name_counts.get(&summary.name).copied().unwrap_or(0) > 1;
                targets.insert(
                    summary.id.clone(),
                    PackageTarget {
                        name: summary.name.clone(),
                        duplicate_name,
                    },
                );
                if let Some(entry_name) = requested_entry
                    && matched_raw.is_none()
                    && summary.name == entry_name
                    && requested_id.is_none_or(|wanted| summary.id == wanted)
                {
                    matched_raw = Some((entry, summary.clone()));
                }
                packages.push(summary);
            }
        }

        let mut approval = None;
        let mut settings = None;
        let detail = if let Some(entry_name) = requested_entry {
            if let Some((raw, summary)) = matched_raw {
                let broken_error = raw
                    .get("standing")
                    .and_then(|standing| {
                        (standing.get("state").and_then(Value::as_str)
                            == Some("broken"))
                        .then(|| standing.get("error").and_then(Value::as_str))
                        .flatten()
                    })
                    .filter(|err| !err.trim().is_empty())
                    .map(|err| sanitize_diagnostic(err, 320));

                let declaration = raw.get("declaration");
                let steps_in =
                    declaration.map(steps_in_from_json).unwrap_or_default();
                let reaches = declaration
                    .map(|decl| reaches_from_json(decl, &summary.name))
                    .unwrap_or_default();

                let tests = raw
                    .get("tests")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .take(MAX_TESTS)
                    .enumerate()
                    .map(|(index, test)| {
                        let raw_file = test
                            .get("file")
                            .and_then(Value::as_str)
                            .unwrap_or_default();
                        let file = sanitize_test_file(raw_file);
                        let name = capped(
                            test.get("name")
                                .and_then(Value::as_str)
                                .unwrap_or_default(),
                            160,
                        );
                        let passed = test
                            .get("passed")
                            .and_then(Value::as_bool)
                            .unwrap_or(false);
                        let error = test
                            .get("error")
                            .and_then(Value::as_str)
                            .filter(|err| !err.trim().is_empty())
                            .map(|err| sanitize_diagnostic(err, 320));
                        let id = digest((&summary.id, index, &file, &name));
                        TestRow {
                            expanded: expanded_tests.contains(&id),
                            id,
                            file,
                            name,
                            passed,
                            error,
                        }
                    })
                    .collect::<Vec<_>>();

                let raw_digest = raw
                    .get("approval_digest")
                    .and_then(Value::as_str)
                    .filter(|d| !d.is_empty());
                if summary.standing == StandingKind::Waiting
                    && let Some(approval_digest) = raw_digest
                {
                    let raw_grown = raw
                        .get("standing")
                        .and_then(|s| s.get("grown"))
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(|v| v.as_str().map(str::to_owned))
                        .collect::<Vec<_>>();
                    approval = Some(ApprovalTarget {
                        plugin: summary.name.clone(),
                        digest: approval_digest.to_owned(),
                        grown: raw_grown,
                        keeps_earlier: summary.keeps_earlier,
                    });
                }

                let declares_settings = declaration
                    .and_then(|decl| decl.get("settings"))
                    .is_some_and(|val| !val.is_null());
                if declares_settings {
                    let mut settings_params = params.clone();
                    settings_params
                        .insert(ENTRY.to_owned(), summary.name.clone());
                    if let Some((provider, _, Some((tree, _)))) =
                        local_plugin_page(
                            state,
                            MANAGER,
                            "settings",
                            &settings_params,
                        )
                    {
                        settings = Some(SettingsChild {
                            provider,
                            tree,
                            params: settings_params,
                        });
                    }
                }

                Some(DetailView {
                    package: Some(summary),
                    broken_error,
                    steps_in,
                    reaches,
                    tests,
                    has_settings_slot: settings.is_some(),
                    has_approval_slot: approval.is_some(),
                    missing_entry: None,
                })
            } else {
                Some(DetailView {
                    package: None,
                    broken_error: None,
                    steps_in: Vec::new(),
                    reaches: Vec::new(),
                    tests: Vec::new(),
                    has_settings_slot: false,
                    has_approval_slot: false,
                    missing_entry: Some(capped(entry_name, 128)),
                })
            }
        } else {
            None
        };

        let total = packages.len();
        let revision = digest((
            REPO_LABEL,
            &overview_error,
            &packages,
            &detail,
            requested_entry,
            requested_id,
        ));
        let project = workspace
            .active_project_id()
            .as_ref()
            .map(|id| id.as_str().to_owned());
        let scope =
            Scope::new(state, workspace.route().clone(), project.as_deref());

        Some(Self {
            view: View {
                revision,
                repo_label: REPO_LABEL.to_owned(),
                overview_error,
                total,
                active_count,
                waiting_count,
                failing_count,
                disabled_count,
                packages,
                detail,
            },
            scope,
            packages: targets,
            approval,
            settings,
        })
    }

    pub(super) fn admits(&self, binding: &Binding) -> bool {
        self.view.admits(binding)
    }

    pub(super) fn has_settings_slot(&self) -> bool {
        self.settings.is_some()
    }

    pub(super) fn has_approval_slot(&self) -> bool {
        self.approval.is_some()
    }

    #[cfg(test)]
    pub(super) fn approval_target(&self) -> Option<&ApprovalTarget> {
        self.approval.as_ref()
    }

    pub(super) fn mount_settings(
        &self,
        state: &RuneShellState,
        installation: u64,
    ) -> Option<Mounted> {
        let settings = self.settings.as_ref()?;
        Mounted::new(
            state,
            self.scope.clone(),
            settings.provider,
            installation,
            FETCH_PREFIX,
        )
    }

    pub(super) fn matches_settings(&self, mounted: &Mounted) -> bool {
        self.settings
            .as_ref()
            .is_some_and(|child| mounted.matches(&self.scope, child.provider))
    }

    pub(super) fn draw_approval(&self, frame: &ContentFrame<'_>) -> Option<El> {
        let approval = self.approval.as_ref()?;
        let expected = approval.clone();
        let reaches_text = if approval.grown.is_empty() {
            "This build is waiting for your approval.".to_owned()
        } else {
            let safe_grown = approval
                .grown
                .iter()
                .map(|item| sanitize_reach_text(item))
                .collect::<Vec<_>>()
                .join(", ");
            format!("Its new version wants {safe_grown}.")
        };

        let mut card = col()
            .key("plugin-details-approval-card")
            .w_full()
            .min_w(0.0)
            .gap(sp(1.5))
            .child(
                text(&reaches_text)
                    .font(text_style(Type::BODY))
                    .color(frame.theme.text),
            );

        if approval.keeps_earlier {
            card = card.child(
                text("Runs keep the version before.")
                    .font(text_style(Type::CAPTION))
                    .color(frame.theme.muted),
            );
        }

        let allow_btn =
            pieces::btn("Allow", BtnKind::Primary, BtnSize::Small, frame.theme)
                .key("plugin-details-allow")
                .on_press(move |state: &mut RuneShellState| {
                    approve_if_current(state, &expected);
                });

        card = card.child(row().child(allow_btn));
        Some(card)
    }

    pub(super) fn draw_settings(
        &self,
        state: &RuneShellState,
        frame: &ContentFrame<'_>,
        mounted: Option<&Mounted>,
    ) -> Option<El> {
        let settings = self.settings.as_ref()?;
        let mounted = mounted?;
        let body = plugins::plugin_tree_scoped(
            state,
            settings.provider,
            mounted.key(),
            &settings.tree,
            Origin {
                run: None,
                params: settings.params.clone(),
            },
            plugin_page_width(state, frame.layout, true),
            Some(frame.mount_modal),
            mounted.tree_scope(),
        );
        Some(
            col()
                .key("plugin-details-settings-child")
                .w_full()
                .min_w(0.0)
                .child(body),
        )
    }

    pub(super) fn apply(
        self,
        state: &mut RuneShellState,
        binding: &Binding,
        expanded_tests: &mut BTreeSet<String>,
    ) {
        if !self.admits(binding) {
            return;
        }
        match &binding.action {
            Action::OpenPackage { id } => {
                let Some(target) = self.packages.get(id) else {
                    return;
                };
                let mut params = BTreeMap::new();
                params.insert(ENTRY.to_owned(), target.name.clone());
                if target.duplicate_name {
                    params.insert(PACKAGE_ID_PARAM.to_owned(), id.clone());
                }
                state.navigate_workspace(Route::Plugin {
                    plugin: MANAGER.to_owned(),
                    page: PAGE.to_owned(),
                    params,
                });
            }
            Action::BackToOverview {} => {
                state.navigate_workspace(Route::Plugin {
                    plugin: MANAGER.to_owned(),
                    page: PAGE.to_owned(),
                    params: BTreeMap::new(),
                });
            }
            Action::ToggleTest { id } => {
                if !expanded_tests.remove(id) {
                    if expanded_tests.len() >= MAX_EXPANDED_TESTS {
                        expanded_tests.clear();
                    }
                    expanded_tests.insert(id.clone());
                }
            }
            Action::SetEnabled { id, enabled } => {
                let Some(target) = self.packages.get(id) else {
                    return;
                };
                state.pending_workspace_events.push(
                    WorkspaceEvent::PluginAct {
                        plugin: MANAGER.to_owned(),
                        action: json!({
                            "act": "set_enabled",
                            "plugin": target.name,
                            "enabled": enabled,
                        }),
                        asker: None,
                        setup_scope: None,
                        request: None,
                    },
                );
            }
            Action::ForkBuiltIn { id } => {
                let Some(target) = self.packages.get(id) else {
                    return;
                };
                state.pending_workspace_events.push(
                    WorkspaceEvent::PluginAct {
                        plugin: MANAGER.to_owned(),
                        action: json!({
                            "act": "fork_built_in",
                            "plugin": target.name,
                        }),
                        asker: None,
                        setup_scope: None,
                        request: None,
                    },
                );
            }
            Action::RevertBuiltIn { id } => {
                let Some(target) = self.packages.get(id) else {
                    return;
                };
                state.pending_workspace_events.push(
                    WorkspaceEvent::PluginAct {
                        plugin: MANAGER.to_owned(),
                        action: json!({
                            "act": "revert_built_in",
                            "plugin": target.name,
                        }),
                        asker: None,
                        setup_scope: None,
                        request: None,
                    },
                );
            }
            Action::WritePlugin {} => {
                state.put_plugin_composer_text("/plugin ".to_owned());
            }
        }
    }
}

/// Emits `Allow` ONLY if the live catalog still has the exact same waiting
/// `(plugin, digest, grown)` on the current plugin detail route. Swapping the
/// candidate while approval is open invalidates the grant so changed reach is
/// never implicitly accepted.
pub(super) fn approve_if_current(
    state: &mut RuneShellState,
    expected: &ApprovalTarget,
) -> bool {
    let matches_live = state.with_workspace(|workspace| {
        let Route::Plugin {
            plugin,
            page,
            params,
        } = workspace.route()
        else {
            return false;
        };
        if plugin != MANAGER
            || page != PAGE
            || params.contains_key("page")
            || params.get(ENTRY).map(String::as_str)
                != Some(expected.plugin.as_str())
        {
            return false;
        }
        let requested_id = params.get(PACKAGE_ID_PARAM).map(String::as_str);
        let Some(entries) = workspace
            .synced
            .catalog
            .plugin_data
            .get(MANAGER)
            .and_then(|value| value.json().get("plugins"))
            .and_then(Value::as_array)
        else {
            return false;
        };
        entries.iter().any(|entry| {
            let name_ok = entry.get("name").and_then(Value::as_str)
                == Some(expected.plugin.as_str());
            let id_ok =
                requested_id.is_none_or(|wanted| entry_id(entry) == wanted);
            let digest_ok =
                entry.get("approval_digest").and_then(Value::as_str)
                    == Some(expected.digest.as_str());
            let standing = entry.get("standing");
            let waiting_ok = standing
                .and_then(|s| s.get("state"))
                .and_then(Value::as_str)
                == Some("waiting");
            let live_grown: Vec<String> = standing
                .and_then(|s| s.get("grown"))
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect();
            name_ok
                && id_ok
                && digest_ok
                && waiting_ok
                && live_grown == expected.grown
        })
    });
    if !matches_live {
        return false;
    }
    state
        .pending_workspace_events
        .push(WorkspaceEvent::PluginAct {
            plugin: MANAGER.to_owned(),
            action: json!({
                "act": "allow",
                "plugin": expected.plugin,
                "digest": expected.digest,
                "grown": expected.grown,
            }),
            asker: None,
            setup_scope: None,
            request: None,
        });
    true
}

fn entry_id(entry: &Value) -> String {
    let name = entry
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let version = entry
        .get("version")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let approval_digest = entry
        .get("approval_digest")
        .and_then(Value::as_str)
        .unwrap_or_default();
    digest((name, version, approval_digest))
}

fn project_summary(entry: &Value) -> Option<PackageSummary> {
    let name = entry.get("name")?.as_str()?.trim();
    if name.is_empty() {
        return None;
    }
    let description = sanitize_diagnostic(
        entry
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or_default(),
        180,
    );
    let version = entry
        .get("version")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(|v| capped(v, 64));
    let approval_digest = entry
        .get("approval_digest")
        .and_then(Value::as_str)
        .filter(|d| !d.is_empty());

    let standing_obj = entry.get("standing");
    let standing = match standing_obj
        .and_then(|s| s.get("state"))
        .and_then(Value::as_str)
    {
        Some("active") => StandingKind::Active,
        Some("waiting") => StandingKind::Waiting,
        Some("failing") => StandingKind::Failing,
        Some("broken") => StandingKind::Broken,
        Some("disabled") => StandingKind::Disabled,
        _ => StandingKind::Broken,
    };
    let standing_label = standing_label(standing).to_owned();

    let grown = if standing == StandingKind::Waiting {
        standing_obj
            .and_then(|s| s.get("grown"))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .take(MAX_ITEMS)
            .filter_map(Value::as_str)
            .map(sanitize_reach_text)
            .collect()
    } else {
        Vec::new()
    };

    let keeps_earlier = entry
        .get("keeps_earlier")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let built_in = entry
        .get("built_in")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let overrides_built_in = entry
        .get("overrides_built_in")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let tests = entry
        .get("tests")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let total_tests = tests.len();
    let passed_tests = tests
        .iter()
        .filter(|t| t.get("passed").and_then(Value::as_bool).unwrap_or(false))
        .count();
    let failed_tests = total_tests.saturating_sub(passed_tests);

    let id = entry_id(entry);
    let has_approval =
        standing == StandingKind::Waiting && approval_digest.is_some();
    let revision = digest((
        &id,
        name,
        &description,
        &version,
        standing,
        keeps_earlier,
        overrides_built_in,
        built_in,
        passed_tests,
        failed_tests,
        &grown,
        has_approval,
    ));

    Some(PackageSummary {
        id,
        revision,
        name: capped(name, 128),
        description,
        version,
        standing,
        standing_label,
        keeps_earlier,
        overrides_built_in,
        built_in,
        passed_tests,
        failed_tests,
        total_tests,
        grown,
        has_approval,
    })
}

fn standing_label(standing: StandingKind) -> &'static str {
    match standing {
        StandingKind::Active => "active",
        StandingKind::Waiting => "waiting for you",
        StandingKind::Failing => "tests failing",
        StandingKind::Broken => "does not load",
        StandingKind::Disabled => "disabled",
    }
}

fn steps_in_from_json(declaration: &Value) -> Vec<String> {
    let mut seams = Vec::new();
    if let Some(tools) = declaration.get("tools").and_then(Value::as_array) {
        for tool in tools {
            if let Some(name) = tool.get("name").and_then(Value::as_str) {
                seams.push(format!("the {} tool", capped(name, 80)));
            }
        }
    }
    if let Some(hooks) = declaration.get("hooks").and_then(Value::as_object) {
        for (field, label) in [
            ("start", "as a run starts"),
            ("before_tool", "before each call"),
            ("before_request", "before each model request"),
            ("after_tool_result", "after each tool result"),
            ("rewrite_context", "rewriting context"),
            ("rewritten", "after context is rewritten"),
            ("before_stop", "before a run stops"),
            ("turn_end", "as a turn ends"),
            ("on_event", "on run events"),
            ("run_end", "as a run ends"),
            ("view", "in the run's view"),
            ("app", "across the app"),
            ("models", "on the Models screen"),
            ("recover", "on startup recovery"),
        ] {
            if hooks.get(field).and_then(Value::as_bool).unwrap_or(false) {
                seams.push(label.to_owned());
            }
        }
    }
    if let Some(commands) =
        declaration.get("commands").and_then(Value::as_array)
    {
        for cmd in commands {
            if let Some(name) = cmd.get("name").and_then(Value::as_str) {
                seams.push(format!("the /{} command", capped(name, 80)));
            }
        }
    }
    if declaration
        .get("listed_commands")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        seams.push("listing slash commands".to_owned());
    }
    if let Some(jobs) = declaration.get("jobs").and_then(Value::as_array) {
        for job in jobs {
            if let Some(name) = job.get("name").and_then(Value::as_str) {
                seams.push(format!("the {} job", capped(name, 80)));
            }
        }
    }
    if let Some(fills) = declaration.get("fills").and_then(Value::as_array) {
        for slot in fills.iter().filter_map(Value::as_str) {
            seams.push(format!("filling {}", capped(slot, 80)));
        }
    }
    if let Some(keys) = declaration.get("keys").and_then(Value::as_object) {
        for key in keys.keys() {
            seams.push(format!("the {} key", capped(key, 40)));
        }
    }
    seams.truncate(MAX_ITEMS);
    seams
}

fn reaches_from_json(declaration: &Value, plugin: &str) -> Vec<String> {
    let Some(uses) = declaration.get("uses").and_then(Value::as_object) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    if let Some(tools) = uses.get("tools").and_then(Value::as_array) {
        for tool in tools.iter().filter_map(Value::as_str) {
            out.push(format!("the `{}` tool", capped(tool, 80)));
        }
    }
    if uses
        .get("archive")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        out.push("files of what it cuts".into());
    }
    if uses.get("decide").and_then(Value::as_bool).unwrap_or(false) {
        out.push("The decider".into());
    }
    if uses.get("infer").and_then(Value::as_bool).unwrap_or(false) {
        out.push("`infer`".into());
    }
    if uses.get("store").and_then(Value::as_bool).unwrap_or(false) {
        out.push("a store of its own".into());
    }
    if uses
        .get("transcript")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        out.push("reading the run's conversation".into());
    }
    if let Some(files) = uses.get("files").and_then(Value::as_array) {
        for folder in files.iter().filter_map(Value::as_str) {
            out.push(folder_words(folder));
        }
    }
    if let Some(writes) = uses.get("writes").and_then(Value::as_array) {
        for folder in writes.iter().filter_map(Value::as_str) {
            if !is_own_folder(plugin, folder) {
                out.push(
                    folder_words(folder).replacen("reading", "writing", 1),
                );
            }
        }
    }
    if uses.get("chats").and_then(Value::as_bool).unwrap_or(false) {
        out.push("waking chats".into());
    }
    if uses.get("agents").and_then(Value::as_bool).unwrap_or(false) {
        out.push("reaching autonomous agents".into());
    }
    if let Some(network) = uses.get("network").and_then(Value::as_array) {
        for host in network.iter().filter_map(Value::as_str) {
            out.push(format!("reaching `{}`", capped(host, 120)));
        }
    }
    if let Some(secrets) = uses.get("secrets").and_then(Value::as_array) {
        for secret in secrets.iter().filter_map(Value::as_str) {
            out.push(format!("the secret `{}`", capped(secret, 80)));
        }
    }
    out.truncate(MAX_ITEMS);
    out
}

fn is_own_folder(plugin: &str, folder: &str) -> bool {
    if plugin.is_empty()
        || folder
            .split(['/', '\\'])
            .any(|segment| matches!(segment, "." | ".."))
    {
        return false;
    }
    for own in [format!("data/{plugin}"), format!("repository/{plugin}")] {
        if folder == own
            || folder
                .strip_prefix(own.as_str())
                .is_some_and(|rest| rest.starts_with('/'))
        {
            return true;
        }
    }
    false
}

fn folder_words(folder: &str) -> String {
    let under = |root: &str| {
        folder
            .strip_prefix(root)
            .and_then(|rest| rest.strip_prefix('/'))
    };
    if folder == "workspace" {
        "reading the run's workspace".to_owned()
    } else if folder == "package" || under("package").is_some() {
        "reading its own package".to_owned()
    } else if folder == "skills" {
        "reading your skills folder".to_owned()
    } else if folder == "data" {
        "reading heiko's data folder".to_owned()
    } else if let Some(rest) = under("data") {
        format!("reading `{}` in heiko's data folder", capped(rest, 80))
    } else if folder == "repository" {
        "reading heiko's folder for the repository".to_owned()
    } else if let Some(rest) = under("repository") {
        format!(
            "reading `{}` in heiko's folder for the repository",
            capped(rest, 80)
        )
    } else if is_private_path(folder) {
        "reading files in [redacted-path]".to_owned()
    } else {
        format!("reading files in `{}`", capped(folder, 80))
    }
}

fn sanitize_test_file(raw: &str) -> String {
    let trimmed = raw.trim();
    if is_private_path(trimmed) {
        let base = trimmed
            .rsplit(['/', '\\'])
            .next()
            .filter(|part| !part.is_empty())
            .unwrap_or("[redacted-path]");
        return capped(base, 128);
    }
    capped(trimmed, 128)
}

fn sanitize_reach_text(raw: &str) -> String {
    sanitize_diagnostic(raw, 160)
}

fn is_private_path(token: &str) -> bool {
    let clean = token.trim_matches(|c: char| {
        matches!(
            c,
            '`' | '"' | '\'' | '(' | ')' | '[' | ']' | ',' | ';' | ':'
        )
    });
    clean.starts_with("/home/")
        || clean.starts_with("/Users/")
        || clean.starts_with("/root/")
        || clean.starts_with("/tmp/")
        || clean.starts_with("/var/")
        || clean.starts_with("/etc/")
        || clean.starts_with("/private/")
        || clean.starts_with("~/")
        || clean.starts_with("file://")
        || clean.starts_with("\\\\")
        || (clean.len() >= 3
            && clean.as_bytes()[0].is_ascii_alphabetic()
            && clean.as_bytes()[1] == b':'
            && matches!(clean.as_bytes()[2], b'\\' | b'/'))
}

fn looks_like_source_line(line: &str) -> bool {
    let trimmed = line.trim_start();
    trimmed.starts_with("```")
        || trimmed.starts_with("local ")
        || trimmed.starts_with("function ")
        || trimmed.starts_with("return heiko.plugin")
        || trimmed.starts_with("heiko.plugin")
        || trimmed.starts_with("require(")
        || trimmed == "end"
}

/// Strips embedded plugin source snippets and private host filesystem paths
/// from user-visible diagnostics.
pub(super) fn sanitize_diagnostic(raw: &str, max_len: usize) -> String {
    let mut kept_lines = Vec::new();
    let mut in_fence = false;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence || trimmed.is_empty() || looks_like_source_line(trimmed) {
            continue;
        }
        let cleaned = strip_luau_string_chunks(trimmed);
        let redacted = cleaned
            .split_whitespace()
            .map(|token| {
                if is_private_path(token) {
                    "[redacted-path]"
                } else {
                    token
                }
            })
            .collect::<Vec<_>>()
            .join(" ");
        if !redacted.is_empty() {
            kept_lines.push(redacted);
        }
    }
    let joined = kept_lines.join(" ");
    if joined.is_empty() && !raw.trim().is_empty() {
        return "Diagnostic details redacted.".to_owned();
    }
    capped(&joined, max_len)
}

fn strip_luau_string_chunks(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find("[string \"") {
        out.push_str(&rest[..start]);
        let after = &rest[start + "[string \"".len()..];
        if let Some(end) = after.find("\"]") {
            out.push_str("[plugin]");
            rest = &after[end + "\"]".len()..];
        } else {
            out.push_str("[plugin]");
            rest = "";
            break;
        }
    }
    out.push_str(rest);
    out
}

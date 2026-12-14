//! Projects the Plugins directory and resolves its exact actions.

use std::collections::{BTreeMap, BTreeSet};

use heiko_ui_client::{
    plan::{VirtualViewport, virtual_window},
    plugin_directory::{Action, Binding, Item, Row, View},
};
use heiko_ui_plugin::{Group, title::TitlePolicyChoice};
use heiko_ui_state::{
    plugins::registry,
    route::Route,
    workspace::headless::HeadlessWorkspace,
};

use super::{
    canonical_digest as digest,
    plugin_helpers::catalog_plugin_data_raw,
};
use crate::{
    PluginEntry,
    RuneShellState,
    ShellAction,
    bridge::{
        choose_luau_title_policy,
        choose_plugin_role,
        luau_title_policy,
        plugin_roles,
    },
};

fn plugin_directory_route(plugin: &PluginEntry) -> Option<Route> {
    if plugin.is_luau {
        Some(Route::Plugin {
            plugin: "heiko-luau-plugins".to_owned(),
            page: "luau-plugins".to_owned(),
            params: BTreeMap::from([(
                heiko_ui_plugin::ENTRY.to_owned(),
                plugin.name.clone(),
            )]),
        })
    } else {
        registry()
            .get(&plugin.name)
            .and_then(|entry| entry.pages().first().map(|page| page.name))
            .map(|page| Route::Plugin {
                plugin: plugin.name.clone(),
                page: page.to_owned(),
                params: Default::default(),
            })
    }
}

pub(super) const KEY: &str = "plugin-directory";
pub(super) const RELEASES: &str = "native/client-releases";
const MANAGER: &str = "heiko-luau-plugins";

struct Target {
    name: String,
    route: Option<Route>,
}

pub(super) struct Index {
    revision: String,
    rows: Vec<Row>,
    packages: BTreeMap<String, Target>,
    can_write: bool,
    built_in_count: usize,
    user_count: usize,
    compact: bool,
}

impl Index {
    pub(super) fn capture(
        state: &RuneShellState,
        workspace: &HeadlessWorkspace,
    ) -> Option<Self> {
        if !matches!(workspace.route(), Route::Plugins) {
            return None;
        }
        let catalog = &workspace.synced.catalog;
        let managed = catalog_plugin_data_raw(workspace, MANAGER);
        let builds = managed
            .and_then(|data| data.get("plugins")?.as_array())
            .into_iter()
            .flatten()
            .filter_map(|entry| {
                Some((
                    entry.get("name")?.as_str()?,
                    (
                        entry
                            .get("version")
                            .and_then(serde_json::Value::as_str),
                        entry
                            .get("approval_digest")
                            .and_then(serde_json::Value::as_str),
                        entry
                            .get("built_in")
                            .and_then(serde_json::Value::as_bool),
                        entry
                            .get("overrides_built_in")
                            .and_then(serde_json::Value::as_bool),
                    ),
                ))
            })
            .collect::<BTreeMap<_, _>>();

        let catalog_groups: BTreeMap<&str, Group> = catalog
            .built_in()
            .map(|plugin| (plugin.name.as_str(), plugin.group))
            .collect();

        let mut rows = role_rows(workspace);
        let mut packages = BTreeMap::new();
        let mut built_in_count = 0usize;
        let mut user_count = 0usize;
        let mut selected_assigned = false;

        let push_package =
            |plugin: &PluginEntry,
             group_label: Option<&str>,
             rows: &mut Vec<Row>,
             packages: &mut BTreeMap<String, Target>,
             built_in_count: &mut usize,
             user_count: &mut usize,
             selected_assigned: &mut bool| {
                let id = digest(("package", plugin.is_luau, &plugin.name));
                if packages.contains_key(&id) {
                    return;
                }
                let route = plugin_directory_route(plugin);
                let address =
                    route.as_ref().map(heiko_ui_client::route::Route::from);
                let build = plugin
                    .is_luau
                    .then(|| builds.get(plugin.name.as_str()))
                    .flatten();
                let revision = digest((
                    &id,
                    plugin.enabled,
                    &plugin.status_note,
                    &address,
                    build,
                ));
                let selected = !*selected_assigned;
                *selected_assigned = true;
                if plugin.is_luau {
                    *user_count += 1;
                } else {
                    *built_in_count += 1;
                }
                rows.push(Row {
                    id: id.clone(),
                    item: Item::Package {
                        name: plugin.name.chars().take(128).collect(),
                        description: plugin.summary.chars().take(150).collect(),
                        status: plugin
                            .status_note
                            .as_ref()
                            .map(|note| note.chars().take(100).collect()),
                        enabled: plugin.enabled,
                        can_open: route.is_some(),
                        can_toggle: plugin.is_luau,
                        selected,
                        group: group_label.map(str::to_owned),
                        revision,
                    },
                });
                packages.insert(
                    id,
                    Target {
                        name: plugin.name.clone(),
                        route,
                    },
                );
            };

        let rust_plugins: Vec<&PluginEntry> = state
            .plugins
            .iter()
            .filter(|plugin| !plugin.is_luau)
            .collect();
        let luau_plugins: Vec<&PluginEntry> = state
            .plugins
            .iter()
            .filter(|plugin| plugin.is_luau)
            .collect();
        let has_catalog_groups = rust_plugins
            .iter()
            .any(|plugin| catalog_groups.contains_key(plugin.name.as_str()));
        let show_groups = !rust_plugins.is_empty() && !luau_plugins.is_empty();

        if has_catalog_groups {
            for group in Group::ALL
                .into_iter()
                .filter(|group| *group != Group::Yours)
            {
                let members: Vec<&PluginEntry> = rust_plugins
                    .iter()
                    .copied()
                    .filter(|plugin| {
                        catalog_groups.get(plugin.name.as_str()) == Some(&group)
                    })
                    .collect();
                if members.is_empty() {
                    continue;
                }
                let label = group.label();
                rows.push(heading_row(label));
                for plugin in members {
                    push_package(
                        plugin,
                        Some(label),
                        &mut rows,
                        &mut packages,
                        &mut built_in_count,
                        &mut user_count,
                        &mut selected_assigned,
                    );
                }
            }
            let ungrouped: Vec<&PluginEntry> = rust_plugins
                .iter()
                .copied()
                .filter(|plugin| {
                    !catalog_groups.contains_key(plugin.name.as_str())
                })
                .collect();
            if !ungrouped.is_empty() {
                rows.push(heading_row("Built-in"));
                for plugin in ungrouped {
                    push_package(
                        plugin,
                        Some("Built-in"),
                        &mut rows,
                        &mut packages,
                        &mut built_in_count,
                        &mut user_count,
                        &mut selected_assigned,
                    );
                }
            }
        } else if !rust_plugins.is_empty() {
            if show_groups {
                rows.push(heading_row("Built-in"));
            }
            for plugin in rust_plugins {
                push_package(
                    plugin,
                    Some("Built-in"),
                    &mut rows,
                    &mut packages,
                    &mut built_in_count,
                    &mut user_count,
                    &mut selected_assigned,
                );
            }
        }

        if !luau_plugins.is_empty() {
            if show_groups || has_catalog_groups {
                rows.push(heading_row("Luau plugins"));
            }
            for plugin in luau_plugins {
                push_package(
                    plugin,
                    Some("Luau plugins"),
                    &mut rows,
                    &mut packages,
                    &mut built_in_count,
                    &mut user_count,
                    &mut selected_assigned,
                );
            }
        }

        if packages.is_empty() {
            rows.push(Row {
                id: "no-plugins".into(),
                item: Item::Message {
                    text: "No plugins".into(),
                },
            });
        }
        let mut ids = BTreeSet::new();
        rows.retain(|row| ids.insert(row.id.clone()));
        let revision =
            digest(rows.iter().map(|row| &row.id).collect::<Vec<_>>());
        let can_write = managed.is_some()
            || catalog.plugins.iter().any(|plugin| plugin.name == MANAGER);
        Some(Self {
            revision,
            rows,
            packages,
            can_write,
            built_in_count,
            user_count,
            compact: state.is_compact(),
        })
    }

    pub(super) fn view(&self, viewport: Option<&VirtualViewport>) -> View {
        let count = self.rows.len();
        let window =
            virtual_window(count, viewport, &self.revision, |anchor| {
                self.rows.iter().position(|row| row.id == anchor)
            });
        View {
            revision: self.revision.clone(),
            count,
            start: window.start,
            anchor_index: window.anchor_index,
            rows: self.rows[window.range].to_vec(),
            can_write: self.can_write,
            built_in_count: self.built_in_count,
            user_count: self.user_count,
            compact: self.compact,
        }
    }

    pub(super) fn apply(
        mut self,
        state: &mut RuneShellState,
        binding: Binding,
    ) {
        match binding.action {
            Action::Open { package } => {
                if let Some(route) = self
                    .packages
                    .remove(&package)
                    .and_then(|target| target.route)
                {
                    state.navigate_workspace(route);
                }
            }
            Action::SetEnabled { package, .. } => {
                if let Some(target) = self.packages.remove(&package) {
                    state.apply(ShellAction::TogglePlugin(target.name));
                }
            }
            Action::ChooseRole { slot, candidate } => {
                let now = heiko_ui_state::class_a::now_nanos();
                state.update_workspace(|workspace| {
                    (
                        (),
                        choose_plugin_role(workspace, &slot, &candidate, now)
                            .into_iter()
                            .collect(),
                    )
                });
            }
            Action::ChooseTitlePolicy { package } => {
                title(state, TitlePolicyChoice::Select { package })
            }
            Action::ResetTitlePolicy => title(state, TitlePolicyChoice::Reset),
            Action::Write => {
                state.put_plugin_composer_text("/plugin ".to_owned())
            }
        }
    }
}

fn role_rows(workspace: &HeadlessWorkspace) -> Vec<Row> {
    let roles = plugin_roles(workspace);
    let title_policy = luau_title_policy(workspace).filter(|policy| {
        !policy.candidates.is_empty() || policy.preferred.is_some()
    });
    let mut rows = Vec::new();
    if !roles.is_empty() || title_policy.is_some() {
        rows.push(heading_row("Roles"));
    }
    for role in roles {
        rows.push(Row {
            id: digest(("role-slot", &role.slot)),
            item: Item::Heading {
                label: role.slot.clone(),
            },
        });
        for candidate in role.candidates {
            rows.push(Row {
                id: digest(("role", &role.slot, &candidate)),
                item: Item::RoleChoice {
                    slot: role.slot.clone(),
                    preferred: role.preferred == candidate,
                    candidate,
                },
            });
        }
    }
    if let Some(policy) = title_policy {
        rows.push(heading_row("Luau title policy"));
        if policy.effective.is_none() {
            rows.push(Row {
                id: "title-policy-unavailable".into(),
                item: Item::Message {
                    text: "Preferred title policy is unavailable.".into(),
                },
            });
        }
        for package in policy.candidates {
            rows.push(Row {
                id: digest(("title-policy", &package)),
                item: Item::TitleChoice {
                    preferred: policy.effective.as_ref() == Some(&package),
                    package,
                },
            });
        }
        if policy.preferred.is_some() {
            rows.push(Row {
                id: "title-policy-reset".into(),
                item: Item::TitleReset,
            });
        }
    }
    rows
}

fn heading_row(label: &str) -> Row {
    Row {
        id: digest(("heading", label)),
        item: Item::Heading {
            label: label.into(),
        },
    }
}

fn title(state: &mut RuneShellState, choice: TitlePolicyChoice) {
    let effect = state.with_workspace(|workspace| {
        choose_luau_title_policy(workspace, &choice)
    });
    state.pending_workspace_events.extend(effect);
}

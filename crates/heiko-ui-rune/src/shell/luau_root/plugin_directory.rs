//! Projects the Plugins directory and resolves its exact actions.

use std::collections::{BTreeMap, BTreeSet};

use heiko_crdt::canonical::{hash_value, hex_encode};
use heiko_ui_client::{
    plan::{VirtualViewport, virtual_range},
    plugin_directory::{Action, Binding, Item, Row, View},
};
use heiko_ui_plugin::title::TitlePolicyChoice;
use heiko_ui_state::{route::Route, workspace::headless::HeadlessWorkspace};

use crate::{
    RuneShellState,
    ShellAction,
    bridge::{
        choose_luau_title_policy,
        choose_plugin_role,
        luau_title_policy,
        plugin_roles,
    },
    repos_plugins_screens::plugin_directory_route,
};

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
        let managed =
            catalog.plugin_data.get(MANAGER).map(|value| value.json());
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
                            .and_then(|version| version.as_str()),
                        entry
                            .get("approval_digest")
                            .and_then(|digest| digest.as_str()),
                        entry
                            .get("built_in")
                            .and_then(|built_in| built_in.as_bool()),
                        entry
                            .get("overrides_built_in")
                            .and_then(|override_| override_.as_bool()),
                    ),
                ))
            })
            .collect::<BTreeMap<_, _>>();

        let mut rows = role_rows(workspace);
        let mut packages = BTreeMap::new();
        let show_groups = state.plugins.iter().any(|plugin| plugin.is_luau)
            && state.plugins.iter().any(|plugin| !plugin.is_luau);
        for (is_luau, heading) in [(false, "Built-in"), (true, "Luau plugins")]
        {
            if show_groups {
                rows.push(heading_row(heading));
            }
            for plugin in state
                .plugins
                .iter()
                .filter(|plugin| plugin.is_luau == is_luau)
            {
                let id = digest(("package", plugin.is_luau, &plugin.name));
                if packages.contains_key(&id) {
                    continue;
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
        })
    }

    pub(super) fn view(&self, viewport: Option<&VirtualViewport>) -> View {
        let count = self.rows.len();
        let anchor_index = viewport
            .filter(|view| view.revision != self.revision)
            .and_then(|view| view.anchor.as_ref())
            .and_then(|anchor| {
                self.rows.iter().position(|row| row.id == anchor.0)
            });
        let range = virtual_range(count, viewport, anchor_index);
        View {
            revision: self.revision.clone(),
            count,
            start: range.start,
            anchor_index,
            rows: self.rows[range].to_vec(),
            can_write: self.can_write,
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

fn digest(value: impl serde::Serialize) -> String {
    hex_encode(&hash_value(&value).expect("owned plugin directory identity"))
}

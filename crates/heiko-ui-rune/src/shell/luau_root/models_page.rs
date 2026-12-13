//! Resolves Models page controls against the current provider catalog.

use std::collections::{BTreeMap, BTreeSet};

use heiko_crdt::canonical::{hash_value, hex_encode};
use heiko_ui_client::{
    models_page::{Action, Binding, Row, View},
    plan::{VirtualViewport, virtual_range},
};
use heiko_ui_state::{
    route::Route,
    workspace::{WorkspaceEvent, headless::HeadlessWorkspace},
};

use crate::{RuneShellState, screens::format_tokens};

pub(super) const LIST: &str = "models-page";
pub(super) const ACCOUNTS: &str = "native/model-accounts";

pub(super) struct Index {
    revision: String,
    rows: Vec<Row>,
    choices: BTreeMap<String, (String, String)>,
    accounts: bool,
}

impl Index {
    pub(super) fn capture(
        workspace: &HeadlessWorkspace,
        accounts: bool,
    ) -> Option<Self> {
        if workspace.route() != &Route::Models {
            return None;
        }
        let catalog = &workspace.synced.catalog;
        let agent = if catalog.agent.is_empty() {
            "coder"
        } else {
            &catalog.agent
        };
        let models = &catalog.models;
        let saved = models.default_for(agent);
        let mut unique = BTreeSet::new();
        let ambiguous = models
            .options
            .iter()
            .filter(|option| !unique.insert(option.id.as_str()))
            .map(|option| option.id.as_str())
            .collect::<BTreeSet<_>>();
        let mut choices = BTreeMap::new();
        let rows = models
            .options
            .iter()
            .filter_map(|option| {
                if option.id.trim().is_empty()
                    || ambiguous.contains(option.id.as_str())
                    || !models.provider_offers_choices(&option.provider)
                {
                    return None;
                }
                let id = digest((&option.provider, &option.id));
                let revision =
                    digest((agent, &id, &option.efforts, &option.speeds));
                let model = capped(&option.id, 128);
                if model.trim().is_empty() {
                    return None;
                }
                let label = capped(option.label(), 144);
                let provider = capped(
                    if option.provider_label.is_empty() {
                        &option.provider
                    } else {
                        &option.provider_label
                    },
                    80,
                );
                choices.insert(
                    id.clone(),
                    (option.provider.clone(), option.id.clone()),
                );
                Some(Row {
                    id,
                    revision,
                    active: option.id == saved.model,
                    label: if label.trim().is_empty() {
                        model.clone()
                    } else {
                        label
                    },
                    model,
                    provider,
                    context: format_tokens(option.context),
                })
            })
            .collect::<Vec<_>>();
        let revision =
            digest(rows.iter().map(|row| &row.id).collect::<Vec<_>>());
        Some(Self {
            revision,
            rows,
            choices,
            accounts,
        })
    }

    pub(super) fn view(
        &self,
        viewport: Option<&VirtualViewport>,
        error: Option<&str>,
    ) -> View {
        let anchor_index = viewport
            .filter(|viewport| viewport.revision != self.revision)
            .and_then(|viewport| viewport.anchor.as_ref())
            .and_then(|anchor| {
                self.rows.iter().position(|row| row.id == anchor.0)
            });
        let count = self.rows.len();
        let range = virtual_range(count, viewport, anchor_index);
        View {
            revision: self.revision.clone(),
            count,
            start: range.start,
            anchor_index,
            rows: self.rows[range].to_vec(),
            has_accounts: self.accounts,
            error: error.map(str::to_owned),
        }
    }

    pub(super) fn admits(&self, binding: &Binding) -> bool {
        match &binding.action {
            Action::Select { row } => self.rows.iter().any(|entry| {
                &entry.id == row && entry.revision == binding.revision
            }),
            Action::Refresh {} => self.revision == binding.revision,
        }
    }

    pub(super) fn apply(self, state: &mut RuneShellState, binding: &Binding) {
        match &binding.action {
            Action::Select { row } => {
                if let Some((provider, model)) = self.choices.get(row) {
                    state.request_default_model(model, Some(provider));
                }
            }
            Action::Refresh {} => state
                .pending_workspace_events
                .push(WorkspaceEvent::RefreshModels),
        }
    }
}

fn digest(value: impl serde::Serialize) -> String {
    hex_encode(
        &hash_value(&serde_json::to_value(value).expect("models page state"))
            .expect("models page digest"),
    )
}

fn capped(value: &str, limit: usize) -> String {
    let mut text: String = value
        .chars()
        .filter(|c| !c.is_control())
        .take(limit)
        .collect();
    text.truncate(text.floor_char_boundary(limit));
    text
}

pub(super) const FETCH_PREFIX: &str = "heiko-model-accounts/";

#[derive(PartialEq)]
pub(super) struct Accounts {
    scope: super::scoped_plugin::Scope,
    panels: Vec<(&'static str, heiko_ui_plugin::tree::Node)>,
}

impl Accounts {
    pub(super) fn capture(
        state: &RuneShellState,
        route: &Route,
        project: Option<&str>,
    ) -> Option<Self> {
        if route != &Route::Models {
            return None;
        }
        let panels = crate::plugins::contributions_by(
            state,
            heiko_ui_plugin::points::MODELS,
            &heiko_ui_plugin::points::AtApp,
        );
        (!panels.is_empty()).then(|| Self {
            scope: super::scoped_plugin::Scope::new(
                state,
                route.clone(),
                project,
            ),
            panels,
        })
    }

    pub(super) fn providers(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.panels.iter().map(|(provider, _)| *provider)
    }

    pub(super) fn reconcile(
        &self,
        state: &RuneShellState,
        installation: u64,
        mounts: &mut BTreeMap<&'static str, super::scoped_plugin::Mounted>,
    ) {
        mounts.retain(|provider, mounted| {
            mounted.matches(&self.scope, provider)
                && self.providers().any(|current| current == *provider)
        });
        for provider in self.providers() {
            if !mounts.contains_key(provider)
                && let Some(mount) = super::scoped_plugin::Mounted::new(
                    state,
                    self.scope.clone(),
                    provider,
                    installation,
                    FETCH_PREFIX,
                )
            {
                mounts.insert(provider, mount);
            }
        }
    }

    pub(super) fn draw(
        &self,
        state: &RuneShellState,
        frame: &super::ContentFrame<'_>,
        mounts: &BTreeMap<&'static str, super::scoped_plugin::Mounted>,
    ) -> rune::El {
        let wide = frame.viewport.0 >= 1100.0 && !frame.layout.is_phone();
        let width = if wide {
            340.0
        } else {
            (frame.viewport.0 - 64.0).clamp(180.0, 680.0)
        };
        let panels = self.panels.iter().enumerate().filter_map(
            |(index, (provider, node))| {
                let mounted = mounts.get(provider)?;
                Some(crate::plugins::plugin_tree_scoped(
                    state,
                    provider,
                    &format!("{}panel-{index}", mounted.key()),
                    node,
                    heiko_ui_state::plugins::Origin::default(),
                    width,
                    Some(frame.mount_modal),
                    mounted.tree_scope(),
                ))
            },
        );
        let mut list = rune::col()
            .key("model-account-panels")
            .w_full()
            .min_w(0.)
            .min_h(0.)
            .px(heiko_ui_kit_rune::theme::sp(2.0))
            .scroll(Default::default())
            .children(panels);
        list = if wide {
            list.h_full()
        } else {
            list.max_h(280.0)
        };
        list
    }
}

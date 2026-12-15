#![allow(dead_code, unused_imports)]
pub(crate) mod types {
    // Bounded model catalog and exact default-model selection for the Models page.

    use serde::{Deserialize, Serialize};

    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct View {
        pub revision: String,
        pub count: usize,
        pub start: usize,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub anchor_index: Option<usize>,
        pub rows: Vec<Row>,
        pub has_accounts: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub error: Option<String>,
    }

    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct Row {
        pub id: String,
        pub revision: String,
        pub model: String,
        pub label: String,
        pub provider: String,
        pub context: String,
        pub active: bool,
    }
}
// Resolves Models page controls against the current provider catalog.
use std::collections::{BTreeMap, BTreeSet};

use heiko_ui_client::plan::{VirtualViewport, virtual_window};
use heiko_ui_state::{
    route::Route,
    workspace::{WorkspaceEvent, headless::HeadlessWorkspace},
};
pub(crate) use types::*;

use crate::{
    RuneShellState,
    format::format_tokens,
    shell::luau_root::{canonical_digest as digest, display_capped as capped},
};

pub(crate) const LIST: &str = "models-page";
pub(crate) const ACCOUNTS: &str = "native/model-accounts";

pub(crate) struct Index {
    revision: String,
    rows: Vec<Row>,
    choices: BTreeMap<String, (String, String)>,
    accounts: bool,
}

impl Index {
    pub(crate) fn capture(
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

    pub(crate) fn view(
        &self,
        viewport: Option<&VirtualViewport>,
        error: Option<&str>,
    ) -> View {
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
            has_accounts: self.accounts,
            error: error.map(str::to_owned),
        }
    }

    pub(crate) fn full_view(&self, error: Option<&str>) -> View {
        View {
            revision: self.revision.clone(),
            count: self.rows.len(),
            start: 0,
            anchor_index: None,
            rows: self.rows.clone(),
            has_accounts: self.accounts,
            error: error.map(str::to_owned),
        }
    }

    pub(crate) fn select_row(&self, state: &mut RuneShellState, row: &str) {
        if let Some((provider, model)) = self.choices.get(row) {
            state.request_default_model(model, Some(provider));
        }
    }
}

pub(crate) const FETCH_PREFIX: &str = "heiko-model-accounts/";

#[derive(PartialEq)]
pub(crate) struct Accounts {
    scope: crate::shell::luau_root::scoped_plugin::Scope,
    panels: Vec<(&'static str, heiko_ui_plugin::tree::Node)>,
}

impl Accounts {
    pub(crate) fn capture(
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
        )
        .into_iter()
        .filter(|(provider, _)| {
            !(*provider == super::openrouter_account::PLUGIN
                && super::openrouter_account::computer_local(state))
                && !(*provider == super::google_account::PLUGIN
                    && super::google_account::computer_local(state))
                && !(*provider == super::chatgpt_account::PLUGIN
                    && super::chatgpt_account::computer_local(state))
                && *provider != super::decide_settings::PLUGIN_NAME
        })
        .collect::<Vec<_>>();
        (!panels.is_empty()).then(|| Self {
            scope: crate::shell::luau_root::scoped_plugin::Scope::new(
                state,
                route.clone(),
                project,
            ),
            panels,
        })
    }

    pub(crate) fn providers(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.panels.iter().map(|(provider, _)| *provider)
    }

    pub(crate) fn reconcile(
        &self,
        state: &RuneShellState,
        installation: u64,
        mounts: &mut BTreeMap<
            &'static str,
            crate::shell::luau_root::scoped_plugin::Mounted,
        >,
    ) {
        mounts.retain(|provider, mounted| {
            mounted.matches(&self.scope, provider)
                && self.providers().any(|current| current == *provider)
        });
        for provider in self.providers() {
            if !mounts.contains_key(provider)
                && let Some(mount) =
                    crate::shell::luau_root::scoped_plugin::Mounted::new(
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

    pub(crate) fn draw(
        &self,
        state: &RuneShellState,
        frame: &crate::shell::ContentFrame<'_>,
        mounts: &BTreeMap<
            &'static str,
            crate::shell::luau_root::scoped_plugin::Mounted,
        >,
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

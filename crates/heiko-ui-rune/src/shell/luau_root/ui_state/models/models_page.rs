//! Resolves Models page controls against the current provider catalog.

use std::collections::{BTreeMap, BTreeSet};

use heiko_ui_state::{
    models::{AppModel, Models, PluginModelChoice},
    route::Route,
    workspace::headless::HeadlessWorkspace,
};
use serde::Serialize;

use crate::{
    RuneShellState,
    format::format_tokens,
    shell::luau_root::{canonical_digest as digest, display_capped as capped},
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct PickerOption {
    pub(crate) kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) model: Option<String>,
    pub(crate) label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) detail: Option<String>,
    pub(crate) selected: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct AppModelSelector {
    pub(crate) current_label: String,
    pub(crate) open: bool,
    pub(crate) options: Vec<PickerOption>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct PluginModelSelector {
    pub(crate) plugin: String,
    pub(crate) title: String,
    pub(crate) current_label: String,
    pub(crate) open: bool,
    pub(crate) options: Vec<PickerOption>,
}

pub(crate) fn app_model_label(models: &Models) -> String {
    match &models.settings.app_model {
        AppModel::Auto => "Auto (plugin default)".to_owned(),
        AppModel::Off => "Off".to_owned(),
        AppModel::Model(id) => models
            .infer_options()
            .into_iter()
            .find(|option| option.id == *id)
            .map(|option| capped(option.label(), 128))
            .unwrap_or_else(|| capped(id, 128)),
    }
}

pub(crate) fn capture_app_model(
    models: &Models,
    open_selector: Option<&str>,
) -> AppModelSelector {
    let current = &models.settings.app_model;
    let mut options = vec![
        PickerOption {
            kind: "auto".to_owned(),
            model: None,
            label: "Auto (plugin default)".to_owned(),
            detail: Some("Let each plugin choose its tier".to_owned()),
            selected: matches!(current, AppModel::Auto),
        },
        PickerOption {
            kind: "off".to_owned(),
            model: None,
            label: "Off".to_owned(),
            detail: Some("Disable background & plugin model calls".to_owned()),
            selected: matches!(current, AppModel::Off),
        },
    ];
    for option in models.infer_options() {
        let label = capped(option.label(), 128);
        let provider = capped(
            if option.provider_label.is_empty() {
                &option.provider
            } else {
                &option.provider_label
            },
            80,
        );
        options.push(PickerOption {
            kind: "model".to_owned(),
            model: Some(option.id.clone()),
            label: if label.trim().is_empty() {
                capped(&option.id, 128)
            } else {
                label
            },
            detail: (!provider.trim().is_empty()).then_some(provider),
            selected: matches!(current, AppModel::Model(id) if id == &option.id),
        });
    }
    AppModelSelector {
        current_label: app_model_label(models),
        open: open_selector == Some("app"),
        options,
    }
}

pub(crate) fn capture_plugin_model(
    models: &Models,
    plugin: &str,
    title: &str,
    open_selector: Option<&str>,
) -> PluginModelSelector {
    let current = models.settings.plugin_model(plugin);
    let app_summary = app_model_label(models);
    let default_label = format!("App default ({app_summary})");
    let current_label = match &current {
        PluginModelChoice::AppDefault => default_label.clone(),
        PluginModelChoice::Off => "Off".to_owned(),
        PluginModelChoice::Model(id) => models
            .infer_options()
            .into_iter()
            .find(|option| option.id == *id)
            .map(|option| capped(option.label(), 128))
            .unwrap_or_else(|| capped(id, 128)),
    };
    let mut options = vec![
        PickerOption {
            kind: "app_default".to_owned(),
            model: None,
            label: default_label,
            detail: None,
            selected: matches!(current, PluginModelChoice::AppDefault),
        },
        PickerOption {
            kind: "off".to_owned(),
            model: None,
            label: "Off".to_owned(),
            detail: Some("Disable model calls for this plugin".to_owned()),
            selected: matches!(current, PluginModelChoice::Off),
        },
    ];
    for option in models.infer_options() {
        let label = capped(option.label(), 128);
        let provider = capped(
            if option.provider_label.is_empty() {
                &option.provider
            } else {
                &option.provider_label
            },
            80,
        );
        options.push(PickerOption {
            kind: "model".to_owned(),
            model: Some(option.id.clone()),
            label: if label.trim().is_empty() {
                capped(&option.id, 128)
            } else {
                label
            },
            detail: (!provider.trim().is_empty()).then_some(provider),
            selected: matches!(&current, PluginModelChoice::Model(id) if id == &option.id),
        });
    }
    let target = format!("plugin:{plugin}");
    PluginModelSelector {
        plugin: plugin.to_owned(),
        title: capped(title, 80),
        current_label,
        open: open_selector == Some(target.as_str()),
        options,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct View {
    pub(crate) revision: String,
    pub(crate) count: usize,
    pub(crate) start: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) anchor_index: Option<usize>,
    pub(crate) rows: Vec<Row>,
    pub(crate) has_accounts: bool,
    pub(crate) app_model: AppModelSelector,
    pub(crate) plugin_models: Vec<PluginModelSelector>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Row {
    pub(crate) id: String,
    pub(crate) model: String,
    pub(crate) label: String,
    pub(crate) provider: String,
    pub(crate) context: String,
    pub(crate) active: bool,
}

pub(crate) const ACCOUNTS: &str = "native/model-accounts";

pub(crate) struct Index {
    revision: String,
    rows: Vec<Row>,
    choices: BTreeMap<String, (String, String)>,
    accounts: bool,
    app_model: AppModelSelector,
    plugin_models: Vec<PluginModelSelector>,
}

impl Index {
    pub(crate) fn capture(
        workspace: &HeadlessWorkspace,
        accounts: bool,
        open_selector: Option<&str>,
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
        let app_model = capture_app_model(models, open_selector);
        let plugin_models = models
            .infer_plugins
            .iter()
            .map(|plugin| {
                capture_plugin_model(
                    models,
                    &plugin.id,
                    &plugin.title,
                    open_selector,
                )
            })
            .collect::<Vec<_>>();
        let revision = digest((
            rows.iter().map(|row| &row.id).collect::<Vec<_>>(),
            &app_model,
            &plugin_models,
        ));
        Some(Self {
            revision,
            rows,
            choices,
            accounts,
            app_model,
            plugin_models,
        })
    }

    pub(crate) fn full_view(self, error: Option<&str>) -> View {
        View {
            revision: self.revision,
            count: self.rows.len(),
            start: 0,
            anchor_index: None,
            rows: self.rows,
            has_accounts: self.accounts,
            app_model: self.app_model,
            plugin_models: self.plugin_models,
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
        // A phone's page has the height for the accounts a person signs
        // in to and the models, and no more. A plugin only the computer
        // may ask (`Declaration::computer_only`), such as one that runs
        // a CLI there, has nothing a phone can do in its panel: in the
        // phone's layout it is not mounted.
        let phone = crate::shell::luau_root::phone_layout(state);
        let panels = crate::plugins::contributions_by(
            state,
            heiko_ui_plugin::points::MODELS,
            &heiko_ui_plugin::points::AtApp,
        )
        .into_iter()
        .filter(|(provider, _)| {
            !crate::shell::luau_root::oauth_adapter::is_computer_local_oauth_plugin(
                state, provider,
            ) && *provider != super::decide_settings::PLUGIN_NAME
                && !(phone && heiko_ui_state::update::computer_only(provider))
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

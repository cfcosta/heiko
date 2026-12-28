//! Resolves Models page controls against the current provider catalog.

use std::collections::{BTreeMap, BTreeSet};

pub(crate) use heiko_ui_client::bridge::state::models::{
    AppModelSelector,
    PickerOption,
    PluginModelSelector,
};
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
    /// How many panels plugins drew for the accounts' native slot.
    pub(crate) native_accounts: usize,
    /// The accounts are on a page of their own ([`Route::Accounts`]),
    /// behind one row of this one: the phone's layout.
    pub(crate) accounts_page: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) error: Option<String>,
}

/// The accounts' own page, as the phone's layout has it: the cards the
/// Models screen has beside its models in a wider window, the models
/// the app and its plugins use among them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct AccountsView {
    pub(crate) has_accounts: bool,
    pub(crate) app_model: AppModelSelector,
    pub(crate) plugin_models: Vec<PluginModelSelector>,
}

impl AccountsView {
    pub(crate) fn capture(
        workspace: &HeadlessWorkspace,
        native_accounts: usize,
        open_selector: Option<&str>,
    ) -> Self {
        let (app_model, plugin_models) =
            capture_selectors(&workspace.synced.catalog.models, open_selector);
        Self {
            has_accounts: native_accounts > 0,
            app_model,
            plugin_models,
        }
    }
}

/// The selectors of the models the app and each plugin that asks a
/// model use.
fn capture_selectors(
    models: &heiko_ui_state::models::Models,
    open_selector: Option<&str>,
) -> (AppModelSelector, Vec<PluginModelSelector>) {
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
        .collect();
    (app_model, plugin_models)
}

/// Where the accounts of the Models screen are drawn on `route`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Screen {
    /// The Models screen, its accounts on it or behind a row
    /// (`accounts_page`).
    Models { accounts_page: bool },
    /// The accounts' own page.
    Accounts,
}

impl Screen {
    /// The screen `route` draws in a layout that is the phone's or not.
    /// Only the phone's has the accounts' own page: a wider window on
    /// its route draws the Models screen, accounts and all.
    pub(crate) fn of(route: &Route, phone: bool) -> Option<Self> {
        match (route, phone) {
            (Route::Models, accounts_page) => {
                Some(Self::Models { accounts_page })
            }
            (Route::Accounts, true) => Some(Self::Accounts),
            (Route::Accounts, false) => Some(Self::Models {
                accounts_page: false,
            }),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Row {
    pub(crate) id: String,
    pub(crate) model: String,
    pub(crate) label: String,
    pub(crate) provider: String,
    pub(crate) context: String,
    pub(crate) active: bool,
    /// Why the model cannot be picked, in its provider's words, when
    /// the provider is set up and cannot run now.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) unready: Option<String>,
}

pub(crate) const ACCOUNTS: &str = "native/model-accounts";

pub(crate) struct Index {
    revision: String,
    rows: Vec<Row>,
    choices: BTreeMap<String, (String, String)>,
    accounts: usize,
    accounts_page: bool,
    app_model: AppModelSelector,
    plugin_models: Vec<PluginModelSelector>,
}

impl Index {
    /// The Models screen's rows, in a layout that is the `phone`'s or
    /// not.
    pub(crate) fn capture(
        workspace: &HeadlessWorkspace,
        accounts: usize,
        phone: bool,
        open_selector: Option<&str>,
    ) -> Option<Self> {
        let Screen::Models { accounts_page } =
            Screen::of(workspace.route(), phone)?
        else {
            return None;
        };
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
                    unready: None,
                })
            })
            .collect::<Vec<_>>();
        // After them, the models of the providers that are set up and
        // cannot run now, each with why. They are in no `choices`:
        // pressing one picks nothing.
        let listed = rows
            .iter()
            .map(|row| row.model.clone())
            .collect::<BTreeSet<_>>();
        let mut rows = rows;
        for provider in &models.unready {
            let label = capped(
                if provider.label.is_empty() {
                    &provider.id
                } else {
                    &provider.label
                },
                80,
            );
            let reason = capped(&provider.reason, 240);
            for option in &provider.models {
                let model = capped(&option.id, 128);
                if model.trim().is_empty() || listed.contains(&model) {
                    continue;
                }
                let name = capped(option.label(), 144);
                rows.push(Row {
                    id: digest(("unready", &provider.id, &option.id)),
                    active: false,
                    label: if name.trim().is_empty() {
                        model.clone()
                    } else {
                        name
                    },
                    model,
                    provider: label.clone(),
                    context: format_tokens(option.context),
                    unready: Some(reason.clone()),
                });
            }
        }
        let (app_model, plugin_models) =
            capture_selectors(models, open_selector);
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
            accounts_page,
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
            has_accounts: self.accounts > 0,
            native_accounts: self.accounts,
            accounts_page: self.accounts_page,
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
        owner: heiko_ui_plugin::OwnerId,
    ) -> Option<Self> {
        if !matches!(route, Route::Models | Route::Accounts) {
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
                owner,
            ),
            panels,
        })
    }

    /// How many panels there are.
    pub(crate) fn count(&self) -> usize {
        self.panels.len()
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

    pub(crate) fn panels(
        &self,
    ) -> &[(&'static str, heiko_ui_plugin::tree::Node)] {
        &self.panels
    }
}

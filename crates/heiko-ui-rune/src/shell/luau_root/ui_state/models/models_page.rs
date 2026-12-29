//! Resolves Models page controls against the current provider catalog.

use std::collections::{BTreeMap, BTreeSet};

use heiko_ui_client::bridge::state::models::{ModelSelector, PickerOption};
use heiko_ui_state::{
    models::{
        InferenceId,
        InferenceOverride,
        InferenceTarget,
        ModelOption,
        Models,
    },
    route::Route,
    workspace::headless::HeadlessWorkspace,
};
use serde::Serialize;

use crate::{
    RuneShellState,
    format::format_tokens,
    shell::luau_root::{canonical_digest as digest, display_capped as capped},
};

fn model_label(option: &ModelOption, limit: usize) -> String {
    let label = capped(option.label(), limit);
    if label.trim().is_empty() {
        capped(&option.id, limit)
    } else {
        label
    }
}

fn provider_label(option: &ModelOption) -> String {
    capped(
        if option.provider_label.is_empty() {
            &option.provider
        } else {
            &option.provider_label
        },
        80,
    )
}

/// The Models page and a plugin's settings show the same choices. Only
/// the open selector needs an option list, even with many plugins.
struct Selectors<'a> {
    models: &'a Models,
    open: Option<&'a InferenceTarget>,
    app_label: String,
}

impl<'a> Selectors<'a> {
    const AUTO: &'static str = "Auto (plugin default)";

    fn new(models: &'a Models, open: Option<&'a InferenceTarget>) -> Self {
        Self {
            models,
            open,
            app_label: Self::label(
                models,
                models.settings.app_model.as_ref(),
                Self::AUTO,
            ),
        }
    }

    fn label(
        models: &Models,
        choice: Option<&InferenceOverride>,
        default: &str,
    ) -> String {
        match choice {
            None => default.to_owned(),
            Some(InferenceOverride::Off) => "Off".to_owned(),
            Some(InferenceOverride::Model(id)) => models
                .find(id.as_str())
                .map(|option| model_label(option, 128))
                .unwrap_or_else(|| capped(id.as_str(), 128)),
        }
    }

    fn plugin(&self, plugin: &str, title: &str) -> Option<ModelSelector> {
        let id = InferenceId::try_from(plugin.to_owned()).ok()?;
        Some(self.render(InferenceTarget::Plugin(id), title))
    }

    fn render(&self, target: InferenceTarget, title: &str) -> ModelSelector {
        let current = self.models.settings.inference_override(&target);
        let (default, help, disable) = match &target {
            InferenceTarget::App => (
                Self::AUTO.to_owned(),
                Some("Let each plugin choose its tier"),
                "Disable background & plugin model calls",
            ),
            InferenceTarget::Plugin(_) => (
                format!("App default ({})", self.app_label),
                None,
                "Disable model calls for this plugin",
            ),
        };
        let current_label = Self::label(self.models, current, &default);
        let options = (self.open == Some(&target)).then(|| {
            let item = |choice: Option<InferenceOverride>, label, detail| {
                PickerOption {
                    selected: choice.as_ref() == current,
                    choice,
                    label,
                    detail,
                }
            };
            let mut options = vec![
                item(None, default, help.map(str::to_owned)),
                item(
                    Some(InferenceOverride::Off),
                    "Off".to_owned(),
                    Some(disable.to_owned()),
                ),
            ];
            options.extend(self.models.infer_options().into_iter().filter_map(
                |option| {
                    let id = InferenceId::try_from(option.id.clone()).ok()?;
                    let provider = provider_label(option);
                    Some(item(
                        Some(InferenceOverride::Model(id)),
                        model_label(option, 128),
                        (!provider.trim().is_empty()).then_some(provider),
                    ))
                },
            ));
            options
        });
        ModelSelector {
            target,
            title: capped(title, 80),
            current_label,
            options,
        }
    }
}

pub(crate) fn capture_plugin_model(
    models: &Models,
    plugin: &str,
    title: &str,
    open: Option<&InferenceTarget>,
) -> Option<ModelSelector> {
    Selectors::new(models, open).plugin(plugin, title)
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
    pub(crate) selectors: Vec<ModelSelector>,
    /// How many panels plugins drew for the accounts' native slot.
    pub(crate) native_accounts: usize,
    /// Narrow windows and phones open accounts on [`Route::Accounts`].
    pub(crate) accounts_page: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) error: Option<String>,
}

/// The same account controls and model selectors that sit beside the
/// model list in a wide window.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct AccountsView {
    pub(crate) has_accounts: bool,
    pub(crate) selectors: Vec<ModelSelector>,
}

impl AccountsView {
    pub(crate) fn capture(
        workspace: &HeadlessWorkspace,
        native_accounts: usize,
        open_selector: Option<&InferenceTarget>,
    ) -> Self {
        let selectors =
            capture_selectors(&workspace.synced.catalog.models, open_selector);
        Self {
            has_accounts: native_accounts > 0,
            selectors,
        }
    }
}

fn capture_selectors(
    models: &Models,
    open: Option<&InferenceTarget>,
) -> Vec<ModelSelector> {
    let selectors = Selectors::new(models, open);
    let mut rows =
        vec![selectors.render(InferenceTarget::App, "App / background model")];
    rows.extend(
        models
            .infer_plugins
            .iter()
            .filter_map(|plugin| selectors.plugin(&plugin.id, &plugin.title)),
    );
    rows
}

/// The accounts and the list each need their own scrolling pane.
pub(crate) fn separate_accounts(state: &RuneShellState) -> bool {
    state.phone_preview
        || crate::ShellLayout::from_width(state.window_size.0)
            != crate::ShellLayout::Desktop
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
    /// Widening an open Accounts page brings back both panes.
    pub(crate) fn of(route: &Route, separate: bool) -> Option<Self> {
        match (route, separate) {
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
    selectors: Vec<ModelSelector>,
}

impl Index {
    pub(crate) fn capture(
        workspace: &HeadlessWorkspace,
        accounts: usize,
        separate: bool,
        open_selector: Option<&InferenceTarget>,
    ) -> Option<Self> {
        let Screen::Models { accounts_page } =
            Screen::of(workspace.route(), separate)?
        else {
            return None;
        };
        let catalog = &workspace.synced.catalog;
        let models = &catalog.models;
        let saved = models.composer_choice();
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
                choices.insert(
                    id.clone(),
                    (option.provider.clone(), option.id.clone()),
                );
                Some(Row {
                    id,
                    active: option.id == saved.model,
                    label: model_label(option, 144),
                    model,
                    provider: provider_label(option),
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
                rows.push(Row {
                    id: digest(("unready", &provider.id, &option.id)),
                    active: false,
                    label: model_label(option, 144),
                    model,
                    provider: label.clone(),
                    context: format_tokens(option.context),
                    unready: Some(reason.clone()),
                });
            }
        }
        let selectors = capture_selectors(models, open_selector);
        let revision = digest((
            rows.iter().map(|row| &row.id).collect::<Vec<_>>(),
            &selectors,
        ));
        Some(Self {
            revision,
            rows,
            choices,
            accounts,
            accounts_page,
            selectors,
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
            selectors: self.selectors,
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
            )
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

//! The demo's host half of the plugins: each plugin's real host state,
//! over a store and directories of its own that go away with it. What a
//! plugin's page asks is carried out the way a host would. The Luau
//! plugins heiko comes with, which the demo cannot run, draw their pages
//! from their fixtures.

#![allow(
    clippy::disallowed_methods,
    reason = "the demo answers each scripted step at once, from an in-memory store, so its screens are the same every time (ADR 0028)"
)]

use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use heiko_decide::{Decider, fake::FakeDecider};
use heiko_ui::hosted::{self, Hosted};
use heiko_ui_plugin::{
    ConfigDir,
    ErasedPlugin,
    HostCx,
    PluginValue,
    Push,
    RepoCtx,
    SavedSettings,
    Services,
};
use heiko_ui_state::catalog::{Catalog, PluginInfo};
use serde_json::Value;
use tokio::{runtime::Runtime, sync::mpsc};

/// The decider's scores as the demo scripts them: one per question, in the
/// order they come.
const SCORES: [f64; 6] = [0.94, 0.41, 0.06, 0.12, 0.33, 0.71];

/// The plugins' host halves for the demo.
pub struct DemoHost {
    cx: HostCx,
    hosted: Vec<Hosted>,
    built_in: Vec<heiko_luau_plugins_host::runtime::Loaded>,
    settings: Arc<Mutex<BTreeMap<String, Value>>>,
    /// The projects' own copies, by project id, then plugin.
    repo_settings: Arc<Mutex<BTreeMap<String, BTreeMap<String, Value>>>>,
    pushed: Mutex<Option<mpsc::UnboundedReceiver<Push>>>,
    /// Whether the run that is ready to land has landed: it proposes
    /// moving its issue only then.
    landed: std::sync::atomic::AtomicBool,
    /// Plugins whose entry and data a screen set, whatever their host
    /// half says.
    pinned: Mutex<Vec<(PluginInfo, PluginValue)>>,
    /// What heiko-skills keeps of the app, drawn once as the demo starts.
    skills_app: heiko_luau_plugins::AppView,
    /// heiko-github, and what it keeps of the app with its sign-in as the
    /// demo has it now.
    github: crate::github::GitHub,
    github_now: Mutex<(crate::github::State, heiko_luau_plugins::AppView)>,
    // Dropped last: the plugins' files, and the runtime their work runs
    // on.
    runtime: Runtime,
    _dir: tempfile::TempDir,
}

impl DemoHost {
    /// The host halves for the repositories `catalog` lists, with the
    /// demo's notes and rules in them.
    pub fn new(catalog: &Catalog) -> anyhow::Result<Self> {
        let dir = tempfile::tempdir()?;
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()?;
        let store = runtime.block_on(heiko_ui::hosted::open_store(
            &dir.path().join("runs.db"),
            &heiko_ui_plugin::UiState::default(),
        ))?;
        let repos = catalog
            .repos
            .iter()
            .map(|repo| {
                let checkout = dir.path().join("checkouts").join(&repo.name);
                std::fs::create_dir_all(&checkout)?;
                Ok(RepoCtx {
                    id: repo.id.clone(),
                    project: repo.project.clone(),
                    remote: None,
                    folder: None,
                    name: repo.name.clone(),
                    checkout,
                    dir: dir.path().join("projects").join(&repo.name),
                    workspaces: dir.path().join("projects").join(&repo.name),
                })
            })
            .collect::<anyhow::Result<Vec<_>>>()?;
        // Each project with its repositories, in the project's order.
        let projects: Vec<heiko_ui_plugin::ProjectCtx> = catalog
            .projects
            .iter()
            .map(|project| heiko_ui_plugin::ProjectCtx {
                id: project.id.clone(),
                name: project.name.clone(),
                repos: project
                    .repos
                    .iter()
                    .filter_map(|id| repos.iter().find(|repo| &repo.id == id))
                    .cloned()
                    .collect(),
            })
            .collect();
        let settings: Arc<Mutex<BTreeMap<String, Value>>> = Arc::default();
        let repo_settings: Arc<
            Mutex<BTreeMap<String, BTreeMap<String, Value>>>,
        > = Arc::default();
        let (read, read_repos) = (settings.clone(), repo_settings.clone());
        let (save, save_repos) = (settings.clone(), repo_settings.clone());
        let saved = SavedSettings::new(
            move |plugin, repo| {
                repo.and_then(|repo| {
                    read_repos
                        .lock()
                        .expect("not poisoned")
                        .get(repo)?
                        .get(plugin)
                        .cloned()
                })
                .or_else(|| {
                    read.lock().expect("not poisoned").get(plugin).cloned()
                })
            },
            move |plugin, repo, value| {
                match repo {
                    Some(repo) => {
                        save_repos
                            .lock()
                            .expect("not poisoned")
                            .entry(repo.to_owned())
                            .or_default()
                            .insert(plugin.to_owned(), value);
                    }
                    None => {
                        save.lock()
                            .expect("not poisoned")
                            .insert(plugin.to_owned(), value);
                    }
                }
                Box::pin(std::future::ready(Ok(())))
            },
        );
        let decide: Arc<dyn Decider> = Arc::new(scripted_decide());
        let skills = dir.path().join("person-skills");
        crate::skills::seed(&skills)?;
        let skills_app =
            crate::skills::app_view(&runtime, &skills, dir.path())?;
        let github = runtime.block_on(crate::github::GitHub::load())?;
        let signed_in =
            crate::github::State::of(crate::github::SignIn::SignedIn);
        let github_app = runtime.block_on(github.app_view(signed_in))?;
        let services = Services::default()
            .with(saved)
            .with(ConfigDir(dir.path().join("config")))
            .with(heiko_ui_plugin::SkillsDir(skills))
            .with(heiko_decide::Upstream(decide.clone()))
            .with(decide);
        let (pushes, pushed) = mpsc::unbounded_channel();
        let cx = HostCx::new(
            store,
            runtime.handle().clone(),
            services,
            dir.path().to_owned(),
            projects,
            Arc::new(move |push| {
                let _ = pushes.send(push);
            }),
        );
        // The demo showcases all built-in plugins, including those shipped
        // disabled by default for fresh installs.
        let disabled = cx
            .plugin_dir(heiko_luau_plugins::NAME)
            .join("disabled.json");
        if let Some(parent) = disabled.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&disabled, "[]")?;
        let built_in = runtime
            .block_on(heiko_luau_plugins_host::built_in::loaded())
            .map_err(anyhow::Error::msg)?;
        let hosted = runtime.block_on(async {
            let mut hosted = Vec::new();
            for plugin in heiko_ui_state::plugins::registry().plugins() {
                if let Ok(state) = plugin.host(&cx).await {
                    hosted.push(Hosted {
                        plugin: plugin.clone(),
                        state: Arc::new(state),
                    });
                }
            }
            hosted
        });
        Ok(Self {
            cx,
            hosted,
            built_in,
            settings,
            repo_settings,
            pushed: Mutex::new(Some(pushed)),
            landed: std::sync::atomic::AtomicBool::new(false),
            pinned: Mutex::default(),
            skills_app,
            github,
            github_now: Mutex::new((signed_in, github_app)),
            runtime,
            _dir: dir,
        })
    }

    /// Undo the two host overrides that demo screens can set. The screen
    /// harness captures UI commands instead of dispatching them to the host.
    #[cfg(feature = "test-harness")]
    pub(crate) fn reset_screen_overrides(&self) {
        self.pinned.lock().expect("not poisoned").clear();
        self.landed
            .store(false, std::sync::atomic::Ordering::Relaxed);
    }

    /// Shows `info` and `data` for its plugin from now on, in place of
    /// what its host half has: a screen's plugin in a state the demo's
    /// host never reaches.
    pub fn pin(&self, info: PluginInfo, data: PluginValue) {
        self.pinned.lock().expect("not poisoned").push((info, data));
    }

    /// The run that was ready to land has landed: its issue's move is
    /// proposed from here on.
    pub fn landed(&self) {
        self.landed
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }

    /// `catalog` with what the plugins have now: their entries, data and
    /// settings, and each repository's plugin data.
    pub fn catalog(&self, mut catalog: Catalog) -> Catalog {
        let mut plugins = vec![PluginInfo {
            name: "workspace".into(),
            description: "Gives each run an isolated workspace and a commit \
                          per turn so you can fork from any step."
                .into(),
            reach: heiko_ui_plugin::Reach {
                seams: vec![heiko_ui_plugin::Seam::Start],
                ..Default::default()
            },
            page: None,
            group: heiko_ui_plugin::Group::Environment,
            note: None,
            entries: Vec::new(),
            settings: false,
            ui: false,
            rewrites_keep_transcript: false,
            accent: None,
        }];
        let (registered, data, settings) = self.runtime.block_on(
            hosted::catalog(&self.hosted, &self.cx, |plugin| {
                self.settings_of(plugin)
            }),
        );
        plugins.extend(registered);
        for plugin in &mut plugins {
            if plugin.name == heiko_mcp::NAME {
                let servers = heiko_mcp::demo::servers();
                let connected = servers
                    .servers
                    .iter()
                    .filter(|s| s.state.as_deref() == Some("connected"))
                    .count();
                let sign_in = servers
                    .servers
                    .iter()
                    .filter(|s| s.state.as_deref() == Some("needs_auth"))
                    .count();
                plugin.description = format!(
                    "Connects to external MCP servers — {}.",
                    heiko_mcp::ui::summary_with_sign_in(
                        servers.servers.len(),
                        servers.started.then_some(connected),
                        sign_in,
                        servers.pending.len(),
                    )
                );
            }
        }
        catalog.plugins = plugins;
        catalog.plugin_data = data;
        let slots = hosted::fills(&self.hosted);
        catalog.slots = slots
            .slots()
            .into_iter()
            .map(|slot| heiko_ui_state::catalog::SlotInfo {
                name: slot.to_owned(),
                candidates: slots.candidates(slot),
            })
            .collect();
        // heiko's Luau plugins, loaded in canonical `built-in.toml` order
        // with their real descriptions, versions and declarations (ADR 0050).
        let github = &self.github_now.lock().expect("not poisoned").1;
        let (info, data) = luau_built_ins(
            &self.built_in,
            &self.skills_app,
            self.github.entry(github.clone()),
        );
        catalog
            .plugins
            .retain(|plugin| plugin.name != heiko_luau_plugins::NAME);
        catalog.plugins.push(info);
        catalog
            .plugin_data
            .insert(heiko_luau_plugins::NAME.into(), data);
        for (info, data) in self.pinned.lock().expect("not poisoned").iter() {
            catalog.plugins.retain(|plugin| plugin.name != info.name);
            catalog.plugins.push(info.clone());
            catalog.plugin_data.insert(info.name.clone(), data.clone());
        }
        catalog.plugin_settings = settings;
        catalog.project_plugin_settings = self
            .repo_settings
            .lock()
            .expect("not poisoned")
            .iter()
            .map(|(repo, plugins)| {
                let plugins = plugins
                    .iter()
                    .map(|(plugin, value)| {
                        (plugin.clone(), PluginValue::from_json(value.clone()))
                    })
                    .collect();
                (repo.clone(), plugins)
            })
            .collect();
        for repo in &mut catalog.projects {
            if let Some(ctx) = self.cx.project(&repo.id.0) {
                repo.plugins = self.runtime.block_on(hosted::project_data(
                    &self.hosted,
                    ctx,
                    &self.cx,
                ));
            }
            // heiko-memory's, heiko-issues' and heiko-suggestions', Luau
            // plugins': what their fixtures keep of the project, by its
            // id.
            let mut values: std::collections::BTreeMap<String, Value> = [
                heiko_luau_plugins::names::MEMORY,
                heiko_luau_plugins::names::ISSUES,
                heiko_luau_plugins::names::SUGGESTIONS,
            ]
            .into_iter()
            .filter_map(|plugin| {
                let kept = &crate::luau_fixture(plugin, "demo")["project_data"]
                    [&repo.id.0];
                let mut kept = kept.clone();
                // A run proposes its issue's move once it landed.
                if !self.landed.load(std::sync::atomic::Ordering::Relaxed)
                    && let Some(moves) = kept.pointer_mut("/issues/moves")
                {
                    *moves = serde_json::json!([]);
                }
                (!kept.is_null()).then(|| (plugin.to_owned(), kept))
            })
            .collect();
            if repo.name == "heiko-agent" {
                // heiko-outputs': what its demo run handed over.
                values.insert(
                    heiko_luau_plugins::names::OUTPUTS.to_owned(),
                    crate::luau_fixture(
                        heiko_luau_plugins::names::OUTPUTS,
                        "page",
                    )["project_data"]
                        .clone(),
                );
                // heiko-constitution's project_data for heiko-agent: 6
                // rules, and a final answer of the main chat that R6
                // holds, as its item in the inbox (what
                // plugins/heiko-constitution/src/inbox.luau makes of it).
                values.insert(
                    heiko_luau_plugins::names::CONSTITUTION.to_owned(),
                    serde_json::json!({
                        "rev": 0,
                        "rules": 6,
                        "waiting": 1,
                        "inbox": [{
                            "id": "review/001",
                            "icon": "shield",
                            "title": "Constitution",
                            "line": "Rule R6 holds a final answer",
                            "run": "retry-after",
                            "detail": { "piece": "stack", "children": [
                                { "piece": "card", "children": [
                                    { "piece": "change", "id": "R6",
                                      "named": true,
                                      "title": "The final answer names the \
                                                tests that ran and their \
                                                result." },
                                ] },
                                { "piece": "say", "text": "Make the HTTP \
                                  client honor retry-after on 429s" },
                            ] },
                            "prompt": "This final answer is held",
                            "actions": [
                                { "label": "Send it back",
                                  "action": "send_back",
                                  "args": { "ids": ["review/001"] },
                                  "primary": true,
                                  "said": "You sent it back" },
                                { "label": "Let it through",
                                  "action": "fine",
                                  "args": { "ids": ["review/001"] },
                                  "said": "You let it through" },
                            ],
                            "open": { "label": "All rules", "page": "rules" },
                        }],
                    }),
                );
            }
            if !values.is_empty() {
                repo.plugins.insert(
                    heiko_luau_plugins::NAME.to_owned(),
                    PluginValue::typed(heiko_luau_plugins::ProjectValues(
                        values.into_iter().collect(),
                    )),
                );
            }
            // No server answers in a demo: heiko-agent's show as a host
            // that started them would see them.
            if repo.name == "heiko-agent" {
                repo.plugins.insert(
                    heiko_mcp::NAME.to_owned(),
                    PluginValue::typed(heiko_mcp::demo::servers()),
                );
                // It has an `.envrc`, as the real one does, and direnv
                // is there.
                repo.plugins.insert(
                    heiko_direnv::NAME.to_owned(),
                    PluginValue::typed(heiko_direnv::ProjectData {
                        envrc: vec!["heiko-agent".to_owned()],
                        direnv: true,
                    }),
                );
            }
        }
        catalog
    }

    /// How heiko-github's sign-in stands in the demo now.
    pub fn github(&self) -> crate::github::State {
        self.github_now.lock().expect("not poisoned").0
    }

    /// Has heiko-github's sign-in stand as `state` from now on: what the
    /// plugin keeps of the app, then, and its entry among the Luau
    /// plugins.
    pub fn set_github(
        &self,
        state: crate::github::State,
    ) -> anyhow::Result<heiko_luau_plugins::Entry> {
        let app = self.runtime.block_on(self.github.app_view(state))?;
        *self.github_now.lock().expect("not poisoned") = (state, app.clone());
        Ok(self.github.entry(app))
    }

    /// The repository listed as `name`, as its host halves see it.
    pub fn repo(&self, name: &str) -> Option<&RepoCtx> {
        self.cx.repo(name)
    }

    /// Carries out what `plugin`'s UI asked, as a host would.
    pub fn act(
        &self,
        plugin: &str,
        action: Value,
    ) -> anyhow::Result<Option<Value>> {
        if let Some(page) = luau_page(plugin, &action) {
            return Ok(Some(page));
        }
        self.runtime.block_on(hosted::act(
            &self.hosted,
            plugin,
            action,
            &self.cx,
        ))
    }

    /// Saves `plugin`'s settings everywhere, or as `repo`'s own copy;
    /// no value drops the copy.
    pub fn save_settings(
        &self,
        plugin: &str,
        repo: Option<&str>,
        value: Option<Value>,
    ) {
        match (repo, value) {
            (None, Some(value)) => {
                self.settings
                    .lock()
                    .expect("not poisoned")
                    .insert(plugin.to_owned(), value);
            }
            (Some(repo), Some(value)) => {
                self.repo_settings
                    .lock()
                    .expect("not poisoned")
                    .entry(repo.to_owned())
                    .or_default()
                    .insert(plugin.to_owned(), value);
            }
            (Some(repo), None) => {
                if let Some(plugins) = self
                    .repo_settings
                    .lock()
                    .expect("not poisoned")
                    .get_mut(repo)
                {
                    plugins.remove(plugin);
                }
            }
            (None, None) => {}
        }
    }

    /// What the plugins push as their work finishes, once.
    pub fn pushed(&self) -> Option<mpsc::UnboundedReceiver<Push>> {
        self.pushed.lock().expect("not poisoned").take()
    }

    fn settings_of(&self, plugin: &dyn ErasedPlugin) -> PluginValue {
        self.settings
            .lock()
            .expect("not poisoned")
            .get(plugin.name())
            .cloned()
            .map(PluginValue::from_json)
            .unwrap_or_else(|| plugin.default_settings())
    }
}

/// The decider answering with [`SCORES`], in turn.
fn scripted_decide() -> FakeDecider {
    let next = AtomicUsize::new(0);
    FakeDecider::predicates(move |_| {
        SCORES[next.fetch_add(1, Ordering::Relaxed) % SCORES.len()]
    })
}

/// heiko-luau-plugins' entry, with every built-in Luau plugin heiko ships,
/// in `built-in.toml` order, with its real declaration, description and
/// version (ADR 0050, ADR 0051).
fn luau_built_ins(
    loaded: &[heiko_luau_plugins_host::runtime::Loaded],
    skills: &heiko_luau_plugins::AppView,
    github: heiko_luau_plugins::Entry,
) -> (PluginInfo, PluginValue) {
    use heiko_luau_plugins::{Entry, Overview, Standing};
    let plugins: Vec<Entry> = loaded
        .iter()
        .map(|plugin| {
            let declaration = &plugin.declaration;
            if declaration.name == heiko_luau_plugins::names::GITHUB {
                return github.clone();
            }
            Entry {
                name: declaration.name.clone(),
                description: declaration.description.clone(),
                version: plugin.files.manifest.version.clone(),
                approval_digest: None,
                standing: Standing::Active,
                declaration: Some(declaration.clone()),
                tests: Vec::new(),
                keeps_earlier: false,
                built_in: true,
                overrides_built_in: false,
                app: match declaration.name.as_str() {
                    heiko_luau_plugins::names::SKILLS => Some(skills.clone()),
                    heiko_luau_plugins::names::MEMORY => Some(memory_app()),
                    _ => None,
                },
            }
        })
        .collect();
    let overview = Overview {
        commit: None,
        projects: Vec::new(),
        own_project: None,
        title_policy: None,
        plugins,
        error: None,
    };
    let entries = overview
        .plugins
        .iter()
        .map(|entry| heiko_ui_plugin::CatalogEntry {
            name: entry.name.clone(),
            description: entry.description.clone(),
            group: heiko_ui_plugin::Group::Yours,
            seams: entry
                .declaration
                .as_ref()
                .map(heiko_luau_plugins::Declaration::seams)
                .unwrap_or_default(),
            note: None,
            accent: entry.declaration.as_ref().and_then(|d| d.accent),
        })
        .collect();
    let active = overview.plugins.len();
    let info = PluginInfo {
        name: heiko_luau_plugins::NAME.into(),
        description: format!(
            "Runs built-in and custom Luau plugins — {active} active."
        ),
        group: heiko_ui_plugin::Group::Yours,
        page: Some(heiko_ui_plugin::Link::page(heiko_luau_plugins::ui::PAGE)),
        reach: Default::default(),
        note: None,
        entries,
        settings: true,
        ui: true,
        rewrites_keep_transcript: false,
        accent: None,
    };
    (info, PluginValue::typed(overview))
}

/// What heiko-memory keeps of the app in the demo, from its fixture: the
/// person's notes, the imports, its menu entry and its setup step.
fn memory_app() -> heiko_luau_plugins::AppView {
    let demo = crate::luau_fixture(heiko_luau_plugins::names::MEMORY, "demo");
    heiko_luau_plugins::AppView {
        value: demo["app"].clone(),
        setup: Some(demo["setup"].clone()),
        ..Default::default()
    }
}

/// The pages of the Luau plugins the demo cannot draw with Luau, as
/// heiko-luau-plugins' host half answers them: heiko-constitution's rules
/// page of heiko-agent, the tree its fixture keeps for the screen its
/// `demo` parameter names (the rules when it names none); heiko-memory's
/// notes pages, a note open, its review page, its setup step and its
/// settings pane, from its fixture `demo`; heiko-outputs' Outputs page of
/// heiko-agent, from its fixture `page`. `None` for any other action.
fn luau_page(plugin: &str, action: &Value) -> Option<Value> {
    use heiko_luau_plugins::{Act, names, ui};
    if plugin != heiko_luau_plugins::NAME {
        return None;
    }
    let act: Act = serde_json::from_value(action.clone()).ok()?;
    let memory = || crate::luau_fixture(names::MEMORY, "demo");
    let tree = match act {
        Act::Page {
            plugin: luau,
            page,
            params,
            ..
        } if luau == names::MEMORY => {
            let demo = memory();
            match params.get("project") {
                Some(repo) => {
                    let open = params
                        .get("note")
                        .map(|note| &demo["pages"][format!("{repo}/{note}")])
                        .filter(|tree| !tree.is_null());
                    let tree = open.unwrap_or(&demo["pages"][repo]);
                    ui::embed_project(tree, &luau, repo)
                }
                None if page == "notes" => {
                    let open = params
                        .get("note")
                        .map(|note| &demo["pages"][format!("you/{note}")])
                        .filter(|tree| !tree.is_null());
                    let tree = open.unwrap_or(&demo["pages"]["you"]);
                    if tree.is_null() {
                        return None;
                    }
                    ui::embed_app(tree, &luau)
                }
                None => return None,
            }
        }
        Act::Page {
            plugin: luau,
            params,
            ..
        } if luau == names::CONSTITUTION => {
            let repo = params.get("project").map_or("", String::as_str);
            if !repo.is_empty() && repo != "heiko-agent" {
                return None;
            }
            let pages = crate::luau_fixture(&luau, "pages");
            let screen =
                params.get("demo").map_or("constitution", String::as_str);
            ui::embed_project(&pages[screen], &luau, repo)
        }
        Act::Page {
            plugin: luau,
            params,
            ..
        } if luau == names::ISSUES || luau == names::SUGGESTIONS => {
            let demo = crate::luau_fixture(&luau, "demo");
            let repo =
                params.get("project").map_or("heiko-agent", String::as_str);
            let tree = &demo["pages"][repo];
            if tree.is_null() {
                return None;
            }
            ui::embed_project(tree, &luau, repo)
        }
        Act::Page {
            plugin: luau,
            params,
            ..
        } if luau == names::OUTPUTS => {
            let repo =
                params.get("project").map_or("heiko-agent", String::as_str);
            if repo != "heiko-agent" {
                return None;
            }
            let page = crate::luau_fixture(&luau, "page");
            ui::embed_project(&page["page"], &luau, repo)
        }
        Act::Setup { plugin: luau, .. } if luau == names::MEMORY => {
            ui::embed_app(&memory()["setup"]["body"], &luau)
        }
        Act::SettingsView {
            plugin: luau,
            settings,
            fields,
        } if luau == names::MEMORY => {
            return Some(heiko_luau_plugins::pane::settings_view(
                Ok(memory()["settings"].clone()),
                &settings,
                &fields,
            ));
        }
        _ => return None,
    };
    Some(serde_json::json!({ "tree": tree.value() }))
}

/// A run started from New run a moment ago, on no issue: it only
/// investigates, so it has none (ADR 0075).
#[allow(dead_code)]
pub const INVESTIGATING_RUN: &str = "last-day-audit";

/// What the person asked [`INVESTIGATING_RUN`].
#[allow(dead_code)]
pub const INVESTIGATING_ASKED: &str =
    "Hey, I want you to do an audit of the last 24h of changes.";

#[cfg(all(test, feature = "test-harness"))]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn saved_settings_isolate_per_project_copies_and_fall_back_to_global() {
        crate::screen_harness::ensure_plugins_installed();
        let host = DemoHost::new(&Catalog::default()).expect("demo host");
        let saved = host
            .cx
            .services
            .get::<SavedSettings>()
            .expect("SavedSettings service");

        host.save_settings("heiko-direnv", None, Some(json!({ "global": 1 })));
        assert_eq!(
            saved.read("heiko-direnv", None),
            Some(json!({ "global": 1 }))
        );
        assert_eq!(
            saved.read("heiko-direnv", Some("proj-a")),
            Some(json!({ "global": 1 })),
            "project without its own copy falls back to global settings"
        );

        let scoped = host.cx.scoped("heiko-direnv", &[]);
        host.runtime
            .block_on(scoped.save_settings_in(
                "heiko-direnv",
                "proj-a",
                &json!({ "project": "a" }),
            ))
            .unwrap();
        assert_eq!(
            saved.read("heiko-direnv", Some("proj-a")),
            Some(json!({ "project": "a" }))
        );
        assert_eq!(
            saved.read("heiko-direnv", Some("proj-b")),
            Some(json!({ "global": 1 })),
            "another project does not inherit proj-a's override"
        );
        assert_eq!(
            saved.read("heiko-direnv", None),
            Some(json!({ "global": 1 })),
            "global settings remain untouched by project save"
        );

        host.save_settings("heiko-direnv", Some("proj-a"), None);
        assert_eq!(
            saved.read("heiko-direnv", Some("proj-a")),
            Some(json!({ "global": 1 })),
            "clearing project copy falls back to global again"
        );
    }
}

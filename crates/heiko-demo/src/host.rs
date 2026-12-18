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
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

use heiko_decide::{Decider, fake::FakeDecider};
use heiko_ui::hosted::{self, Hosted};
use heiko_ui_plugin::{
    ConfigDir,
    ErasedPlugin,
    PluginValue,
    Push,
    RepoCtx,
    SavedSettings,
    Services,
    UnscopedHostCx,
};
use heiko_ui_state::catalog::{Catalog, PluginInfo};
use serde_json::Value;
use tokio::{runtime::Runtime, sync::mpsc};

/// The decider's scores as the demo scripts them: one per question, in the
/// order they come.
const SCORES: [f64; 6] = [0.94, 0.41, 0.06, 0.12, 0.33, 0.71];

#[derive(Default)]
struct SettingsStore {
    global: BTreeMap<String, Value>,
    per_repo: BTreeMap<String, BTreeMap<String, Value>>,
}

impl SettingsStore {
    fn read(&self, plugin: &str, repo: Option<&str>) -> Option<Value> {
        repo.and_then(|r| self.per_repo.get(r)?.get(plugin))
            .or_else(|| self.global.get(plugin))
            .cloned()
    }

    fn write(
        &mut self,
        plugin: &str,
        repo: Option<&str>,
        value: Option<Value>,
    ) {
        match (repo, value) {
            (None, Some(v)) => {
                self.global.insert(plugin.to_owned(), v);
            }
            (Some(r), Some(v)) => {
                self.per_repo
                    .entry(r.to_owned())
                    .or_default()
                    .insert(plugin.to_owned(), v);
            }
            (Some(r), None) => {
                if let Some(map) = self.per_repo.get_mut(r) {
                    map.remove(plugin);
                }
            }
            (None, None) => {}
        }
    }
}

/// The plugins' host halves for the demo.
pub struct DemoHost {
    cx: UnscopedHostCx,
    hosted: Vec<Hosted>,
    built_in: Vec<heiko_luau_plugins::runtime::Loaded>,
    settings: Arc<Mutex<SettingsStore>>,
    pushed: Mutex<Option<mpsc::UnboundedReceiver<Push>>>,
    /// Whether the run that is ready to land has landed: it proposes
    /// moving its issue only then.
    landed: AtomicBool,
    /// Plugins whose entry and data a screen set, whatever their host
    /// half says.
    pinned: Mutex<Vec<(PluginInfo, PluginValue)>>,
    /// What heiko-skills keeps of the app, drawn once as the demo starts.
    skills_app: heiko_luau_plugins::AppView,
    /// heiko-github, and what it keeps of the app with its sign-in as the
    /// demo has it now.
    github: crate::github::GitHub,
    github_now:
        Mutex<(crate::github::State, heiko_luau_plugins::registry::DrawnApp)>,
    // Dropped last: the plugins' files, and the runtime their work runs on.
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
                let project_dir = dir.path().join("projects").join(&repo.name);
                Ok(RepoCtx {
                    id: repo.id.clone(),
                    project: repo.project.clone(),
                    remote: None,
                    folder: None,
                    name: repo.name.clone(),
                    checkout,
                    dir: project_dir.clone(),
                    workspaces: project_dir,
                })
            })
            .collect::<anyhow::Result<Vec<_>>>()?;
        let projects = catalog
            .projects
            .iter()
            .map(|project| heiko_ui_plugin::ProjectCtx {
                id: project.id.clone(),
                name: project.name.clone(),
                repos: project
                    .repos
                    .iter()
                    .filter_map(|id| repos.iter().find(|r| &r.id == id))
                    .cloned()
                    .collect(),
            })
            .collect();
        let settings: Arc<Mutex<SettingsStore>> = Arc::default();
        let (read_s, write_s) = (settings.clone(), settings.clone());
        let saved = SavedSettings::new(
            move |plugin, repo| {
                read_s.lock().expect("not poisoned").read(plugin, repo)
            },
            move |plugin, repo, value| {
                write_s.lock().expect("not poisoned").write(
                    plugin,
                    repo,
                    Some(value),
                );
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
        let cx = UnscopedHostCx::new(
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
            .block_on(heiko_luau_plugins::built_in::loaded())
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
            pushed: Mutex::new(Some(pushed)),
            landed: AtomicBool::new(false),
            pinned: Mutex::default(),
            skills_app,
            github,
            github_now: Mutex::new((signed_in, github_app)),
            runtime,
            _dir: dir,
        })
    }

    /// Undo the two host overrides that demo screens can set.
    #[cfg(feature = "test-harness")]
    pub(crate) fn reset_screen_overrides(&self) {
        self.pinned.lock().expect("not poisoned").clear();
        self.landed.store(false, Ordering::Relaxed);
    }

    /// Shows `info` and `data` for its plugin from now on, in place of
    /// what its host half has.
    pub fn pin(&self, info: PluginInfo, data: PluginValue) {
        self.pinned.lock().expect("not poisoned").push((info, data));
    }

    /// The run that was ready to land has landed: its issue's move is
    /// proposed from here on.
    pub fn landed(&self) {
        self.landed.store(true, Ordering::Relaxed);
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
            hosted::catalog(&self.hosted, &self.cx, |p| self.settings_of(p)),
        );
        plugins.extend(registered);
        if let Some(plugin) =
            plugins.iter_mut().find(|p| p.name == heiko_mcp::NAME)
        {
            let servers = heiko_mcp::demo::servers();
            let count = |st| {
                servers
                    .servers
                    .iter()
                    .filter(|s| s.state.as_deref() == Some(st))
                    .count()
            };
            plugin.description = format!(
                "Connects to external MCP servers — {}.",
                heiko_mcp::ui::summary_with_sign_in(
                    servers.servers.len(),
                    servers.started.then(|| count("connected")),
                    count("needs_auth"),
                    servers.pending.len(),
                )
            );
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
        let github = &self.github_now.lock().expect("not poisoned").1;
        let (info, data) = luau_built_ins(
            &self.built_in,
            &self.skills_app,
            self.github.entry(github.clone()),
        );
        let mut overrides = vec![(info, data)];
        overrides
            .extend(self.pinned.lock().expect("not poisoned").iter().cloned());
        for (info, data) in overrides {
            catalog.plugins.retain(|p| p.name != info.name);
            catalog.plugin_data.insert(info.name.clone(), data);
            catalog.plugins.push(info);
        }
        catalog.plugin_settings = settings;
        catalog.project_plugin_settings = self
            .settings
            .lock()
            .expect("not poisoned")
            .per_repo
            .iter()
            .map(|(repo, plugins)| {
                (
                    repo.clone(),
                    plugins
                        .iter()
                        .map(|(p, v)| {
                            (p.clone(), PluginValue::from_json(v.clone()))
                        })
                        .collect(),
                )
            })
            .collect();
        let landed = self.landed.load(Ordering::Relaxed);
        for repo in &mut catalog.projects {
            if let Some(ctx) = self.cx.project(&repo.id.0) {
                repo.plugins = self.runtime.block_on(hosted::project_data(
                    &self.hosted,
                    ctx,
                    &self.cx,
                ));
            }
            let mut values: BTreeMap<String, Value> = [
                heiko_luau_plugins::names::MEMORY,
                heiko_luau_plugins::names::ISSUES,
                heiko_luau_plugins::names::SUGGESTIONS,
            ]
            .into_iter()
            .filter_map(|plugin| {
                let mut kept =
                    crate::luau_fixture(plugin, "demo")["project_data"]
                        [&repo.id.0]
                        .clone();
                if !landed
                    && let Some(moves) = kept.pointer_mut("/issues/moves")
                {
                    *moves = serde_json::json!([]);
                }
                (!kept.is_null()).then(|| (plugin.to_owned(), kept))
            })
            .collect();
            if repo.name == "heiko-agent" {
                values.insert(
                    heiko_luau_plugins::names::OUTPUTS.to_owned(),
                    crate::luau_fixture(
                        heiko_luau_plugins::names::OUTPUTS,
                        "page",
                    )["project_data"]
                        .clone(),
                );
                repo.plugins.insert(
                    heiko_mcp::NAME.to_owned(),
                    PluginValue::typed(heiko_mcp::demo::servers()),
                );
                repo.plugins.insert(
                    heiko_direnv::NAME.to_owned(),
                    PluginValue::typed(heiko_direnv::ProjectData {
                        envrc: vec!["heiko-agent".to_owned()],
                        direnv: true,
                        ..Default::default()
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
        }
        catalog
    }

    /// How heiko-github's sign-in stands in the demo now.
    pub fn github(&self) -> crate::github::State {
        self.github_now.lock().expect("not poisoned").0
    }

    /// Has heiko-github's sign-in stand as `state` from now on.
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
        self.settings
            .lock()
            .expect("not poisoned")
            .write(plugin, repo, value);
    }

    /// What the plugins push as their work finishes, once.
    pub fn pushed(&self) -> Option<mpsc::UnboundedReceiver<Push>> {
        self.pushed.lock().expect("not poisoned").take()
    }

    fn settings_of(&self, plugin: &dyn ErasedPlugin) -> PluginValue {
        self.settings
            .lock()
            .expect("not poisoned")
            .global
            .get(plugin.name())
            .cloned()
            .map(PluginValue::from_json)
            .unwrap_or_else(|| plugin.default_settings())
    }
}

fn scripted_decide() -> FakeDecider {
    let next = AtomicUsize::new(0);
    FakeDecider::predicates(move |_| {
        SCORES[next.fetch_add(1, Ordering::Relaxed) % SCORES.len()]
    })
}

fn luau_built_ins(
    loaded: &[heiko_luau_plugins::runtime::Loaded],
    skills: &heiko_luau_plugins::AppView,
    github: heiko_luau_plugins::Entry,
) -> (PluginInfo, PluginValue) {
    use heiko_luau_plugins::{
        Entry,
        EntryState,
        Overview,
        PluginOrigin,
        names,
    };
    let plugins: Vec<Entry> = loaded
        .iter()
        .map(|plugin| {
            let declaration = &plugin.declaration;
            if declaration.name == names::GITHUB {
                return github.clone();
            }
            let (app, setup) = match declaration.name.as_str() {
                names::SKILLS => (Some(skills.clone()), None),
                names::MEMORY => {
                    let demo = crate::luau_fixture(names::MEMORY, "demo");
                    (
                        Some(heiko_luau_plugins::AppView {
                            value: demo["app"].clone(),
                            ..Default::default()
                        }),
                        Some(demo["setup"].clone()),
                    )
                }
                _ => (None, None),
            };
            Entry {
                name: declaration.name.clone(),
                description: declaration.description.clone(),
                version: plugin.files.manifest.version.clone(),
                state: EntryState::Active {
                    declaration: Box::new(declaration.clone()),
                    app: app.map(Box::new),
                    origin: PluginOrigin::BuiltIn {
                        setup,
                        overridden: false,
                    },
                },
                tests: Vec::new(),
            }
        })
        .collect();
    let entries = plugins
        .iter()
        .map(|entry| heiko_ui_plugin::CatalogEntry {
            name: entry.name.clone(),
            description: entry.description.clone(),
            group: heiko_ui_plugin::Group::Yours,
            seams: entry
                .declaration()
                .map(heiko_luau_plugins::Declaration::seams)
                .unwrap_or_default(),
            note: None,
            accent: entry.declaration().and_then(|d| d.accent),
        })
        .collect();
    let active = plugins.len();
    let overview = Overview {
        commit: None,
        projects: Vec::new(),
        own_project: None,
        title_policy: None,
        plugins,
        error: None,
    };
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
            let (prefix, embed_proj) = match params.get("project") {
                Some(repo) => (repo.as_str(), Some(repo.as_str())),
                None if page == "notes" => ("you", None),
                None => return None,
            };
            let tree = params
                .get("note")
                .map(|n| &demo["pages"][format!("{prefix}/{n}")])
                .filter(|t| !t.is_null())
                .unwrap_or(&demo["pages"][prefix]);
            if tree.is_null() {
                return None;
            }
            match embed_proj {
                Some(repo) => ui::embed_project(tree, &luau, repo),
                None => ui::embed_app(tree, &luau),
            }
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
            .block_on(
                scoped.save_settings_in("proj-a", &json!({ "project": "a" })),
            )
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

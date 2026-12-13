//! Luau-scripted demo host for `heiko --demo` and `heiko --demo-script <path>`.
//!
//! Runs a Luau script directly against a live `HeadlessWorkspace`-backed
//! [`RuneShellState`] so interactive demos (onboarding, model selection,
//! repo cloning, run streaming, steering, cancellation) can be authored
//! purely in Luau without starting the real host or touching user config.

use std::{
    path::Path,
    sync::{Arc, Mutex},
};

use anyhow::{Context, Result, anyhow};
use heiko_agent::{
    event::{RunEvent, StopReason},
    tool::RunId,
};
use heiko_ui_rune::RuneShellState;
use heiko_ui_state::{
    catalog::{Catalog, Project, Repo},
    models::{Effort, ModelChoice, ModelOption},
    route::Route,
    setup::SetupStep,
    update::HostUpdate,
    view::{RunStatus, RunView},
};
use mlua::{Lua, LuaSerdeExt, RegistryKey, Table, Value as LuaValue};
use serde_json::Value;

const DEFAULT_DEMO_LUAU: &str = include_str!("default_demo.luau");

enum DemoEffect {
    HostUpdate(Box<HostUpdate>),
    RunEvent(RunEvent),
    Navigate(Route),
    StartSetup(SetupStep),
}

/// Live Luau-backed fake host that drives a [`RuneShellState`].
pub struct ScriptedDemoHost {
    lua: Lua,
    module_key: RegistryKey,
    demo_key: RegistryKey,
    queue: Arc<Mutex<Vec<DemoEffect>>>,
}

impl ScriptedDemoHost {
    /// Creates the default built-in Luau demo host.
    pub fn default_demo() -> Result<Self> {
        Self::from_source(DEFAULT_DEMO_LUAU, "default_demo.luau")
    }

    /// Loads a custom Luau demo script from disk.
    pub fn from_file(path: &Path) -> Result<Self> {
        let source = std::fs::read_to_string(path).with_context(|| {
            format!("cannot read demo script {}", path.display())
        })?;
        let name = path.display().to_string();
        Self::from_source(&source, &name)
    }

    /// Compiles and loads a Luau demo script from source text.
    pub fn from_source(source: &str, name: &str) -> Result<Self> {
        let lua = Lua::new();
        let queue: Arc<Mutex<Vec<DemoEffect>>> =
            Arc::new(Mutex::new(Vec::new()));
        let demo_table = build_demo_api(&lua, Arc::clone(&queue))
            .map_err(|err| anyhow!("failed to build demo API: {err}"))?;
        let demo_key = lua
            .create_registry_value(demo_table)
            .map_err(|err| anyhow!("failed to register demo API: {err}"))?;

        let module: Table =
            lua.load(source).set_name(name).eval().map_err(|err| {
                anyhow!("demo script {name} failed to load: {err}")
            })?;
        let module_key = lua
            .create_registry_value(module)
            .map_err(|err| anyhow!("failed to register demo module: {err}"))?;

        Ok(Self {
            lua,
            module_key,
            demo_key,
            queue,
        })
    }

    /// Runs the script's `init(demo)` hook (if present) and applies its effects.
    pub fn init(
        &mut self,
        state: &mut RuneShellState,
        now_nanos: u64,
    ) -> Result<()> {
        let module: Table = self
            .lua
            .registry_value(&self.module_key)
            .map_err(|err| anyhow!("missing demo module: {err}"))?;
        let demo: Table = self
            .lua
            .registry_value(&self.demo_key)
            .map_err(|err| anyhow!("missing demo API: {err}"))?;
        if let Ok(init_fn) = module.get::<mlua::Function>("init") {
            init_fn
                .call::<()>(demo)
                .map_err(|err| anyhow!("demo init() failed: {err}"))?;
        }
        self.flush(state, now_nanos);
        Ok(())
    }

    /// Drains workspace events from `state`, passes them to `on_event(demo, ev)`,
    /// and applies any queued effects back onto `state`.
    pub fn poll(&mut self, state: &mut RuneShellState, now_nanos: u64) -> bool {
        let events = state.take_workspace_events();

        let _ = state.take_events();
        if events.is_empty() {
            return self.flush(state, now_nanos);
        }

        let Ok(module) = self.lua.registry_value::<Table>(&self.module_key)
        else {
            return false;
        };
        let Ok(demo) = self.lua.registry_value::<Table>(&self.demo_key) else {
            return false;
        };
        if let Ok(on_event) = module.get::<mlua::Function>("on_event") {
            for ev in events {
                let Ok(json_ev) = serde_json::to_value(&ev) else {
                    continue;
                };
                let Ok(lua_ev) = self.lua.to_value(&json_ev) else {
                    continue;
                };
                if let Err(err) = on_event.call::<()>((demo.clone(), lua_ev)) {
                    eprintln!("heiko --demo: on_event error: {err}");
                }
            }
        }
        self.flush(state, now_nanos)
    }

    fn flush(&self, state: &mut RuneShellState, now_nanos: u64) -> bool {
        let effects: Vec<DemoEffect> = {
            let Ok(mut q) = self.queue.lock() else {
                return false;
            };
            std::mem::take(&mut *q)
        };
        if effects.is_empty() {
            return false;
        }
        for effect in effects {
            match effect {
                DemoEffect::HostUpdate(update) => {
                    state.apply_host_update(&update, now_nanos);
                }
                DemoEffect::RunEvent(event) => {
                    state.apply_run_event(&event, now_nanos);
                }
                DemoEffect::Navigate(route) => {
                    state.navigate_workspace(route);
                }
                DemoEffect::StartSetup(step) => {
                    state.update_workspace(|ws| {
                        let events = ws.start_setup(step);
                        ((), events)
                    });
                }
            }
        }
        true
    }
}

fn build_demo_api(
    lua: &Lua,
    queue: Arc<Mutex<Vec<DemoEffect>>>,
) -> mlua::Result<Table> {
    let api = lua.create_table()?;

    {
        let queue = Arc::clone(&queue);
        api.set(
            "seed_catalog",
            lua.create_function(move |lua, spec_val: LuaValue| {
                let spec: Value = lua.from_value(spec_val)?;
                let catalog = catalog_from_spec(&spec);
                if let Ok(mut q) = queue.lock() {
                    q.push(DemoEffect::HostUpdate(Box::new(
                        HostUpdate::Catalog(Box::new(catalog)),
                    )));
                }
                Ok(())
            })?,
        )?;
    }

    {
        let queue = Arc::clone(&queue);
        api.set(
            "seed_run",
            lua.create_function(move |lua, spec_val: LuaValue| {
                let spec: Value = lua.from_value(spec_val)?;
                let view = run_from_spec(&spec);
                if let Ok(mut q) = queue.lock() {
                    q.push(DemoEffect::HostUpdate(Box::new(HostUpdate::Run(
                        Box::new(view),
                    ))));
                }
                Ok(())
            })?,
        )?;
    }

    {
        let queue = Arc::clone(&queue);
        api.set(
            "host_update",
            lua.create_function(move |lua, update_val: LuaValue| {
                let raw: Value = lua.from_value(update_val)?;
                let update: HostUpdate = serde_json::from_value(raw)
                    .map_err(|err| mlua::Error::external(err.to_string()))?;
                if let Ok(mut q) = queue.lock() {
                    q.push(DemoEffect::HostUpdate(Box::new(update)));
                }
                Ok(())
            })?,
        )?;
    }

    {
        let queue = Arc::clone(&queue);
        api.set(
            "run_event",
            lua.create_function(move |lua, event_val: LuaValue| {
                let raw: Value = lua.from_value(event_val)?;
                let event: RunEvent = serde_json::from_value(raw)
                    .map_err(|err| mlua::Error::external(err.to_string()))?;
                if let Ok(mut q) = queue.lock() {
                    q.push(DemoEffect::RunEvent(event));
                }
                Ok(())
            })?,
        )?;
    }

    {
        let queue = Arc::clone(&queue);
        api.set(
            "navigate",
            lua.create_function(move |_, target: String| {
                if let Ok(mut q) = queue.lock() {
                    match target.as_str() {
                        "setup:welcome" => {
                            q.push(DemoEffect::StartSetup(SetupStep::Welcome));
                        }
                        "setup:repos" => {
                            q.push(DemoEffect::StartSetup(SetupStep::Repos));
                        }
                        "setup:ready" => {
                            q.push(DemoEffect::StartSetup(SetupStep::Ready));
                        }
                        "new-run" | "new" => {
                            q.push(DemoEffect::Navigate(Route::NewRun));
                        }
                        "inbox" => {
                            q.push(DemoEffect::Navigate(Route::Inbox {
                                done: false,
                                item: None,
                            }));
                        }
                        "models" => {
                            q.push(DemoEffect::Navigate(Route::Models));
                        }
                        "plugins" => {
                            q.push(DemoEffect::Navigate(Route::Plugins));
                        }
                        "repositories" => {
                            q.push(DemoEffect::Navigate(Route::Repositories));
                        }
                        _ => {
                            if let Some(run_id) = target.strip_prefix("run:") {
                                q.push(DemoEffect::Navigate(Route::Run(
                                    RunId(run_id.into()),
                                )));
                            }
                        }
                    }
                }
                Ok(())
            })?,
        )?;
    }

    Ok(api)
}

fn catalog_from_spec(spec: &Value) -> Catalog {
    let mut catalog = Catalog {
        agent: spec["agent"].as_str().unwrap_or("coder").to_owned(),
        pull_requests: spec["pull_requests"].as_bool().unwrap_or(false),
        ..Default::default()
    };
    catalog.models.access.signed_in =
        spec["signed_in"].as_bool().unwrap_or(false);

    if let Some(models) = spec["models"].as_array() {
        for m in models {
            let id = m["id"].as_str().unwrap_or_default().to_owned();
            if id.is_empty() {
                continue;
            }
            let provider =
                m["provider"].as_str().unwrap_or("openai").to_owned();
            let name = m["name"].as_str().map(str::to_owned);
            let context = m["context"].as_u64().unwrap_or(200_000);
            catalog.models.options.push(ModelOption {
                id,
                name,
                context,
                reasoning: false,
                speeds: Vec::new(),
                efforts: Vec::new(),
                provider: provider.clone(),
                provider_label: provider,
                tier: None,
            });
        }
        if let Some(first) = catalog.models.options.first() {
            let default_id = spec["default_model"]
                .as_str()
                .unwrap_or(&first.id)
                .to_owned();
            let agent = catalog.agent.clone();
            catalog.models.settings.set_default(
                &agent,
                ModelChoice::new(default_id, Effort::Medium),
            );
        }
    }

    if let Some(projects) = spec["projects"].as_array() {
        for p in projects {
            let id = p["id"].as_str().unwrap_or_default();
            let name = p["name"].as_str().unwrap_or(id);
            if id.is_empty() {
                continue;
            }
            let mut repo_ids = Vec::new();
            if let Some(repos) = p["repos"].as_array() {
                for r in repos {
                    let rname = r["name"]
                        .as_str()
                        .or_else(|| r.as_str())
                        .unwrap_or_default();
                    if rname.is_empty() {
                        continue;
                    }
                    let mut repo = Repo::new(rname, "");
                    repo.project = id.into();
                    if let Some(trunk) = r["branch"].as_str() {
                        repo.trunk = Some(trunk.to_owned());
                    }
                    repo_ids.push(repo.id.clone());
                    catalog.repos.push(repo);
                }
            }
            catalog.projects.push(Project {
                id: id.into(),
                name: name.to_owned(),
                repos: repo_ids,
                plugins: Default::default(),
                hidden: false,
            });
        }
    }

    catalog
}

fn run_from_spec(spec: &Value) -> RunView {
    let id = spec["id"].as_str().unwrap_or("demo-1");
    let title = spec["title"].as_str().unwrap_or("Demo run");
    let agent = spec["agent"].as_str().unwrap_or("coder");
    let model = spec["model"].as_str().unwrap_or("gpt-6.2-sol");
    let project = spec["project"].as_str().unwrap_or_default();
    let prompt = spec["prompt"].as_str().unwrap_or(title);
    let messages = vec![heiko_ai::message::Message::User(
        heiko_ai::message::UserMessage {
            content: heiko_ai::message::UserContent::Text(prompt.to_owned()),
            timestamp: 0,
        },
    )];
    let mut view = RunView::from_messages(
        RunId(id.into()),
        title,
        agent,
        model,
        &messages,
    );
    view.project = project.into();
    // The launch request the run answers (issue #102).
    view.fork_request = spec["request"].as_str().map(str::to_owned);
    view.status = match spec["status"].as_str() {
        Some("done") => RunStatus::Finished(StopReason::Stop),
        Some("cancelled") => RunStatus::Finished(StopReason::Cancelled),
        _ => RunStatus::Running,
    };
    view
}

#[cfg(test)]
mod tests {
    use heiko_ui_rune::{ShellAction, ShellRoute};

    use super::*;

    #[test]
    fn single_workspace_delivery_scripted_demo_handles_the_workspace_intents() {
        let mut state = RuneShellState::new_workspace(1440.0);
        let mut host =
            ScriptedDemoHost::default_demo().expect("default demo loads");
        host.init(&mut state, 1).expect("default demo initializes");

        assert!(
            state.projects.iter().any(|p| p.id == "acme-app"),
            "default demo seeds acme-app project"
        );
        assert!(
            state.runs.iter().any(|r| r.id == "demo-1"),
            "default demo seeds demo-1 run"
        );
        assert_eq!(state.route, ShellRoute::Run("demo-1".to_owned()));

        // Start a new run via ShellAction::SubmitPrompt and let the Luau host react.
        state.navigate_workspace(Route::NewRun);
        state.set_composer_text("Write integration tests".to_owned());
        state.apply(ShellAction::SubmitPrompt);
        assert!(host.poll(&mut state, 2), "Luau host reacts to NewRun");
        assert!(
            state.runs.iter().any(|r| r.id == "demo-3"),
            "Luau host creates demo-3 run"
        );
        assert_eq!(state.route, ShellRoute::Run("demo-3".to_owned()));
        host.poll(&mut state, 2);
        assert_eq!(
            state
                .runs
                .iter()
                .filter(|run| run.id.starts_with("demo-"))
                .count(),
            3
        );

        // Steer the run via Say.
        state.set_composer_text("Include edge cases".to_owned());
        state.apply(ShellAction::SubmitPrompt);
        assert!(host.poll(&mut state, 3), "Luau host reacts to Say");

        // Cancel the run via StopActiveRun.
        state.apply(ShellAction::StopActiveRun);
        assert!(host.poll(&mut state, 4), "Luau host reacts to Cancel");
    }

    #[test]
    fn custom_luau_onboarding_script_drives_setup_end_to_end() {
        let script = r#"
            local M = {}
            function M.init(demo)
                demo.navigate("setup:welcome")
            end
            function M.on_event(demo, ev)
                if ev == "RefreshRepos" then
                    demo.host_update({
                        Setup = {
                            Repos = {
                                { name = "org/app", description = "App", branch = "main", selected = false },
                            },
                        },
                    })
                end
            end
            return M
        "#;
        let mut state = RuneShellState::new_workspace(1440.0);
        let mut host =
            ScriptedDemoHost::from_source(script, "custom_onboarding.luau")
                .expect("custom script loads");
        host.init(&mut state, 1).expect("custom script initializes");
        assert!(state.route_debug().contains("Setup(Welcome)"));
    }
}

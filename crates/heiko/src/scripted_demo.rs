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
        let lua = heiko_luau::vm::VmConfig::new()
            .build()
            .map_err(|err| anyhow!("failed to build demo VM: {err}"))?;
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
                    state.apply_run_event(&event);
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

fn push_effect(queue: &Mutex<Vec<DemoEffect>>, effect: DemoEffect) {
    if let Ok(mut q) = queue.lock() {
        q.push(effect);
    }
}

fn build_demo_api(
    lua: &Lua,
    queue: Arc<Mutex<Vec<DemoEffect>>>,
) -> mlua::Result<Table> {
    let api = lua.create_table()?;

    let q = Arc::clone(&queue);
    api.set(
        "seed_catalog",
        lua.create_function(move |lua, spec_val: LuaValue| {
            let spec: Value = lua.from_value(spec_val)?;
            push_effect(
                &q,
                DemoEffect::HostUpdate(Box::new(HostUpdate::Catalog(
                    Box::new(
                        heiko_demo::fixtures::catalog(&spec)
                            .map_err(mlua::Error::external)?,
                    ),
                ))),
            );
            Ok(())
        })?,
    )?;

    let q = Arc::clone(&queue);
    api.set(
        "seed_run",
        lua.create_function(move |lua, spec_val: LuaValue| {
            let spec: Value = lua.from_value(spec_val)?;
            push_effect(
                &q,
                DemoEffect::HostUpdate(Box::new(HostUpdate::started(
                    run_from_spec(&spec).map_err(mlua::Error::external)?,
                    spec["request"].as_str().map(str::to_owned),
                ))),
            );
            Ok(())
        })?,
    )?;

    let q = Arc::clone(&queue);
    api.set(
        "host_update",
        lua.create_function(move |lua, update_val: LuaValue| {
            let raw: Value = lua.from_value(update_val)?;
            let update: HostUpdate = serde_json::from_value(raw)
                .map_err(|err| mlua::Error::external(err.to_string()))?;
            push_effect(&q, DemoEffect::HostUpdate(Box::new(update)));
            Ok(())
        })?,
    )?;

    let q = Arc::clone(&queue);
    api.set(
        "run_event",
        lua.create_function(move |lua, event_val: LuaValue| {
            let raw: Value = lua.from_value(event_val)?;
            let event: RunEvent = serde_json::from_value(raw)
                .map_err(|err| mlua::Error::external(err.to_string()))?;
            push_effect(&q, DemoEffect::RunEvent(event));
            Ok(())
        })?,
    )?;

    api.set(
        "navigate",
        lua.create_function(move |_, target: String| {
            let effect = match target.as_str() {
                "setup:welcome" => {
                    Some(DemoEffect::StartSetup(SetupStep::Welcome))
                }
                "setup:repos" => Some(DemoEffect::StartSetup(SetupStep::Repos)),
                "setup:ready" => Some(DemoEffect::StartSetup(SetupStep::Ready)),
                "new-run" | "new" => Some(DemoEffect::Navigate(Route::NewRun)),
                "inbox" => Some(DemoEffect::Navigate(Route::Inbox {
                    done: false,
                    item: None,
                })),
                "models" => Some(DemoEffect::Navigate(Route::Models)),
                "plugins" => Some(DemoEffect::Navigate(Route::Plugins)),
                "repositories" => {
                    Some(DemoEffect::Navigate(Route::Repositories))
                }
                _ => target.strip_prefix("run:").map(|id| {
                    DemoEffect::Navigate(Route::Run(RunId(id.into())))
                }),
            };
            if let Some(effect) = effect {
                push_effect(&queue, effect);
            }
            Ok(())
        })?,
    )?;

    Ok(api)
}

fn run_from_spec(spec: &Value) -> Result<RunView, String> {
    let id = spec["id"].as_str().unwrap_or("demo-1");
    let title = spec["title"].as_str().unwrap_or("Demo run");
    let agent = spec["agent"].as_str().unwrap_or("coder");
    let model = spec["model"].as_str().unwrap_or("gpt-6.2-sol");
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
    heiko_demo::fixtures::set_origin(&mut view, spec)?;
    // The launch request the run answers (issue #102).
    view.status = match spec["status"].as_str() {
        Some("done") => RunStatus::Finished(StopReason::Stop),
        Some("cancelled") => RunStatus::Finished(StopReason::Cancelled),
        _ => RunStatus::Running,
    };
    Ok(view)
}

#[cfg(test)]
mod tests {
    use heiko_ui_rune::{Route, ShellAction};

    use super::*;

    #[test]
    fn single_workspace_delivery_scripted_demo_handles_the_workspace_intents() {
        let mut state = RuneShellState::new_workspace(1440.0);
        let mut host =
            ScriptedDemoHost::default_demo().expect("default demo loads");
        host.init(&mut state, 1).expect("default demo initializes");

        state.with_workspace(|ws| {
            let catalog = &ws.synced.catalog;
            assert_eq!(catalog.projects.len(), 2);
            assert_eq!(catalog.repos.len(), 3);
            let run = ws
                .synced
                .runs
                .iter()
                .find(|r| r.id.0.as_ref() == "demo-1")
                .unwrap();
            assert_eq!(run.project, heiko_ui_plugin::OwnerId::Personal);
            assert_eq!(
                run.checkout.as_ref(),
                Some(&catalog.repo("acme/api").unwrap().id)
            );
        });
        assert_eq!(state.route(), Route::run_id("demo-1"));

        // Start a new run via ShellAction::SubmitPrompt and let the Luau host react.
        state.navigate_workspace(Route::NewRun);
        state.set_composer_text("Write integration tests".to_owned());
        state.apply(ShellAction::SubmitPrompt);
        assert!(host.poll(&mut state, 2), "Luau host reacts to NewRun");
        assert!(
            state.with_workspace(|ws| {
                ws.synced.runs.iter().any(|r| r.id.0.as_ref() == "demo-3")
            }),
            "Luau host creates demo-3 run"
        );
        assert_eq!(state.route(), Route::run_id("demo-3"));
        host.poll(&mut state, 2);
        assert_eq!(
            state.with_workspace(|ws| {
                ws.synced
                    .runs
                    .iter()
                    .filter(|run| run.id.0.starts_with("demo-"))
                    .count()
            }),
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

//! A plugin's actor (ADR 0056): one VM kept as long as its model, taking
//! one message a step.
//!
//! - **The VM** has every safe library but the clock and randomness, the
//!   pure globals (`json`, `array`), and a `require` over the plugin's own
//!   modules. It reaches nothing: what a hook does outside it is a
//!   command it gives, which the host carries out.
//! - **A step** is `heiko._actor`'s `deliver`, in Luau, so the host and the
//!   test harness run the same code. It runs to its end, an await, or its
//!   deadline, which fails it.
//! - **Drawing** (`view`, a card, a page) reads a frozen copy of the
//!   model and waits on nothing.

use std::{
    collections::BTreeMap,
    sync::Arc,
    time::{Duration, Instant},
};

use heiko_luau::{
    value::{from_lua, to_lua},
    vm::{
        Budget,
        BudgetGuard,
        DEFAULT_MEMORY_LIMIT,
        ModuleEntry,
        RequireOptions,
        TripReason,
        VmConfig,
        install_require,
    },
};
use mlua::{Function, Lua, Table, Value as LuaValue};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::runtime::Modules;

/// Startup budget for loading a plugin's modules and building its actor.
const LOAD_LIMIT: Duration = Duration::from_secs(5);
/// Rollback budget for restoring the model after a tripped interrupt.
const ROLLBACK_LIMIT: Duration = Duration::from_millis(500);

/// What a hook gives the host to carry out: the host call it makes, and
/// its args. `all` carries several, answered together.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Command {
    pub op: String,
    #[serde(default)]
    pub args: Value,
}

/// How a hook ended: what it returned, or why it failed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Ended {
    Value { value: Value },
    Error { error: String },
}

/// What one step did.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Step {
    /// The model after it.
    pub model: Value,
    /// Whether it changed the model.
    pub changed: bool,
    /// The hooks that ended in it, by id.
    pub ended: BTreeMap<String, Ended>,
    /// The command each hook it left waiting awaits, by id.
    pub waits: BTreeMap<String, Command>,
    /// The commands it gave that need no answer, in order.
    pub given: Vec<Command>,
    pub logs: Vec<String>,
    /// Why what it gave could not be carried out, when it could not: the
    /// hooks it ended failed, and those it left waiting are answered
    /// with it.
    pub not_given: Option<String>,
}

/// A command's answer, as the hook that awaits it gets it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Answer {
    pub ok: bool,
    #[serde(default)]
    pub values: Vec<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl Answer {
    pub fn values(values: Vec<Value>) -> Self {
        Self {
            ok: true,
            values,
            error: None,
        }
    }

    pub fn of(value: Value) -> Self {
        Self::values(vec![value])
    }

    pub fn failed(error: impl Into<String>) -> Self {
        Self {
            ok: false,
            values: Vec::new(),
            error: Some(error.into()),
        }
    }

    /// The message that gives it to the hook `id`.
    pub fn to(self, id: &str) -> Message {
        Message::Answer {
            id: id.to_owned(),
            ok: self.ok,
            values: self.values,
            error: self.error,
        }
    }
}

/// A message for a model's mailbox.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Message {
    /// Starts the hook at `path` as `id`, with `input` and `env`.
    Call {
        id: String,
        path: Vec<String>,
        #[serde(default)]
        input: Value,
        #[serde(default)]
        env: Value,
    },
    /// The answer to what `id` awaits.
    Answer {
        id: String,
        ok: bool,
        #[serde(default)]
        values: Vec<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Ends `id`, its await raising `why`.
    Cancel { id: String, why: String },
}

impl Message {
    /// The hook it is for.
    pub fn id(&self) -> &str {
        match self {
            Self::Call { id, .. }
            | Self::Answer { id, .. }
            | Self::Cancel { id, .. } => id,
        }
    }
}

/// A plugin's VM, its modules loaded and its actor made.
pub struct Actor {
    lua: Lua,
    actor: Table,
    guard: Arc<BudgetGuard>,
    /// Whose it is: the name its time on the thread is kept under.
    name: String,
}

impl std::fmt::Debug for Actor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Actor").finish_non_exhaustive()
    }
}

impl Actor {
    /// The actor of the plugin whose entry module is `entry`, among
    /// `modules`, on `model`.
    pub fn new(
        modules: &Modules,
        entry: &str,
        model: &Value,
    ) -> Result<Self, String> {
        let sources: BTreeMap<String, ModuleEntry> = modules
            .iter()
            .map(|(name, definition)| {
                (name.clone(), ModuleEntry::from_definition(definition))
            })
            .collect();
        let lua = VmConfig::new()
            .with_deterministic(true)
            .with_memory_limit(Some(DEFAULT_MEMORY_LIMIT))
            .build_with(|lua| {
                heiko_luau::install_pure_globals(lua)?;
                install_require(lua, sources, RequireOptions::default())
            })
            .map_err(|error| heiko_luau::error_text(&error))?;
        let guard = Arc::new(BudgetGuard::new());
        guard.install(&lua);
        guard.arm(Budget {
            timeout: Some(LOAD_LIMIT),
            ..Budget::default()
        });
        let loaded = (|| -> mlua::Result<Table> {
            let require: Function = lua.globals().get("require")?;
            let heiko: Table = require.call("heiko")?;
            let plugin: LuaValue = require.call(entry)?;
            let make: Function = heiko.get("_actor")?;
            make.call((plugin, to_lua(&lua, model)?))
        })();
        guard.disarm();
        let actor = loaded.map_err(|error| heiko_luau::error_text(&error))?;
        Ok(Self {
            lua,
            actor,
            guard,
            name: "plugin".into(),
        })
    }

    /// The actor, its time kept under `name` (`heiko-perf`).
    pub fn named(mut self, name: &str) -> Self {
        self.name = name.to_owned();
        self
    }

    /// The plugin name this actor runs under.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Takes `message` in one step, which may run for `limit`.
    pub fn deliver(
        &self,
        message: &Message,
        limit: Duration,
    ) -> Result<Step, String> {
        self.deliver_with_cancel(message, limit, None)
    }

    /// Takes `message` in one step, bounded by `limit` and `cancel`.
    pub fn deliver_with_cancel(
        &self,
        message: &Message,
        limit: Duration,
        cancel: Option<CancellationToken>,
    ) -> Result<Step, String> {
        let before = self.model().ok();
        let message_json =
            serde_json::to_value(message).map_err(|error| error.to_string())?;
        let (ran, tripped) = self.with_limit(limit, cancel, || {
            let deliver: Function = self.actor.get("deliver")?;
            deliver.call::<LuaValue>(to_lua(&self.lua, &message_json)?)
        });
        if let Some(reason) = tripped {
            // The CPU limit or cancellation tripped (whether Luau caught it
            // in `pcall` / `coroutine.resume` or aborted `deliver` itself);
            // roll the model and in-flight coroutine back from Rust and
            // report the timeout/cancellation cleanly as the step's error.
            if let Some(before) = before.as_ref() {
                let _ = self.restore_with_drop(before, Some(message.id()));
            }
            let err = match reason {
                TripReason::Cancelled => "it was cancelled".to_owned(),
                TripReason::Timeout | TripReason::Instructions => {
                    format!("it ran past its {} ms", limit.as_millis())
                }
            };
            let mut ended = BTreeMap::new();
            ended.insert(message.id().to_owned(), Ended::Error { error: err });
            return Ok(Step {
                model: before.unwrap_or_else(|| json!({})),
                changed: false,
                ended,
                ..Step::default()
            });
        }
        match ran {
            Ok(value) => step_of(&self.lua, &value),
            Err(error) => {
                if let Some(before) = before.as_ref() {
                    let _ = self.restore_with_drop(before, Some(message.id()));
                }
                Err(error)
            }
        }
    }

    /// Restores the actor's in-memory model to `model` (used after a hard
    /// interrupt or a failed `executor.give()`).
    pub fn restore(&self, model: &Value) -> Result<(), String> {
        self.restore_with_drop(model, None)
    }

    fn restore_with_drop(
        &self,
        model: &Value,
        drop_id: Option<&str>,
    ) -> Result<(), String> {
        let (res, _) = self.with_limit(ROLLBACK_LIMIT, None, || {
            let restore: Function = self.actor.get("restore")?;
            restore.call::<()>((to_lua(&self.lua, model)?, drop_id))
        });
        res
    }

    /// What the drawing at `path` draws, for `limit`, from a frozen copy
    /// of the model.
    pub fn draw(
        &self,
        path: &[String],
        input: Option<&Value>,
        env: &Value,
        limit: Duration,
    ) -> Result<Value, String> {
        let (res, tripped) = self.with_limit(limit, None, || {
            let draw: Function = self.actor.get("draw")?;
            let input = match input {
                Some(input) => to_lua(&self.lua, input)?,
                None => LuaValue::Nil,
            };
            draw.call::<LuaValue>((
                to_lua(&self.lua, &json!(path))?,
                input,
                to_lua(&self.lua, env)?,
            ))
        });
        if tripped.is_some() {
            return Err(format!("it ran past its {} ms", limit.as_millis()));
        }
        let value = res?;
        from_lua(&self.lua, &value).map_err(|error| error.to_string())
    }

    /// The model as it is.
    pub fn model(&self) -> Result<Value, String> {
        let (res, tripped) = self.with_limit(ROLLBACK_LIMIT, None, || {
            self.actor.get::<LuaValue>("model")
        });
        if tripped.is_some() {
            return Err("reading the model ran past its limit".into());
        }
        let model = res?;
        from_lua(&self.lua, &model).map_err(|error| error.to_string())
    }

    /// The command each hook under way awaits, by id.
    pub fn waiting(&self) -> Result<BTreeMap<String, Command>, String> {
        let (res, tripped) =
            self.with_limit(Duration::from_secs(1), None, || {
                let waiting: Function = self.actor.get("waiting")?;
                waiting.call::<LuaValue>(())
            });
        if tripped.is_some() {
            return Err("reading waiting hooks ran past its limit".into());
        }
        let value = res?;
        let value =
            from_lua(&self.lua, &value).map_err(|error| error.to_string())?;
        commands_by_id(&value)
    }

    fn with_limit<T>(
        &self,
        limit: Duration,
        cancel: Option<CancellationToken>,
        run: impl FnOnce() -> mlua::Result<T>,
    ) -> (Result<T, String>, Option<TripReason>) {
        self.guard.arm(Budget {
            timeout: Some(limit),
            instructions: None,
            cancel,
        });
        // The thread is the VM's alone meanwhile: what a slow plugin
        // costs whatever else runs there.
        let started = Instant::now();
        let result = run();
        heiko_perf::record("luau", &self.name, started.elapsed());
        let tripped = self.guard.disarm();
        let mapped = result.map_err(|error| heiko_luau::error_text(&error));
        (mapped, tripped)
    }
}

fn step_of(lua: &Lua, value: &LuaValue) -> Result<Step, String> {
    let LuaValue::Table(table) = value else {
        return Err("the actor gave no step".into());
    };
    let field = |name: &str| -> Result<Value, String> {
        let lua_value: LuaValue =
            table.get(name).map_err(|error| error.to_string())?;
        from_lua(lua, &lua_value)
    };
    let ended = match field("ended")? {
        Value::Object(map) => map
            .into_iter()
            .map(|(id, ended)| {
                serde_json::from_value(ended)
                    .map(|ended| (id, ended))
                    .map_err(|error| error.to_string())
            })
            .collect::<Result<_, _>>()?,
        _ => BTreeMap::new(),
    };
    let commands = |value: Value| -> Result<Vec<Command>, String> {
        match value {
            Value::Array(items) => items
                .into_iter()
                .map(|item| {
                    serde_json::from_value(item)
                        .map_err(|error| error.to_string())
                })
                .collect(),
            _ => Ok(Vec::new()),
        }
    };
    Ok(Step {
        model: field("model")?,
        changed: field("changed")? == Value::Bool(true),
        ended,
        waits: commands_by_id(&field("waits")?)?,
        given: commands(field("given")?)?,
        logs: match field("logs")? {
            Value::Array(lines) => lines
                .into_iter()
                .filter_map(|line| line.as_str().map(str::to_owned))
                .collect(),
            _ => Vec::new(),
        },
        not_given: None,
    })
}

fn commands_by_id(value: &Value) -> Result<BTreeMap<String, Command>, String> {
    match value {
        Value::Object(map) => map
            .iter()
            .map(|(id, command)| {
                serde_json::from_value(command.clone())
                    .map(|command| (id.clone(), command))
                    .map_err(|error| error.to_string())
            })
            .collect(),
        _ => Ok(BTreeMap::new()),
    }
}

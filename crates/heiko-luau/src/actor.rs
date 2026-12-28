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

use mlua::{Function, Lua, Table, Value as LuaValue};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::{
    module::Definition,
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

/// Named Luau module definitions loaded into an [`Actor`].
pub type Modules = BTreeMap<String, Definition>;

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

/// A plugin can raise any text, including a host error verbatim.
/// Only the VM or the host can report a host failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HookError {
    Raised(String),
    Host(String),
}

impl std::fmt::Display for HookError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Raised(message) | Self::Host(message) => f.write_str(message),
        }
    }
}

pub type HookResult<T = Value> = Result<T, HookError>;

/// What one step did.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Step {
    /// The model after it.
    pub model: Value,
    /// Whether it changed the model.
    pub changed: bool,
    /// The hooks that ended in it, by id.
    pub ended: BTreeMap<String, HookResult>,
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
            .with_memory_limit(Some(DEFAULT_MEMORY_LIMIT))
            .build_with(|lua| {
                crate::install_pure_globals(lua)?;
                install_require(lua, sources, RequireOptions::default())
            })
            .map_err(|error| crate::error_text(&error))?;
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
        let actor = loaded.map_err(|error| crate::error_text(&error))?;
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
        let (ran, tripped) = self.with_limit(limit, cancel, || {
            let deliver: Function = self.actor.get("deliver")?;
            let msg = message_to_lua(&self.lua, message)?;
            deliver.call::<LuaValue>(msg)
        });
        if let Some(reason) = tripped {
            // The CPU limit or cancellation tripped (whether Luau caught it
            // in `pcall` / `coroutine.resume` or aborted `deliver` itself);
            // roll the model and in-flight coroutine back in-VM and report
            // the timeout/cancellation cleanly as the step's error.
            let _ = self.rollback_with_drop(Some(message.id()));
            let model = self.model().unwrap_or_else(|_| json!({}));
            let err = match reason {
                TripReason::Cancelled => "it was cancelled".to_owned(),
                TripReason::Timeout | TripReason::Instructions => {
                    format!("it ran past its {} ms", limit.as_millis())
                }
            };
            let mut ended = BTreeMap::new();
            ended.insert(message.id().to_owned(), Err(HookError::Host(err)));
            return Ok(Step {
                model,
                changed: false,
                ended,
                ..Step::default()
            });
        }
        match ran {
            Ok(value) => step_of(&self.lua, &value, message),
            Err(error) => {
                let _ = self.rollback_with_drop(Some(message.id()));
                Err(error)
            }
        }
    }

    /// Restores the actor's in-memory model to `model` (used after a hard
    /// interrupt or a failed `executor.give()`).
    pub fn restore(&self, model: &Value) -> Result<(), String> {
        self.restore_with_drop(model, None)
    }

    fn rollback_with_drop(&self, drop_id: Option<&str>) -> Result<(), String> {
        let (res, _) = self.with_limit(ROLLBACK_LIMIT, None, || {
            let rollback: Function = self.actor.get("rollback")?;
            rollback.call::<()>(drop_id)
        });
        res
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
            let path_table = self
                .lua
                .create_sequence_from(path.iter().map(String::as_str))?;
            let input = match input {
                Some(input) => to_lua(&self.lua, input)?,
                None => LuaValue::Nil,
            };
            draw.call::<LuaValue>((path_table, input, to_lua(&self.lua, env)?))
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
        commands_by_id_from_lua(&self.lua, &value)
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
        let mapped = result.map_err(|error| crate::error_text(&error));
        (mapped, tripped)
    }
}

fn message_to_lua(lua: &Lua, message: &Message) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    match message {
        Message::Call {
            id,
            path,
            input,
            env,
        } => {
            table.raw_set("kind", "call")?;
            table.raw_set("id", id.as_str())?;
            table.raw_set(
                "path",
                lua.create_sequence_from(path.iter().map(String::as_str))?,
            )?;
            table.raw_set("input", to_lua(lua, input)?)?;
            table.raw_set("env", to_lua(lua, env)?)?;
        }
        Message::Answer {
            id,
            ok,
            values,
            error,
        } => {
            table.raw_set("kind", "answer")?;
            table.raw_set("id", id.as_str())?;
            table.raw_set("ok", *ok)?;
            let lua_values = lua.create_table_with_capacity(values.len(), 0)?;
            for (index, item) in values.iter().enumerate() {
                lua_values.raw_set(index + 1, to_lua(lua, item)?)?;
            }
            table.raw_set("values", lua_values)?;
            if let Some(error) = error.as_deref() {
                table.raw_set("error", error)?;
            }
        }
        Message::Cancel { id, why } => {
            table.raw_set("kind", "cancel")?;
            table.raw_set("id", id.as_str())?;
            table.raw_set("why", why.as_str())?;
        }
    }
    Ok(table)
}

fn step_of(
    lua: &Lua,
    value: &LuaValue,
    message: &Message,
) -> Result<Step, String> {
    let LuaValue::Table(table) = value else {
        return Err("the actor gave no step".into());
    };
    let model_val: LuaValue =
        table.raw_get("model").map_err(|error| error.to_string())?;
    let changed = matches!(
        table
            .raw_get::<LuaValue>("changed")
            .map_err(|e| e.to_string())?,
        LuaValue::Boolean(true)
    );
    let ended_val: LuaValue =
        table.raw_get("ended").map_err(|error| error.to_string())?;
    let waits_val: LuaValue =
        table.raw_get("waits").map_err(|error| error.to_string())?;
    let given_val: LuaValue =
        table.raw_get("given").map_err(|error| error.to_string())?;
    let logs_val: LuaValue =
        table.raw_get("logs").map_err(|error| error.to_string())?;
    Ok(Step {
        model: from_lua(lua, &model_val)?,
        changed,
        ended: ended_from_lua(lua, &ended_val, message)?,
        waits: commands_by_id_from_lua(lua, &waits_val)?,
        given: commands_vec_from_lua(lua, &given_val)?,
        logs: logs_from_lua(&logs_val)?,
        not_given: None,
    })
}

fn ended_from_lua(
    lua: &Lua,
    value: &LuaValue,
    message: &Message,
) -> Result<BTreeMap<String, HookResult>, String> {
    let LuaValue::Table(table) = value else {
        return Ok(BTreeMap::new());
    };
    let mut out = BTreeMap::new();
    for pair in table.pairs::<String, LuaValue>() {
        let (id, entry) = pair.map_err(|error| error.to_string())?;
        let LuaValue::Table(entry) = entry else {
            return Err("invalid ended entry".into());
        };
        let error: Option<String> =
            entry.raw_get("error").map_err(|err| err.to_string())?;
        let ended = match error {
            Some(error) if matches!(message, Message::Cancel {id: cancelled, ..} if cancelled == &id) => {
                Err(HookError::Host(error))
            }
            Some(error) => Err(HookError::Raised(error)),
            None => {
                let value: LuaValue =
                    entry.raw_get("value").map_err(|err| err.to_string())?;
                Ok(from_lua(lua, &value)?)
            }
        };
        out.insert(id, ended);
    }
    Ok(out)
}

fn command_from_lua(lua: &Lua, value: &LuaValue) -> Result<Command, String> {
    let LuaValue::Table(table) = value else {
        return Err("invalid command table".into());
    };
    let op: String = table.raw_get("op").map_err(|error| error.to_string())?;
    let args_val: LuaValue =
        table.raw_get("args").map_err(|error| error.to_string())?;
    let args = match args_val {
        LuaValue::Nil => Value::Null,
        other => from_lua(lua, &other)?,
    };
    Ok(Command { op, args })
}

fn commands_by_id_from_lua(
    lua: &Lua,
    value: &LuaValue,
) -> Result<BTreeMap<String, Command>, String> {
    let LuaValue::Table(table) = value else {
        return Ok(BTreeMap::new());
    };
    let mut out = BTreeMap::new();
    for pair in table.pairs::<String, LuaValue>() {
        let (id, command) = pair.map_err(|error| error.to_string())?;
        out.insert(id, command_from_lua(lua, &command)?);
    }
    Ok(out)
}

fn commands_vec_from_lua(
    lua: &Lua,
    value: &LuaValue,
) -> Result<Vec<Command>, String> {
    let LuaValue::Table(table) = value else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for item in table.sequence_values::<LuaValue>() {
        let item = item.map_err(|error| error.to_string())?;
        out.push(command_from_lua(lua, &item)?);
    }
    Ok(out)
}

fn logs_from_lua(value: &LuaValue) -> Result<Vec<String>, String> {
    let LuaValue::Table(table) = value else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for item in table.sequence_values::<LuaValue>() {
        let item = item.map_err(|error| error.to_string())?;
        if let LuaValue::String(line) = item
            && let Ok(text) = line.to_str()
        {
            out.push(text.to_owned());
        }
    }
    Ok(out)
}

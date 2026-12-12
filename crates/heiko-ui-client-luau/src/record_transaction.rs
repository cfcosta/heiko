//! One provider transaction attempt, using an isolated VM and owned staging.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

use mlua::{Error, Lua, LuaSerdeExt, Table, Value as LuaValue};
use serde_json::Value;

use crate::{
    Cancellation,
    Failure,
    component::{output, snapshot},
    record_patch::Patch,
};

/// The revision key used by existing project stores.
pub const REVISION_KEY: &str = "rev";
const MAX_EXACT_REVISION: u64 = (1 << 53) - 1;

/// Legacy Luau stores can represent an integer revision as a JSON number
/// with an integral fractional part. Keep the same counter in both modes.
pub fn project_revision(value: &Value) -> Option<u64> {
    let number = value.as_f64()?;
    (number >= 0.0
        && number <= MAX_EXACT_REVISION as f64
        && number.fract() == 0.0)
        .then_some(number as u64)
}

pub struct Store {
    pub prefix: String,
    pub target: String,
    pub rows: BTreeMap<String, Value>,
    pub revision: Option<Value>,
    pub now: i64,
}

#[derive(Default)]
struct Changes {
    row: Option<Value>,
    revision: Option<u64>,
}

pub struct Staged {
    pub returned: Value,
    pub row: Option<Value>,
    pub revision: Option<u64>,
}

impl Store {
    /// The callback receives a fresh scope and cannot carry its state across
    /// attempts. Returns owned values which the host may commit atomically.
    pub fn run(
        self,
        patch: Patch<'_>,
        row: &Value,
        arguments: &BTreeMap<String, Value>,
        cancel: Cancellation,
    ) -> Result<Staged, Failure> {
        let store = Arc::new(self);
        let changes = Arc::new(Mutex::new(Changes::default()));
        patch.evaluate_with(cancel, |lua, command| {
            let tx = table(lua, &store, &changes)?;
            let args = Value::Object(arguments.clone().into_iter().collect());
            let result = command.call((
                snapshot(lua, row)?,
                snapshot(lua, &args)?,
                tx,
            ))?;
            let returned = output(lua, result)?;
            let changes =
                std::mem::take(&mut *changes.lock().expect("attempt staging"));
            Ok(Staged {
                returned,
                row: changes.row,
                revision: changes.revision,
            })
        })
    }
}

fn table(
    lua: &Lua,
    store: &Arc<Store>,
    staged: &Arc<Mutex<Changes>>,
) -> mlua::Result<Table> {
    let tx = lua.create_table()?;
    tx.raw_set("now", store.now)?;
    tx.raw_set(
        "trim_text",
        lua.create_function(|_, value: mlua::LuaString| {
            Ok(value.to_str()?.trim().to_owned())
        })?,
    )?;

    let data = Arc::clone(store);
    let changes = Arc::clone(staged);
    tx.raw_set(
        "get",
        lua.create_function(move |lua, key: String| {
            let changes = changes.lock().expect("attempt staging");
            if key == REVISION_KEY {
                return if let Some(revision) = changes.revision {
                    lua.to_value(&revision)
                } else {
                    as_lua(lua, data.revision.as_ref())
                };
            }
            if !key.starts_with(&data.prefix) {
                return Err(Error::runtime(
                    "transaction read is outside the records prefix",
                ));
            }
            let staged = (key == data.target)
                .then_some(changes.row.as_ref())
                .flatten();
            as_lua(lua, staged.or_else(|| data.rows.get(&key)))
        })?,
    )?;

    let data = Arc::clone(store);
    let changes = Arc::clone(staged);
    tx.raw_set(
        "list",
        lua.create_function(move |lua, prefix: String| {
            if prefix != data.prefix {
                return Err(Error::runtime(
                    "transaction list must use the records prefix",
                ));
            }
            let changes = changes.lock().expect("attempt staging");
            let results = lua.create_table()?;
            results.set_metatable(Some(lua.array_metatable()))?;
            for (position, (key, base)) in data.rows.iter().enumerate() {
                let staged = (key == &data.target)
                    .then_some(changes.row.as_ref())
                    .flatten();
                let entry = lua.create_table()?;
                entry.raw_set("key", key.as_str())?;
                entry.raw_set(
                    "value",
                    as_lua(lua, Some(staged.unwrap_or(base)))?,
                )?;
                results.raw_set(position + 1, entry)?;
            }
            Ok(results)
        })?,
    )?;

    let target = store.target.clone();
    let changes = Arc::clone(staged);
    tx.raw_set(
        "put",
        lua.create_function(move |lua, (key, value): (String, LuaValue)| {
            if key != target {
                return Err(Error::runtime(
                    "a row transaction can write only its issued record",
                ));
            }
            let row = output(lua, value)?;
            if !row.is_object() {
                return Err(Error::runtime(
                    "the staged record must be a table",
                ));
            }
            changes.lock().expect("attempt staging").row = Some(row);
            Ok(())
        })?,
    )?;

    let data = Arc::clone(store);
    let changes = Arc::clone(staged);
    tx.raw_set(
        "bump",
        lua.create_function(move |_, supplied: mlua::MultiValue| {
            let mut changes = changes.lock().expect("attempt staging");
            if changes.revision.is_some() || !supplied.is_empty() {
                return Err(Error::runtime(
                    "the project revision may be bumped once",
                ));
            }
            let next = match &data.revision {
                None => 1,
                Some(value) => project_revision(value)
                    .filter(|old| *old < MAX_EXACT_REVISION)
                    .map(|old| old + 1)
                    .ok_or_else(|| {
                        Error::runtime("invalid project revision")
                    })?,
            };
            changes.revision = Some(next);
            Ok(next)
        })?,
    )?;

    tx.set_readonly(true);
    Ok(tx)
}

fn as_lua(lua: &Lua, value: Option<&Value>) -> mlua::Result<LuaValue> {
    value.map_or(Ok(LuaValue::Nil), |value| lua.to_value(value))
}

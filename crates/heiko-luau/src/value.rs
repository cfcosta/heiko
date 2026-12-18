//! JSON values to Luau and back.
//!
//! - JSON `null` is `json.null` (mlua's null light userdata), so a null
//!   field keeps its key in a table.
//! - Arrays carry mlua's array metatable, so an empty array comes back
//!   as `[]`, not `{}`. A table without it is an array when its keys are
//!   exactly `1..=n` with `n > 0`, and an object otherwise.
//! - Numbers are Luau doubles. Integral values within ±2^53 come back
//!   as JSON integers.
//! - Object keys come back sorted, so output does not depend on Luau's
//!   table order. Two keys that are one JSON key (`1` and `"1"`) are
//!   refused.

use mlua::{Lua, LuaSerdeExt, Table, Value as LuaValue};
use serde_json::{Map, Number, Value};

use crate::result::Item;

/// How deep a table may nest before it is refused, which also stops
/// cycles.
pub const MAX_DEPTH: usize = 128;

/// Maximum JSON values produced by a single [`from_lua`] call, capping
/// exponential shared-table DAGs that stay under [`MAX_DEPTH`].
pub const MAX_NODES: usize = 250_000;

/// Maximum string and object-key bytes produced by a single [`from_lua`]
/// call.
pub const MAX_BYTES: usize = 16 * 1024 * 1024;

/// How far past its entry count an array's keys may reach (its holes
/// become `null`).
const MAX_HOLES: usize = 1024;

/// The largest integer a double holds exactly.
const SAFE_INTEGER: f64 = 9_007_199_254_740_992.0;

/// Traversal budget capping nesting depth, visited node count, and total
/// string/key bytes when marshalling values across the Rust ↔ Luau boundary.
#[derive(Debug, Clone)]
pub struct Budget {
    max_depth: usize,
    max_nodes: usize,
    max_bytes: usize,
    nodes: usize,
    bytes: usize,
}

impl Default for Budget {
    fn default() -> Self {
        Self::new()
    }
}

impl Budget {
    /// Default runtime budget ([`MAX_DEPTH`], [`MAX_NODES`], [`MAX_BYTES`]).
    pub fn new() -> Self {
        Self::with_limits(MAX_DEPTH, MAX_NODES, MAX_BYTES)
    }

    /// Custom budget with caller-chosen depth, node, and byte limits.
    pub fn with_limits(
        max_depth: usize,
        max_nodes: usize,
        max_bytes: usize,
    ) -> Self {
        Self {
            max_depth,
            max_nodes,
            max_bytes,
            nodes: max_nodes,
            bytes: max_bytes,
        }
    }

    fn take_nodes(&mut self, count: usize) -> Result<(), String> {
        self.nodes = self.nodes.checked_sub(count).ok_or_else(|| {
            format!(
                "a value expands to more than {} JSON nodes \
                 (is a table shared exponentially?)",
                self.max_nodes
            )
        })?;
        Ok(())
    }

    fn take_bytes(&mut self, count: usize) -> Result<(), String> {
        self.bytes = self.bytes.checked_sub(count).ok_or_else(|| {
            format!(
                "a value expands to more than {} bytes of JSON text",
                self.max_bytes
            )
        })?;
        Ok(())
    }

    fn check_client_entry(&mut self, depth: usize) -> mlua::Result<()> {
        if depth > self.max_depth || self.nodes == 0 {
            return Err(mlua::Error::runtime(
                "client data exceeds its depth or item limit",
            ));
        }
        self.nodes -= 1;
        Ok(())
    }

    fn check_client_bytes(&mut self, length: usize) -> mlua::Result<()> {
        self.bytes = self.bytes.checked_sub(length).ok_or_else(|| {
            mlua::Error::runtime("client data exceeds its byte limit")
        })?;
        Ok(())
    }

    /// Validates that a Luau value consists only of plain JSON-compatible
    /// values (dense arrays or string-keyed maps, finite numbers) within this
    /// budget.
    pub fn check_lua_plain(&mut self, value: &LuaValue) -> mlua::Result<()> {
        self.check_lua_plain_at(value, 1)
    }

    fn check_lua_plain_at(
        &mut self,
        value: &LuaValue,
        depth: usize,
    ) -> mlua::Result<()> {
        self.check_client_entry(depth)?;
        match value {
            LuaValue::Nil
            | LuaValue::Boolean(_)
            | LuaValue::Integer(_)
            | LuaValue::LightUserData(_) => Ok(()),
            LuaValue::Number(number) if number.is_finite() => Ok(()),
            LuaValue::String(text) => {
                self.check_client_bytes(text.as_bytes().len())
            }
            LuaValue::Table(table) => {
                let sequence = table.raw_len();
                let mut items = 0;
                for pair in table.pairs::<LuaValue, LuaValue>() {
                    let (key, child) = pair?;
                    items += 1;
                    match key {
                        LuaValue::Integer(index)
                            if index > 0 && (index as usize) <= sequence => {}
                        LuaValue::String(text) if sequence == 0 => {
                            self.check_client_bytes(text.as_bytes().len())?;
                        }
                        _ => {
                            return Err(mlua::Error::runtime(
                                "client data requires string map keys or a dense array",
                            ));
                        }
                    }
                    self.check_lua_plain_at(&child, depth + 1)?;
                }
                if sequence != 0 && sequence != items {
                    return Err(mlua::Error::runtime(
                        "client data requires a dense array",
                    ));
                }
                Ok(())
            }
            _ => Err(mlua::Error::runtime(
                "client data must contain only plain values",
            )),
        }
    }

    /// Validates that a JSON value fits within this budget.
    pub fn check_json(&mut self, value: &Value) -> mlua::Result<()> {
        self.check_json_at(value, 1)
    }

    fn check_json_at(
        &mut self,
        value: &Value,
        depth: usize,
    ) -> mlua::Result<()> {
        self.check_client_entry(depth)?;
        match value {
            Value::Array(items) => {
                for item in items {
                    self.check_json_at(item, depth + 1)?;
                }
            }
            Value::Object(items) => {
                for (key, item) in items {
                    self.check_client_bytes(key.len())?;
                    self.check_json_at(item, depth + 1)?;
                }
            }
            Value::String(text) => self.check_client_bytes(text.len())?,
            _ => {}
        }
        Ok(())
    }
}

/// `value` as a Luau value.
pub fn to_lua(lua: &Lua, value: &Value) -> mlua::Result<LuaValue> {
    Ok(match value {
        Value::Null => lua.null(),
        Value::Bool(b) => LuaValue::Boolean(*b),
        Value::Number(n) => LuaValue::Number(n.as_f64().unwrap_or(f64::NAN)),
        Value::String(s) => LuaValue::String(lua.create_string(s)?),
        Value::Array(items) => {
            let table = lua.create_table_with_capacity(items.len(), 0)?;
            for (index, item) in items.iter().enumerate() {
                table.raw_set(index + 1, to_lua(lua, item)?)?;
            }
            table.set_metatable(Some(lua.array_metatable()))?;
            LuaValue::Table(table)
        }
        Value::Object(map) => {
            let table = lua.create_table_with_capacity(0, map.len())?;
            for (key, item) in map {
                table.raw_set(key.as_str(), to_lua(lua, item)?)?;
            }
            LuaValue::Table(table)
        }
    })
}

/// `value` as JSON, or why it has none.
pub fn from_lua(lua: &Lua, value: &LuaValue) -> Result<Value, String> {
    let mut budget = Budget::new();
    convert(lua, value, 0, &mut budget)
}

fn convert(
    lua: &Lua,
    value: &LuaValue,
    depth: usize,
    budget: &mut Budget,
) -> Result<Value, String> {
    if depth > MAX_DEPTH {
        return Err(format!(
            "a table nests deeper than {MAX_DEPTH} levels (is it cyclic?)"
        ));
    }
    budget.take_nodes(1)?;
    match value {
        LuaValue::Nil => Ok(Value::Null),
        LuaValue::LightUserData(data) if data.0.is_null() => Ok(Value::Null),
        LuaValue::Boolean(b) => Ok(Value::Bool(*b)),
        LuaValue::Integer(i) => Ok(number(*i as f64)),
        LuaValue::Number(n) => Ok(number(*n)),
        LuaValue::String(s) => {
            let text = s.to_string_lossy();
            budget.take_bytes(text.len())?;
            Ok(Value::String(text))
        }
        LuaValue::Table(table) => table_to_json(lua, table, depth, budget),
        other => {
            Err(format!("a {} cannot be encoded as JSON", other.type_name()))
        }
    }
}

/// A double as JSON: integral values in the safe range as integers,
/// non-finite values as `null`, as `JSON.stringify` does.
pub fn number(n: f64) -> Value {
    if !n.is_finite() {
        return Value::Null;
    }
    if n.fract() == 0.0 && n.abs() <= SAFE_INTEGER {
        return Value::from(n as i64);
    }
    Number::from_f64(n).map_or(Value::Null, Value::Number)
}

fn table_to_json(
    lua: &Lua,
    table: &Table,
    depth: usize,
    budget: &mut Budget,
) -> Result<Value, String> {
    let marked = table
        .metatable()
        .is_some_and(|meta| meta == lua.array_metatable());
    let mut entries = Vec::new();
    for pair in table.pairs::<LuaValue, LuaValue>() {
        if entries.len() >= budget.nodes {
            return Err(format!(
                "a value expands to more than {MAX_NODES} JSON nodes \
                 (is a table shared exponentially?)"
            ));
        }
        entries.push(pair.map_err(|error| error.to_string())?);
    }
    let length = entries.len();
    let is_sequence = length > 0
        && entries.iter().all(|(key, _)| {
            index(key).is_some_and(|i| i >= 1 && i as usize <= length)
        });
    if marked || is_sequence {
        let mut items = vec![Value::Null; length];
        let mut extent = 0;
        for (key, item) in &entries {
            let Some(i) = index(key).filter(|i| *i >= 1) else {
                return Err(
                    "an array table has a key that is not a positive integer"
                        .into(),
                );
            };
            let i = i as usize;
            if i > length + MAX_HOLES {
                return Err("an array table is too sparse to encode".into());
            }
            if i > items.len() {
                budget.take_nodes(i - items.len())?;
                items.resize(i, Value::Null);
            }
            items[i - 1] = convert(lua, item, depth + 1, budget)?;
            extent = extent.max(i);
        }
        items.truncate(extent);
        return Ok(Value::Array(items));
    }
    let mut keyed = Vec::with_capacity(length);
    for (key, item) in &entries {
        let key = match key {
            LuaValue::String(s) => s.to_string_lossy(),
            LuaValue::Integer(i) => i.to_string(),
            LuaValue::Number(n) => match number(*n) {
                Value::Number(n) => n.to_string(),
                _ => return Err("a table key is not a finite number".into()),
            },
            other => {
                return Err(format!(
                    "a table key is a {}; JSON keys are strings",
                    other.type_name()
                ));
            }
        };
        budget.take_bytes(key.len())?;
        keyed.push((key, convert(lua, item, depth + 1, budget)?));
    }
    keyed.sort_by(|a, b| a.0.cmp(&b.0));
    // `1` and `"1"` are two keys in Luau and one in JSON: refused, not
    // one of them dropped.
    if let Some(pair) = keyed.windows(2).find(|pair| pair[0].0 == pair[1].0) {
        return Err(format!(
            "a table has two keys that are both {:?} in JSON",
            pair[0].0
        ));
    }
    Ok(Value::Object(keyed.into_iter().collect::<Map<_, _>>()))
}

fn index(key: &LuaValue) -> Option<i64> {
    match key {
        LuaValue::Integer(i) => Some(*i),
        LuaValue::Number(n) if n.fract() == 0.0 && n.abs() <= SAFE_INTEGER => {
            Some(*n as i64)
        }
        _ => None,
    }
}

/// How `print` shows a value: strings as they are, anything else as
/// compact JSON.
pub fn display(lua: &Lua, value: &LuaValue) -> Result<String, String> {
    match value {
        LuaValue::String(s) => Ok(s.to_string_lossy()),
        other => Ok(from_lua(lua, other)?.to_string()),
    }
}

/// The item `text` and `return` append for a value: a string as text,
/// anything else as compact JSON.
pub fn item(lua: &Lua, value: &LuaValue) -> Result<Item, String> {
    match value {
        LuaValue::String(s) => Ok(Item::Text(s.to_string_lossy())),
        other => Ok(Item::Json(from_lua(lua, other)?.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use hegel::generators as gs;
    use mlua::StdLib;

    use super::*;

    /// A JSON value within what a Luau double holds: integers within
    /// ±2^53, finite floats, empty arrays, keys that look like indexes.
    fn json(tc: &hegel::TestCase, depth: usize) -> Value {
        let leaf = depth == 0 || tc.draw(gs::booleans());
        if leaf {
            return match tc.draw(gs::integers::<u8>().max_value(4)) {
                0 => Value::Null,
                1 => Value::Bool(tc.draw(gs::booleans())),
                2 => Value::from(
                    tc.draw(
                        gs::integers::<i64>()
                            .min_value(-(1 << 53))
                            .max_value(1 << 53),
                    ),
                ),
                3 => number(tc.draw(
                    gs::floats::<f64>().allow_nan(false).allow_infinity(false),
                )),
                _ => Value::String(tc.draw(gs::text().max_size(4))),
            };
        }
        if tc.draw(gs::booleans()) {
            let n = tc.draw(gs::integers::<usize>().max_value(3));
            Value::Array((0..n).map(|_| json(tc, depth - 1)).collect())
        } else {
            let keys = tc.draw(
                gs::vecs(gs::sampled_from(vec![
                    "1", "2", "0", "a", "-1", "1.5", "",
                ]))
                .max_size(3),
            );
            Value::Object(
                keys.into_iter()
                    .map(|key| (key.to_owned(), json(tc, depth - 1)))
                    .collect(),
            )
        }
    }

    /// What goes into Luau comes back as it was: `from_lua(to_lua(v))`
    /// is `v` for any JSON a Luau double can hold.
    #[hegel::test(test_cases = 300)]
    fn json_round_trips_through_luau(tc: hegel::TestCase) {
        let value = json(&tc, 3);
        let lua = Lua::new();
        let back = to_lua(&lua, &value)
            .map_err(|error| error.to_string())
            .and_then(|lua_value| from_lua(&lua, &lua_value));
        assert_eq!(back, Ok(value));
    }

    fn measure(value: &Value) -> (usize, usize) {
        match value {
            Value::Null | Value::Bool(_) | Value::Number(_) => (1, 0),
            Value::String(s) => (1, s.len()),
            Value::Array(items) => {
                let mut nodes = 1usize;
                let mut bytes = 0usize;
                for item in items {
                    let (n, b) = measure(item);
                    nodes += n;
                    bytes += b;
                }
                (nodes, bytes)
            }
            Value::Object(map) => {
                let mut nodes = 1usize;
                let mut bytes = 0usize;
                for (k, v) in map {
                    let (n, b) = measure(v);
                    nodes += n;
                    bytes += k.len() + b;
                }
                (nodes, bytes)
            }
        }
    }

    #[test]
    fn shared_table_dag_fails_within_budget() {
        let lua = Lua::new_with(StdLib::ALL_SAFE, mlua::LuaOptions::default())
            .unwrap();
        let val: LuaValue = lua
            .load(
                "local t = {}; for i = 1, 30 do t = { a = t, b = t } end; return t",
            )
            .eval()
            .unwrap();
        let err = from_lua(&lua, &val).unwrap_err();
        assert!(err.contains("JSON nodes"), "unexpected error: {err}");

        // Shared large string DAG exceeding MAX_BYTES while staying under MAX_NODES.
        let val: LuaValue = lua
            .load(
                "local s = string.rep('x', 65536); \
                 local t = {}; \
                 for i = 1, 300 do t[i] = s end; \
                 return t",
            )
            .eval()
            .unwrap();
        let err = from_lua(&lua, &val).unwrap_err();
        assert!(
            err.contains("bytes of JSON text"),
            "unexpected error: {err}"
        );
    }

    #[hegel::test(test_cases = 150)]
    fn random_luau_dags_respect_node_and_byte_budgets(tc: hegel::TestCase) {
        let lua = Lua::new_with(StdLib::ALL_SAFE, mlua::LuaOptions::default())
            .unwrap();
        let layers =
            tc.draw(gs::integers::<usize>().min_value(1).max_value(24));
        let base_str_len =
            tc.draw(gs::integers::<usize>().min_value(0).max_value(2048));
        let leaf = lua.create_string("a".repeat(base_str_len)).unwrap();
        let mut nodes: Vec<(LuaValue, usize, usize)> =
            vec![(LuaValue::String(leaf), 1, base_str_len)];

        for _ in 0..layers {
            let fanout =
                tc.draw(gs::integers::<usize>().min_value(1).max_value(4));
            let is_array = tc.draw(gs::booleans());
            let table = lua.create_table().unwrap();
            let mut total_nodes = 1usize;
            let mut total_bytes = 0usize;
            for i in 0..fanout {
                let idx =
                    tc.draw(gs::integers::<usize>().max_value(nodes.len() - 1));
                let (child, cn, cb) = &nodes[idx];
                if is_array {
                    table.raw_set(i + 1, child.clone()).unwrap();
                } else {
                    let key = format!("k{i}");
                    total_bytes = total_bytes.saturating_add(key.len());
                    table.raw_set(key, child.clone()).unwrap();
                }
                total_nodes = total_nodes.saturating_add(*cn);
                total_bytes = total_bytes.saturating_add(*cb);
            }
            nodes.push((LuaValue::Table(table), total_nodes, total_bytes));
        }

        let (root, expected_nodes, expected_bytes) = nodes.last().unwrap();
        match from_lua(&lua, root) {
            Ok(json) => {
                let (actual_nodes, actual_bytes) = measure(&json);
                assert!(actual_nodes <= MAX_NODES);
                assert!(actual_bytes <= MAX_BYTES);
                assert_eq!(actual_nodes, *expected_nodes);
                assert_eq!(actual_bytes, *expected_bytes);
            }
            Err(_) => {
                assert!(
                    *expected_nodes > MAX_NODES || *expected_bytes > MAX_BYTES,
                    "refused DAG within budget: nodes={expected_nodes}, bytes={expected_bytes}"
                );
            }
        }
    }
}

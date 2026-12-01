//! Bounded TOML text for scripts. Values use the ordinary Luau mapping.
//! Decode refuses integers a Luau double cannot preserve exactly, and
//! represents TOML datetimes as their RFC 3339 strings.

use mlua::{Lua, LuaSerdeExt, Value as LuaValue};
use serde_json::Value as JsonValue;

use crate::value;

/// Maximum bytes in one TOML text, before decoding or while encoding.
pub const MAX_BYTES: usize = crate::json::MAX_BYTES;

/// The largest integer magnitude a Luau double holds exactly (2^53).
const MAX_EXACT_INTEGER: u64 = 1_u64 << 53;

/// Decode one complete TOML document into a Luau table without rounding
/// integers outside Luau's exact double range.
pub fn decode(
    lua: &Lua,
    text: &[u8],
) -> mlua::Result<Result<LuaValue, String>> {
    if text.len() > MAX_BYTES {
        return Ok(Err(format!(
            "TOML text exceeds the {MAX_BYTES}-byte limit"
        )));
    }
    let text = match std::str::from_utf8(text) {
        Ok(text) => text,
        Err(error) => return Ok(Err(error.to_string())),
    };
    let table: toml::Table = match toml::from_str(text) {
        Ok(table) => table,
        Err(error) => return Ok(Err(error.to_string())),
    };
    toml_to_lua(lua, &toml::Value::Table(table))
}

fn toml_to_lua(
    lua: &Lua,
    value: &toml::Value,
) -> mlua::Result<Result<LuaValue, String>> {
    Ok(Ok(match value {
        toml::Value::String(s) => LuaValue::String(lua.create_string(s)?),
        toml::Value::Integer(i) => {
            if i.unsigned_abs() > MAX_EXACT_INTEGER {
                return Ok(Err(
                    "TOML integer is outside Luau's exact range of ±2^53"
                        .into(),
                ));
            }
            LuaValue::Number(*i as f64)
        }
        toml::Value::Float(f) => LuaValue::Number(*f),
        toml::Value::Boolean(b) => LuaValue::Boolean(*b),
        toml::Value::Datetime(dt) => {
            LuaValue::String(lua.create_string(dt.to_string())?)
        }
        toml::Value::Array(items) => {
            let table = lua.create_table_with_capacity(items.len(), 0)?;
            for (index, item) in items.iter().enumerate() {
                match toml_to_lua(lua, item)? {
                    Ok(v) => table.raw_set(index + 1, v)?,
                    Err(err) => return Ok(Err(err)),
                }
            }
            table.set_metatable(Some(lua.array_metatable()))?;
            LuaValue::Table(table)
        }
        toml::Value::Table(map) => {
            let table = lua.create_table_with_capacity(0, map.len())?;
            for (key, item) in map {
                match toml_to_lua(lua, item)? {
                    Ok(v) => table.raw_set(key.as_str(), v)?,
                    Err(err) => return Ok(Err(err)),
                }
            }
            LuaValue::Table(table)
        }
    }))
}

/// Encode a Luau table as a TOML document within [`MAX_BYTES`].
pub fn encode(lua: &Lua, value: &LuaValue) -> Result<String, String> {
    let json = value::from_lua(lua, value)?;
    let JsonValue::Object(map) = json else {
        return Err("TOML documents must be tables".into());
    };
    let table = json_map_to_toml(map)?;
    let text = toml::to_string(&table).map_err(|error| error.to_string())?;
    if text.len() > MAX_BYTES {
        return Err(format!("TOML text exceeds the {MAX_BYTES}-byte limit"));
    }
    Ok(text)
}

fn json_map_to_toml(
    map: serde_json::Map<String, JsonValue>,
) -> Result<toml::Table, String> {
    let mut table = toml::Table::new();
    for (key, item) in map {
        table.insert(key, json_to_toml(item)?);
    }
    Ok(table)
}

fn json_to_toml(value: JsonValue) -> Result<toml::Value, String> {
    match value {
        JsonValue::Null => Err("TOML does not support null values".into()),
        JsonValue::Bool(b) => Ok(toml::Value::Boolean(b)),
        JsonValue::Number(n) => {
            if let Some(i) = n.as_i64() {
                Ok(toml::Value::Integer(i))
            } else if let Some(u) =
                n.as_u64().and_then(|u| i64::try_from(u).ok())
            {
                Ok(toml::Value::Integer(u))
            } else if let Some(f) = n.as_f64() {
                Ok(toml::Value::Float(f))
            } else {
                Err("TOML number is out of range".into())
            }
        }
        JsonValue::String(s) => Ok(toml::Value::String(s)),
        JsonValue::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(json_to_toml(item)?);
            }
            Ok(toml::Value::Array(out))
        }
        JsonValue::Object(map) => {
            Ok(toml::Value::Table(json_map_to_toml(map)?))
        }
    }
}

#[cfg(test)]
mod tests {
    use mlua::StdLib;

    use super::*;

    fn test_lua() -> Lua {
        let lua = Lua::new_with(StdLib::ALL_SAFE, mlua::LuaOptions::default())
            .unwrap();
        crate::install_pure_globals(&lua).unwrap();
        lua
    }

    #[test]
    fn round_trips_tables_arrays_and_scalars() {
        let lua = test_lua();
        let ok: bool = lua
            .load(
                r#"
                local doc = {
                    id = "note-1",
                    count = 42,
                    flag = true,
                    tags = { "a", "b" },
                    empty = array({}),
                    source = { by = "agent", turn = 3 },
                    links = { { to = "other", type = "relates" } },
                }
                local text = toml.encode(doc)
                local back = toml.decode(text)
                return back.id == "note-1"
                    and back.count == 42
                    and back.flag == true
                    and #back.tags == 2
                    and back.tags[1] == "a"
                    and back.tags[2] == "b"
                    and #back.empty == 0
                    and back.source.by == "agent"
                    and back.source.turn == 3
                    and #back.links == 1
                    and back.links[1].to == "other"
                    and toml.encode(back) == text
                "#,
            )
            .eval()
            .unwrap();
        assert!(ok);
    }

    #[test]
    fn decodes_datetimes_and_enforces_exact_integer_range() {
        let lua = test_lua();
        let dt: String = lua
            .load(
                r#"
                local back = toml.decode("reviewed = 2026-11-10T10:00:00Z\nexact = 9007199254740992\n")
                assert(back.exact == 9007199254740992)
                return back.reviewed
                "#,
            )
            .eval()
            .unwrap();
        assert_eq!(dt, "2026-11-10T10:00:00Z");

        let err: String = lua
            .load(
                r#"
                local ok, err = pcall(toml.decode, "big = 9007199254740993\n")
                assert(not ok)
                return tostring(err)
                "#,
            )
            .eval()
            .unwrap();
        assert!(err.contains("±2^53"), "unexpected error: {err}");
    }

    #[test]
    fn rejects_non_table_roots_nulls_and_oversized_input() {
        let lua = test_lua();
        let ok: bool = lua
            .load(
                r#"
                local ok1, e1 = pcall(toml.encode, "not a table")
                local ok2, e2 = pcall(toml.encode, { a = json.null })
                local ok3, e3 = pcall(toml.decode, 123)
                local ok4, e4 = pcall(toml.decode, "a = 'unclosed")
                return (not ok1) and string.find(tostring(e1), "tables", 1, true) ~= nil
                    and (not ok2) and string.find(tostring(e2), "null", 1, true) ~= nil
                    and (not ok3) and string.find(tostring(e3), "string", 1, true) ~= nil
                    and (not ok4)
                "#,
            )
            .eval()
            .unwrap();
        assert!(ok);

        let oversized = vec![b' '; MAX_BYTES + 1];
        let err = decode(&lua, &oversized).unwrap().unwrap_err();
        assert!(err.contains("exceeds"), "unexpected error: {err}");
    }
}

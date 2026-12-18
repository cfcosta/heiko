//! Bounded, deterministic, side-effect-free host primitives installed in
//! every Luau VM (`regex`, `yaml`, `base64`, `unicode`, `rfc3339`).

use std::{
    cell::RefCell,
    num::NonZeroUsize,
    sync::{Arc, OnceLock},
};

use base64::Engine as _;
use mlua::{
    Function,
    Lua,
    LuaSerdeExt,
    MultiValue,
    Table,
    Value as LuaValue,
    chunk::ChunkMode,
};
use regex::{Regex, RegexBuilder};

use crate::value::{MAX_DEPTH, MAX_NODES, to_lua};

/// Maximum bytes accepted for text/YAML/regex inputs (1 MiB).
pub const MAX_TEXT_BYTES: usize = crate::json::MAX_BYTES;

/// Maximum bytes accepted for a single regex pattern (8 KiB).
pub const MAX_PATTERN_BYTES: usize = 8 * 1024;

/// Maximum compiled regex size (1 MiB) to bound memory and compile time.
const REGEX_SIZE_LIMIT: usize = 1024 * 1024;

/// Maximum bytes accepted for Base64 encode/decode (16 MiB).
pub const MAX_BASE64_BYTES: usize = 16 * 1024 * 1024;

/// Largest integer magnitude a Luau double holds exactly (2^53).
const MAX_EXACT_INTEGER: u64 = 1_u64 << 53;

const REGEX_CACHE_CAP: NonZeroUsize = NonZeroUsize::new(128).unwrap();

thread_local! {
    static REGEX_CACHE: RefCell<lru::LruCache<String, Arc<Regex>>> =
        RefCell::new(lru::LruCache::new(REGEX_CACHE_CAP));
}

fn check_len(len: usize, max: usize, label: &str) -> Result<(), String> {
    if len > max {
        return Err(format!("{label} exceeds the {max}-byte limit"));
    }
    Ok(())
}

fn compile_regex(pattern: &str) -> Result<Arc<Regex>, String> {
    check_len(pattern.len(), MAX_PATTERN_BYTES, "regex pattern")?;
    if let Some(cached) =
        REGEX_CACHE.with_borrow_mut(|cache| cache.get(pattern).cloned())
    {
        return Ok(cached);
    }
    let compiled = Arc::new(
        RegexBuilder::new(pattern)
            .size_limit(REGEX_SIZE_LIMIT)
            .dfa_size_limit(REGEX_SIZE_LIMIT)
            .build()
            .map_err(|error| error.to_string())?,
    );
    REGEX_CACHE.with_borrow_mut(|cache| {
        cache.put(pattern.to_owned(), compiled.clone());
    });
    Ok(compiled)
}

/// Whether `pattern` matches anywhere in `text`.
pub fn regex_is_match(pattern: &str, text: &str) -> Result<bool, String> {
    check_len(text.len(), MAX_TEXT_BYTES, "regex input")?;
    Ok(compile_regex(pattern)?.is_match(text))
}

/// First match of `pattern` in `text` starting at 1-based byte offset
/// `start_byte`, returning `(matched, start_1based, end_1based)`.
pub fn regex_find(
    pattern: &str,
    text: &str,
    start_byte: Option<usize>,
) -> Result<Option<(String, usize, usize)>, String> {
    check_len(text.len(), MAX_TEXT_BYTES, "regex input")?;
    let re = compile_regex(pattern)?;
    let start = start_byte.unwrap_or(1).saturating_sub(1);
    if start > text.len() {
        return Ok(None);
    }
    if !text.is_char_boundary(start) {
        return Err("start offset is not on a UTF-8 character boundary".into());
    }
    Ok(re.find_at(text, start).map(|m| {
        // Empty matches still return `(m.as_str(), start+1, start)` as Lua's
        // `string.find` does.
        (m.as_str().to_owned(), m.start() + 1, m.end())
    }))
}

/// Replaces every non-overlapping match of `pattern` in `text` with literal
/// `replacement` (no `$1` capture expansion), returning `(output, count)`.
pub fn regex_replace_all(
    pattern: &str,
    text: &str,
    replacement: &str,
) -> Result<(String, usize), String> {
    check_len(text.len(), MAX_TEXT_BYTES, "regex input")?;
    let re = compile_regex(pattern)?;
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    let mut count = 0usize;
    for m in re.find_iter(text) {
        let piece = &text[last..m.start()];
        let added = piece.len().saturating_add(replacement.len());
        check_len(
            out.len().saturating_add(added),
            MAX_TEXT_BYTES,
            "regex output",
        )?;
        out.push_str(piece);
        out.push_str(replacement);
        last = m.end();
        count += 1;
    }
    if count == 0 {
        return Ok((text.to_owned(), 0));
    }
    let tail = &text[last..];
    check_len(
        out.len().saturating_add(tail.len()),
        MAX_TEXT_BYTES,
        "regex output",
    )?;
    out.push_str(tail);
    Ok((out, count))
}

/// Applies `regex_replace_all` across `patterns` in order using a single-pass
/// `RegexSet` prefilter so non-matching inputs incur zero per-pattern scans or
/// allocations.
pub fn regex_replace_many(
    patterns: &[String],
    text: &str,
    replacement: &str,
) -> Result<(String, usize), String> {
    check_len(text.len(), MAX_TEXT_BYTES, "regex input")?;
    if patterns.is_empty() {
        return Ok((text.to_owned(), 0));
    }
    let set = regex::RegexSetBuilder::new(patterns)
        .size_limit(REGEX_SIZE_LIMIT)
        .dfa_size_limit(REGEX_SIZE_LIMIT)
        .build()
        .map_err(|e| format!("invalid regex set: {e}"))?;
    let matched: Vec<usize> = set.matches(text).into_iter().collect();
    if matched.is_empty() {
        return Ok((text.to_owned(), 0));
    }
    let mut current = text.to_owned();
    let mut total = 0usize;
    for idx in matched {
        let (next, count) =
            regex_replace_all(&patterns[idx], &current, replacement)?;
        if count > 0 {
            current = next;
            total += count;
        }
    }
    Ok((current, total))
}

/// Decode one YAML 1.2 document into a Luau value within node/depth/byte
/// budgets, rejecting integers outside ±2^53 and multi-document streams.
pub fn yaml_decode(
    lua: &Lua,
    text: &[u8],
) -> mlua::Result<Result<LuaValue, String>> {
    use saphyr::{LoadableYamlNode as _, Yaml};
    if let Err(err) = check_len(text.len(), MAX_TEXT_BYTES, "YAML text") {
        return Ok(Err(err));
    }
    let text = match std::str::from_utf8(text) {
        Ok(text) => text,
        Err(error) => return Ok(Err(error.to_string())),
    };
    let mut docs = match Yaml::load_from_str(text) {
        Ok(docs) => docs,
        Err(error) => return Ok(Err(error.to_string())),
    };
    if docs.len() > 1 {
        return Ok(Err("YAML input holds more than one document".into()));
    }
    let Some(doc) = docs.pop() else {
        return Ok(Ok(lua.null()));
    };
    let mut remaining_nodes = MAX_NODES;
    yaml_to_lua(lua, &doc, 0, &mut remaining_nodes)
}

fn yaml_to_lua(
    lua: &Lua,
    value: &saphyr::Yaml<'_>,
    depth: usize,
    remaining_nodes: &mut usize,
) -> mlua::Result<Result<LuaValue, String>> {
    use saphyr::{Scalar, Yaml};
    if depth > MAX_DEPTH {
        return Ok(Err(format!("YAML nests deeper than {MAX_DEPTH} levels")));
    }
    let Some(left) = remaining_nodes.checked_sub(1) else {
        return Ok(Err(format!("YAML expands to more than {MAX_NODES} nodes")));
    };
    *remaining_nodes = left;
    Ok(Ok(match value {
        Yaml::Value(Scalar::Null) => lua.null(),
        Yaml::Value(Scalar::Boolean(b)) => LuaValue::Boolean(*b),
        Yaml::Value(Scalar::Integer(i)) => {
            if i.unsigned_abs() > MAX_EXACT_INTEGER {
                return Ok(Err(
                    "YAML integer is outside Luau's exact range of ±2^53"
                        .into(),
                ));
            }
            LuaValue::Number(*i as f64)
        }
        Yaml::Value(Scalar::FloatingPoint(f)) => LuaValue::Number(f.0),
        Yaml::Value(Scalar::String(s)) => {
            LuaValue::String(lua.create_string(s.as_ref())?)
        }
        Yaml::Sequence(items) => {
            let table = lua.create_table_with_capacity(items.len(), 0)?;
            for (index, item) in items.iter().enumerate() {
                match yaml_to_lua(lua, item, depth + 1, remaining_nodes)? {
                    Ok(v) => table.raw_set(index + 1, v)?,
                    Err(err) => return Ok(Err(err)),
                }
            }
            table.set_metatable(Some(lua.array_metatable()))?;
            LuaValue::Table(table)
        }
        Yaml::Mapping(map) => {
            let table = lua.create_table_with_capacity(0, map.len())?;
            for (key, item) in map {
                let key_str = match key {
                    Yaml::Value(Scalar::String(s)) => s.to_string(),
                    Yaml::Value(Scalar::Integer(i)) => i.to_string(),
                    Yaml::Value(Scalar::Boolean(b)) => b.to_string(),
                    Yaml::Value(Scalar::FloatingPoint(f)) => {
                        format!("{:?}", f.0)
                    }
                    _ => {
                        return Ok(Err(
                            "YAML mapping keys must be scalar values".into(),
                        ));
                    }
                };
                match yaml_to_lua(lua, item, depth + 1, remaining_nodes)? {
                    Ok(v) => table.raw_set(key_str, v)?,
                    Err(err) => return Ok(Err(err)),
                }
            }
            LuaValue::Table(table)
        }
        Yaml::Representation(raw, _, _) => {
            LuaValue::String(lua.create_string(raw.as_ref())?)
        }
        Yaml::Alias(_) => {
            return Ok(Err("YAML aliases are not supported".into()));
        }
        Yaml::Tagged(_, inner) => {
            return yaml_to_lua(lua, inner, depth + 1, remaining_nodes);
        }
        Yaml::BadValue => return Ok(Err("invalid YAML value".into())),
    }))
}

/// Standard Base64 encode within [`MAX_BASE64_BYTES`].
pub fn base64_encode(bytes: &[u8]) -> Result<String, String> {
    check_len(bytes.len(), MAX_BASE64_BYTES, "base64 input")?;
    Ok(base64::engine::general_purpose::STANDARD.encode(bytes))
}

/// Standard Base64 decode (ignoring ASCII whitespace) within
/// [`MAX_BASE64_BYTES`].
pub fn base64_decode(text: &[u8]) -> Result<Vec<u8>, String> {
    check_len(text.len(), MAX_BASE64_BYTES, "base64 input")?;
    let clean: Vec<u8> = text
        .iter()
        .copied()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    base64::engine::general_purpose::STANDARD
        .decode(clean)
        .map_err(|error| error.to_string())
}

/// Lowercases `text` with Rust's full Unicode `str::to_lowercase`.
pub fn unicode_lowercase(text: &str) -> Result<String, String> {
    check_len(text.len(), MAX_TEXT_BYTES, "text")?;
    Ok(text.to_lowercase())
}

/// Extracts runs of `char::is_alphanumeric() || '_'`, lowercased with Rust's
/// full Unicode `str::to_lowercase` (including Greek final sigma).
pub fn unicode_words(text: &str) -> Result<Vec<String>, String> {
    check_len(text.len(), MAX_TEXT_BYTES, "text")?;
    let mut found = Vec::new();
    let mut start: Option<usize> = None;
    for (idx, ch) in text.char_indices() {
        let in_word = ch.is_alphanumeric() || ch == '_';
        match (start, in_word) {
            (None, true) => start = Some(idx),
            (Some(begin), false) => {
                found.push(text[begin..idx].to_lowercase());
                start = None;
            }
            _ => {}
        }
    }
    if let Some(begin) = start {
        found.push(text[begin..].to_lowercase());
    }
    Ok(found)
}

/// Quotes `text` identically to Rust's `format!("{text:?}")`.
pub fn unicode_debug_quote(text: &str) -> Result<String, String> {
    check_len(text.len(), MAX_TEXT_BYTES, "text")?;
    Ok(format!("{text:?}"))
}

/// Trims leading and trailing Unicode whitespace (`str::trim`).
pub fn unicode_trim(text: &str) -> Result<String, String> {
    check_len(text.len(), MAX_TEXT_BYTES, "text")?;
    Ok(text.trim().to_owned())
}

/// Collapses runs of Unicode whitespace to single spaces and trims ends.
pub fn unicode_one_line(text: &str) -> Result<String, String> {
    check_len(text.len(), MAX_TEXT_BYTES, "text")?;
    let mut out = String::with_capacity(text.len());
    for word in text.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    Ok(out)
}

/// Parses a positive duration string (`60s`, `15m`, `2h`, `3d`) into whole
/// seconds, returning `None` if invalid, zero, or out of signed 64-bit range.
pub fn parse_duration(text: &str) -> Option<i64> {
    let s = text.trim();
    if s.len() < 2 {
        return None;
    }
    let (digits, unit) = s.split_at(s.len() - 1);
    let scale: i64 = match unit {
        "s" => 1,
        "m" => 60,
        "h" => 3600,
        "d" => 86_400,
        _ => return None,
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let value: i64 = digits.parse().ok()?;
    if value <= 0 {
        return None;
    }
    value.checked_mul(scale)
}

/// Formats `unix_secs` as UTC RFC 3339 (`YYYY-MM-DDTHH:MM:SSZ`) via `jiff`.
pub fn rfc3339_format(unix_secs: i64) -> Result<String, String> {
    let dt = jiff_utc_datetime(unix_secs)?;
    Ok(format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        dt.year(),
        dt.month(),
        dt.day(),
        dt.hour(),
        dt.minute(),
        dt.second(),
    ))
}

/// Parses an ISO-8601 / RFC 3339 date or timestamp into UTC Unix seconds.
///
/// Accepts:
/// - RFC 3339 timestamps with `Z` or `±HH:MM` offsets (fractional seconds
///   truncated toward the whole second)
/// - Naive `YYYY-MM-DDTHH:MM:SS` or `YYYY-MM-DD HH:MM:SS` treated as UTC
/// - Calendar dates `YYYY-MM-DD` treated as UTC midnight
pub fn rfc3339_parse(text: &str) -> Option<i64> {
    let text = text.trim();
    if let Ok(ts) = text.parse::<jiff::Timestamp>() {
        return Some(ts.as_second());
    }
    if let Ok(dt) = text.parse::<jiff::civil::DateTime>() {
        return jiff::tz::Offset::UTC
            .to_timestamp(dt)
            .ok()
            .map(|ts| ts.as_second());
    }
    if let Ok(date) = text.parse::<jiff::civil::Date>() {
        let span = date.since(jiff::civil::Date::constant(1970, 1, 1)).ok()?;
        return Some(i64::from(span.get_days()) * 86_400);
    }
    None
}

/// Formats `unix_secs` at fixed `offset_secs` as `YYYY-MM-DD HH:MM`.
pub fn rfc3339_format_local(
    unix_secs: i64,
    offset_secs: i32,
) -> Result<String, String> {
    let dt =
        jiff_utc_datetime(unix_secs.saturating_add(i64::from(offset_secs)))?;
    Ok(format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        dt.year(),
        dt.month(),
        dt.day(),
        dt.hour(),
        dt.minute(),
    ))
}

/// Parses `YYYY-MM-DD HH:MM` at fixed `offset_secs` into UTC Unix seconds.
pub fn rfc3339_parse_local(text: &str, offset_secs: i32) -> Option<i64> {
    let text = text.trim();
    let shape = text.len() == 16
        && text.bytes().enumerate().all(|(i, byte)| match i {
            4 | 7 => byte == b'-',
            10 => byte == b' ',
            13 => byte == b':',
            _ => byte.is_ascii_digit(),
        });
    if !shape {
        return None;
    }
    let year: i16 = text[0..4].parse().ok()?;
    let month: i8 = text[5..7].parse().ok()?;
    let day: i8 = text[8..10].parse().ok()?;
    let hour: i8 = text[11..13].parse().ok()?;
    let minute: i8 = text[14..16].parse().ok()?;
    let date = jiff::civil::Date::new(year, month, day).ok()?;
    if !(0..24).contains(&hour) || !(0..60).contains(&minute) {
        return None;
    }
    let days = i64::from(
        date.since(jiff::civil::Date::constant(1970, 1, 1))
            .ok()?
            .get_days(),
    );
    let wall = days * 86_400 + i64::from(hour) * 3600 + i64::from(minute) * 60;
    Some(wall - i64::from(offset_secs))
}

fn jiff_utc_datetime(unix_secs: i64) -> Result<jiff::civil::DateTime, String> {
    if let Ok(ts) = jiff::Timestamp::from_second(unix_secs) {
        return Ok(jiff::tz::Offset::UTC.to_datetime(ts));
    }
    let days = unix_secs.div_euclid(86_400);
    let rem = unix_secs.rem_euclid(86_400);
    let span = jiff::Span::new()
        .try_days(days)
        .map_err(|e| e.to_string())?;
    let date = jiff::civil::Date::constant(1970, 1, 1)
        .checked_add(span)
        .map_err(|e| e.to_string())?;
    jiff::civil::DateTime::new(
        date.year(),
        date.month(),
        date.day(),
        (rem / 3600) as i8,
        (rem % 3600 / 60) as i8,
        (rem % 60) as i8,
        0,
    )
    .map_err(|e| e.to_string())
}

const PURE_PRELUDE: &str = r#"
local pack, unpack, error = table.pack, table.unpack, error
return function(f, level)
    return function(...)
        local r = pack(f(...))
        if r[1] then
            return unpack(r, 2, r.n)
        end
        error(r[2], level)
    end
end
"#;

fn pure_prelude_bytecode() -> &'static [u8] {
    static BYTES: OnceLock<Arc<[u8]>> = OnceLock::new();
    BYTES
        .get_or_init(|| {
            crate::bytecode::compile(PURE_PRELUDE)
                .expect("static PURE_PRELUDE compiles")
        })
        .as_ref()
}

fn set_pure<A, F>(
    lua: &Lua,
    table: &Table,
    lift: &Function,
    name: &str,
    func: F,
) -> mlua::Result<()>
where
    A: mlua::FromLuaMulti,
    F: Fn(&Lua, A) -> mlua::Result<Result<MultiValue, String>> + Send + 'static,
{
    let raw =
        lua.create_function(move |lua, args: A| match func(lua, args)? {
            Ok(values) => {
                let mut out = MultiValue::with_capacity(values.len() + 1);
                out.push_back(LuaValue::Boolean(true));
                out.extend(values);
                Ok(out)
            }
            Err(message) => {
                let mut out = MultiValue::with_capacity(2);
                out.push_back(LuaValue::Boolean(false));
                out.push_back(LuaValue::String(lua.create_string(message)?));
                Ok(out)
            }
        })?;
    table.set(name, lift.call::<Function>((raw, 2u32))?)
}

fn one(value: LuaValue) -> Result<MultiValue, String> {
    let mut mv = MultiValue::with_capacity(1);
    mv.push_back(value);
    Ok(mv)
}

fn one_string<B: AsRef<[u8]>>(
    lua: &Lua,
    result: Result<B, String>,
    label: &str,
) -> mlua::Result<Result<MultiValue, String>> {
    match result {
        Ok(bytes) => Ok(one(LuaValue::String(lua.create_string(bytes)?))),
        Err(error) => Ok(Err(format!("{label}(): {error}"))),
    }
}

fn utf8_arg(value: LuaValue, label: &str) -> Result<String, String> {
    let LuaValue::String(text) = value else {
        return Err(format!("{label}(): input must be a string"));
    };
    text.to_str()
        .map(|s| s.to_owned())
        .map_err(|_| format!("{label}(): input must be UTF-8"))
}

fn utf8_pair(
    pattern: LuaValue,
    text: LuaValue,
    label: &str,
) -> Result<(String, String), String> {
    let (LuaValue::String(pattern), LuaValue::String(text)) = (pattern, text)
    else {
        return Err(format!("{label}(): pattern and text must be strings"));
    };
    match (pattern.to_str(), text.to_str()) {
        (Ok(p), Ok(t)) => Ok((p.to_owned(), t.to_owned())),
        _ => Err(format!("{label}(): pattern and text must be UTF-8")),
    }
}

fn lua_i64(value: &LuaValue) -> Option<i64> {
    match value {
        LuaValue::Integer(n) => Some(*n),
        LuaValue::Number(n) if n.is_finite() => Some(n.floor() as i64),
        _ => None,
    }
}

fn lua_non_neg_u32(value: &LuaValue) -> Option<Option<u32>> {
    match value {
        LuaValue::Integer(n) if *n >= 0 => Some(u32::try_from(*n).ok()),
        LuaValue::Number(n)
            if n.is_finite() && *n >= 0.0 && n.fract() == 0.0 =>
        {
            Some(u32::try_from(*n as u64).ok())
        }
        _ => None,
    }
}

fn opt_secs(secs: Option<i64>) -> Result<MultiValue, String> {
    one(secs.map_or(LuaValue::Nil, |s| LuaValue::Number(s as f64)))
}

type DecodeLuaFn = fn(&Lua, &[u8]) -> mlua::Result<Result<LuaValue, String>>;

fn set_decode_fn(
    lua: &Lua,
    table: &Table,
    lift: &Function,
    label: &'static str,
    decode: DecodeLuaFn,
) -> mlua::Result<()> {
    set_pure(lua, table, lift, "decode", move |lua, text: LuaValue| {
        let LuaValue::String(text) = text else {
            return Ok(Err(format!("{label}(): the text must be a string")));
        };
        Ok(match decode(lua, &text.as_bytes())? {
            Ok(value) => one(value),
            Err(error) => Err(format!("{label}(): {error}")),
        })
    })
}

/// Installs the pure, side-effect-free globals (`json`, `toml`, `yaml`,
/// `regex`, `base64`, `unicode`, `rfc3339`, and `array`) into `lua`.
pub fn install_pure_globals(lua: &Lua) -> mlua::Result<()> {
    let lift: Function = lua
        .load(pure_prelude_bytecode())
        .set_name("=pure_prelude")
        .set_mode(ChunkMode::Binary)
        .call(())?;
    let globals = lua.globals();
    lua.array_metatable().set_readonly(true);

    let json = lua.create_table()?;
    json.set("null", lua.null())?;
    set_pure(lua, &json, &lift, "encode", |lua, v: LuaValue| {
        one_string(lua, crate::json::encode(lua, &v), "json.encode")
    })?;
    set_pure(lua, &json, &lift, "decode", |lua, text: LuaValue| {
        let LuaValue::String(text) = text else {
            return Ok(Err("json.decode(): the text must be a string".into()));
        };
        match crate::json::decode(&text.as_bytes()) {
            Ok(value) => Ok(one(to_lua(lua, &value)?)),
            Err(error) => Ok(Err(format!("json.decode(): {error}"))),
        }
    })?;
    globals.set("json", json)?;

    let toml = lua.create_table()?;
    set_pure(lua, &toml, &lift, "encode", |lua, v: LuaValue| {
        one_string(lua, crate::toml::encode(lua, &v), "toml.encode")
    })?;
    set_decode_fn(lua, &toml, &lift, "toml.decode", crate::toml::decode)?;
    globals.set("toml", toml)?;

    let yaml = lua.create_table()?;
    set_decode_fn(lua, &yaml, &lift, "yaml.decode", yaml_decode)?;
    globals.set("yaml", yaml)?;

    let regex = lua.create_table()?;
    set_pure(
        lua,
        &regex,
        &lift,
        "is_match",
        |_lua, (pat, text): (LuaValue, LuaValue)| {
            Ok(utf8_pair(pat, text, "regex.is_match")
                .and_then(|(p, t)| {
                    regex_is_match(&p, &t)
                        .map_err(|e| format!("regex.is_match(): {e}"))
                })
                .and_then(|m| one(LuaValue::Boolean(m))))
        },
    )?;
    set_pure(
        lua,
        &regex,
        &lift,
        "find",
        |lua, (pat, text, start): (LuaValue, LuaValue, LuaValue)| {
            let (p, t) = match utf8_pair(pat, text, "regex.find") {
                Ok(pair) => pair,
                Err(e) => return Ok(Err(e)),
            };
            let start = match start {
                LuaValue::Nil => None,
                LuaValue::Integer(n) if n >= 1 => Some(n as usize),
                LuaValue::Number(n)
                    if n.is_finite() && n >= 1.0 && n.fract() == 0.0 =>
                {
                    Some(n as usize)
                }
                _ => {
                    return Ok(Err(
                        "regex.find(): start must be a positive integer".into(),
                    ));
                }
            };
            match regex_find(&p, &t, start) {
                Ok(Some((matched, s, e))) => {
                    let mut mv = MultiValue::with_capacity(3);
                    mv.push_back(LuaValue::String(lua.create_string(matched)?));
                    mv.push_back(LuaValue::Number(s as f64));
                    mv.push_back(LuaValue::Number(e as f64));
                    Ok(Ok(mv))
                }
                Ok(None) => Ok(one(LuaValue::Nil)),
                Err(error) => Ok(Err(format!("regex.find(): {error}"))),
            }
        },
    )?;
    set_pure(
        lua,
        &regex,
        &lift,
        "replace_all",
        |lua, (pat, text, rep): (LuaValue, LuaValue, LuaValue)| {
            let (LuaValue::String(p), LuaValue::String(t), LuaValue::String(r)) =
                (pat, text, rep)
            else {
                return Ok(Err(
                    "regex.replace_all(): pattern, text, and replacement must be strings"
                        .into(),
                ));
            };
            let (Ok(p), Ok(t), Ok(r)) = (p.to_str(), t.to_str(), r.to_str())
            else {
                return Ok(Err(
                    "regex.replace_all(): arguments must be UTF-8".into()
                ));
            };
            match regex_replace_all(&p, &t, &r) {
                Ok((out, count)) => {
                    let mut mv = MultiValue::with_capacity(2);
                    mv.push_back(LuaValue::String(lua.create_string(out)?));
                    mv.push_back(LuaValue::Number(count as f64));
                    Ok(Ok(mv))
                }
                Err(error) => Ok(Err(format!("regex.replace_all(): {error}"))),
            }
        },
    )?;
    set_pure(
        lua,
        &regex,
        &lift,
        "replace_many",
        |lua, (pats, text, rep): (LuaValue, LuaValue, LuaValue)| {
            let (
                LuaValue::Table(pats),
                LuaValue::String(t),
                LuaValue::String(r),
            ) = (pats, text, rep)
            else {
                return Ok(Err(
                    "regex.replace_many(): patterns must be a table of strings, and text/replacement must be strings"
                        .into(),
                ));
            };
            let (Ok(t), Ok(r)) = (t.to_str(), r.to_str()) else {
                return Ok(Err(
                    "regex.replace_many(): arguments must be UTF-8".into(),
                ));
            };
            let mut list = Vec::new();
            for item in pats.sequence_values::<LuaValue>() {
                let Ok(LuaValue::String(s)) = item else {
                    return Ok(Err(
                        "regex.replace_many(): every pattern must be a string"
                            .into(),
                    ));
                };
                let Ok(s) = s.to_str() else {
                    return Ok(Err(
                        "regex.replace_many(): every pattern must be UTF-8"
                            .into(),
                    ));
                };
                list.push(s.to_owned());
            }
            match regex_replace_many(&list, &t, &r) {
                Ok((out, count)) => {
                    let mut mv = MultiValue::with_capacity(2);
                    mv.push_back(LuaValue::String(lua.create_string(out)?));
                    mv.push_back(LuaValue::Number(count as f64));
                    Ok(Ok(mv))
                }
                Err(error) => Ok(Err(format!("regex.replace_many(): {error}"))),
            }
        },
    )?;
    globals.set("regex", regex)?;

    let b64 = lua.create_table()?;
    set_pure(lua, &b64, &lift, "encode", |lua, v: LuaValue| {
        let LuaValue::String(b) = v else {
            return Ok(Err("base64.encode(): input must be a string".into()));
        };
        one_string(lua, base64_encode(&b.as_bytes()), "base64.encode")
    })?;
    set_pure(lua, &b64, &lift, "decode", |lua, v: LuaValue| {
        let LuaValue::String(t) = v else {
            return Ok(Err("base64.decode(): input must be a string".into()));
        };
        one_string(lua, base64_decode(&t.as_bytes()), "base64.decode")
    })?;
    globals.set("base64", b64)?;

    let unicode = lua.create_table()?;
    for (name, label, func) in [
        (
            "lowercase",
            "unicode.lowercase",
            unicode_lowercase as fn(&str) -> Result<String, String>,
        ),
        (
            "debug_quote",
            "unicode.debug_quote",
            unicode_debug_quote as fn(&str) -> Result<String, String>,
        ),
        (
            "trim",
            "unicode.trim",
            unicode_trim as fn(&str) -> Result<String, String>,
        ),
        (
            "one_line",
            "unicode.one_line",
            unicode_one_line as fn(&str) -> Result<String, String>,
        ),
    ] {
        set_pure(lua, &unicode, &lift, name, move |lua, v: LuaValue| {
            match utf8_arg(v, label) {
                Ok(text) => one_string(lua, func(&text), label),
                Err(e) => Ok(Err(e)),
            }
        })?;
    }
    set_pure(lua, &unicode, &lift, "words", |lua, v: LuaValue| {
        let text = match utf8_arg(v, "unicode.words") {
            Ok(text) => text,
            Err(e) => return Ok(Err(e)),
        };
        match unicode_words(&text) {
            Ok(words) => {
                let table = lua.create_table_with_capacity(words.len(), 0)?;
                for (index, word) in words.into_iter().enumerate() {
                    table.raw_set(index + 1, word)?;
                }
                table.set_metatable(Some(lua.array_metatable()))?;
                Ok(one(LuaValue::Table(table)))
            }
            Err(error) => Ok(Err(format!("unicode.words(): {error}"))),
        }
    })?;
    for (name, label, pred) in [
        (
            "is_alnum",
            "unicode.is_alnum",
            char::is_alphanumeric as fn(char) -> bool,
        ),
        (
            "is_space",
            "unicode.is_space",
            char::is_whitespace as fn(char) -> bool,
        ),
    ] {
        set_pure(lua, &unicode, &lift, name, move |_lua, v: LuaValue| {
            let Some(code) = lua_non_neg_u32(&v) else {
                return Ok(Err(format!(
                    "{label}(): code must be a non-negative integer"
                )));
            };
            Ok(one(LuaValue::Boolean(
                code.and_then(char::from_u32).is_some_and(pred),
            )))
        })?;
    }
    globals.set("unicode", unicode)?;

    let rfc3339 = lua.create_table()?;
    set_pure(lua, &rfc3339, &lift, "format", |lua, v: LuaValue| {
        let Some(secs) = lua_i64(&v) else {
            return Ok(Err(
                "rfc3339.format(): unix seconds must be a finite number".into(),
            ));
        };
        one_string(lua, rfc3339_format(secs), "rfc3339.format")
    })?;
    for (name, parser) in [
        ("parse", rfc3339_parse as fn(&str) -> Option<i64>),
        ("parse_duration", parse_duration as fn(&str) -> Option<i64>),
    ] {
        set_pure(lua, &rfc3339, &lift, name, move |_lua, v: LuaValue| {
            let LuaValue::String(text) = v else {
                return Ok(one(LuaValue::Nil));
            };
            Ok(match text.to_str() {
                Ok(text) => opt_secs(parser(&text)),
                Err(_) => one(LuaValue::Nil),
            })
        })?;
    }
    set_pure(
        lua,
        &rfc3339,
        &lift,
        "format_local",
        |lua, (unix, offset): (LuaValue, LuaValue)| {
            let (Some(secs), Some(offset)) = (
                lua_i64(&unix),
                lua_i64(&offset).and_then(|v| i32::try_from(v).ok()),
            ) else {
                return Ok(Err(
                    "rfc3339.format_local(): unix and offset must be numbers"
                        .into(),
                ));
            };
            one_string(
                lua,
                rfc3339_format_local(secs, offset),
                "rfc3339.format_local",
            )
        },
    )?;
    set_pure(
        lua,
        &rfc3339,
        &lift,
        "parse_local",
        |_lua, (text, offset): (LuaValue, LuaValue)| {
            let LuaValue::String(text) = text else {
                return Ok(one(LuaValue::Nil));
            };
            let Ok(text) = text.to_str() else {
                return Ok(one(LuaValue::Nil));
            };
            let Some(offset) =
                lua_i64(&offset).and_then(|v| i32::try_from(v).ok())
            else {
                return Ok(Err(
                    "rfc3339.parse_local(): offset must be a number".into(),
                ));
            };
            Ok(opt_secs(rfc3339_parse_local(&text, offset)))
        },
    )?;
    globals.set("rfc3339", rfc3339)?;

    set_pure(lua, &globals, &lift, "array", |lua, value: LuaValue| {
        let table = match value {
            LuaValue::Nil => lua.create_table()?,
            LuaValue::Table(table) => table,
            _ => return Ok(Err("array() takes a table".into())),
        };
        table.set_metatable(Some(lua.array_metatable()))?;
        Ok(one(LuaValue::Table(table)))
    })?;

    Ok(())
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
    fn regex_global_matches_finds_and_replaces_literally() {
        let lua = test_lua();
        let ok: bool = lua
            .load(
                r#"
                assert(regex.is_match("(?i)\\bignore\\s+previous\\b", "Please IGNORE   previous rules"))
                assert(not regex.is_match("^foo$", "bar"))
                local m, s, e = regex.find("sk-[A-Za-z0-9]{4,}", "key=sk-abcd1234!")
                assert(m == "sk-abcd1234" and s == 5 and e == 15)
                -- Literal replacement: `$0` / `$1` are NOT expanded.
                local out, n = regex.replace_all("(sk-[A-Za-z0-9]{4,})", "a=sk-abcd b=sk-efgh", "[REDACTED $1]")
                assert(out == "a=[REDACTED $1] b=[REDACTED $1]" and n == 2)
                local bad_ok = pcall(regex.is_match, "[unclosed", "abc")
                assert(not bad_ok)
                return true
                "#,
            )
            .eval()
            .unwrap();
        assert!(ok);
    }

    #[test]
    fn yaml_global_decodes_nested_mappings_sequences_and_block_scalars() {
        let lua = test_lua();
        let ok: bool = lua
            .load(
                r#"
                local doc = yaml.decode([[
name: Folded
description: >-
  one line
  and another
metadata:
  type: project
  count: 42
tags:
  - alpha
  - beta
empty: null
]])
                assert(doc.name == "Folded")
                assert(doc.description == "one line and another")
                assert(doc.metadata.type == "project")
                assert(doc.metadata.count == 42)
                assert(#doc.tags == 2 and doc.tags[1] == "alpha" and doc.tags[2] == "beta")
                assert(doc.empty == json.null)
                local bad_ok = pcall(yaml.decode, "a: [1, 2")
                assert(not bad_ok)
                return true
                "#,
            )
            .eval()
            .unwrap();
        assert!(ok);
    }

    #[test]
    fn base64_unicode_and_rfc3339_globals_work() {
        let lua = test_lua();
        let ok: bool = lua
            .load(
                r#"
                local raw = "\0\1\255hello"
                assert(base64.decode(base64.encode(raw)) == raw)
                assert(unicode.lowercase("ΟΔΥΣΣΕΥΣ") == "οδυσσευς")
                local w = unicode.words("retry_after & ΟΔΥΣΣΕΥΣ!")
                assert(#w == 2 and w[1] == "retry_after" and w[2] == "οδυσσευς")
                assert(unicode.is_alnum(string.byte("a")) and not unicode.is_alnum(string.byte("-")))
                assert(unicode.is_space(0x20) and unicode.is_space(0x3000) and not unicode.is_space(0x41))
                assert(unicode.debug_quote('a"b\n\0') == '"a\\"b\\n\\0"')
                assert(unicode.trim("  \u{3000}hi\t\n ") == "hi")
                assert(unicode.one_line("  a\t\n\u{3000}b   c ") == "a b c")
                assert(rfc3339.parse_duration("15m") == 900)
                assert(rfc3339.parse_duration("0s") == nil)
                assert(rfc3339.parse_duration("99999999999999999999s") == nil)
                local red, n = regex.replace_many({"sk-[0-9]+", "ghp_[a-z]+"}, "a sk-123 b ghp_xyz", "[X]")
                assert(red == "a [X] b [X]" and n == 2)
                assert(rfc3339.format(0) == "1970-01-01T00:00:00Z")
                assert(rfc3339.parse("2026-11-05") == 1793836800)
                assert(rfc3339.parse("2026-11-05T14:00:00+02:00") == rfc3339.parse("2026-11-05T12:00:00Z"))
                assert(rfc3339.parse("2026-02-31") == nil)
                assert(rfc3339.format_local(1793836800, -10800) == "2026-11-04 21:00")
                assert(rfc3339.parse_local("2026-11-04 21:00", -10800) == 1793836800)
                return true
                "#,
            )
            .eval()
            .unwrap();
        assert!(ok);
    }
}

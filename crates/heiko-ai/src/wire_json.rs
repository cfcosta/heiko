//! Strict JSON for inference frames and the arguments inside them.
//!
//! Keep serde_json's syntax, recursion limit and numeric conversions. A
//! normal Value silently overwrites duplicate fields. On this boundary two
//! different tools, argument values or terminal statuses must never compete
//! for the same field. Compare decoded keys, including escaped equivalents.

mod encode;

use std::fmt;

pub(crate) use encode::encode;
use serde::{
    Deserialize,
    Deserializer,
    de::{Error, IgnoredAny, MapAccess, SeqAccess, Visitor},
};
use serde_json::{Map, Value, map::Entry};

/// Distinguishes a missing JSON field from an explicitly present one.
#[derive(Default)]
pub(crate) enum FieldPresence<T> {
    #[default]
    Absent,
    Present(T),
}

pub(crate) fn deserialize_present<'de, D, T>(
    deserializer: D,
) -> Result<FieldPresence<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(FieldPresence::Present)
}

/// Leniently deserializes a borrowed JSON string, ignoring any other type.
#[derive(Deserialize)]
#[serde(untagged)]
pub(crate) enum MaybeStr<'a> {
    Str(&'a str),
    #[allow(dead_code)]
    Other(IgnoredAny),
}

impl Default for MaybeStr<'_> {
    fn default() -> Self {
        Self::Other(IgnoredAny)
    }
}

impl<'a> MaybeStr<'a> {
    pub(crate) fn as_str(&self) -> Option<&'a str> {
        match self {
            Self::Str(s) => Some(s),
            Self::Other(_) => None,
        }
    }
}

/// Leniently deserializes a JSON `u64`, ignoring any other type.
#[derive(Deserialize)]
#[serde(untagged)]
pub(crate) enum MaybeU64 {
    Num(u64),
    #[allow(dead_code)]
    Other(IgnoredAny),
}

impl Default for MaybeU64 {
    fn default() -> Self {
        Self::Other(IgnoredAny)
    }
}

impl MaybeU64 {
    pub(crate) fn as_u64(&self) -> Option<u64> {
        match self {
            Self::Num(n) => Some(*n),
            Self::Other(_) => None,
        }
    }
}

/// Leniently deserializes a nested JSON object `T`, ignoring any other type.
#[derive(Deserialize)]
#[serde(untagged)]
pub(crate) enum MaybeObj<T> {
    Obj(T),
    #[allow(dead_code)]
    Other(IgnoredAny),
}

impl<T> Default for MaybeObj<T> {
    fn default() -> Self {
        Self::Other(IgnoredAny)
    }
}

impl<T> MaybeObj<T> {
    pub(crate) fn as_ref(&self) -> Option<&T> {
        match self {
            Self::Obj(value) => Some(value),
            Self::Other(_) => None,
        }
    }
}

pub(crate) fn parse(text: &str) -> serde_json::Result<Value> {
    serde_json::from_str::<Unique>(text).map(|value| value.0)
}

/// A success envelope may include null placeholders. An explicit
/// failure must never be treated as permission to run a tool.
pub(crate) fn has_failure_details(envelope: &Value) -> bool {
    !envelope["error"].is_null() || !envelope["incomplete_details"].is_null()
}

/// One streamed turn can describe a generation in a nested object or by
/// its reference. Neither a tool's id nor a transport event id belongs here.
/// Permit late and omitted ids, but never switch generations.
pub(crate) fn bind_generation(
    known: &mut Option<String>,
    object_id: Option<&Value>,
    reference: Option<&Value>,
) -> Result<(), &'static str> {
    for field in [object_id, reference].into_iter().flatten() {
        if field.is_null() {
            continue;
        }
        let Some(id) = field.as_str().filter(|id| !id.trim().is_empty()) else {
            return Err("Invalid generation ID");
        };
        match known {
            Some(bound) if bound != id => {
                return Err("Generation ID changed mid-stream");
            }
            Some(_) => {}
            None => *known = Some(id.to_owned()),
        }
    }
    Ok(())
}

/// A tool preview can tolerate a partial escape. Dispatch requires a whole
/// object. Keep a distinct diagnostic so an optional-argument tool cannot
/// interpret a parse failure as its valid no-argument invocation.
pub(crate) fn arguments(text: &str) -> (Map<String, Value>, Option<String>) {
    match parse(text) {
        Ok(Value::Object(map)) => (map, None),
        Ok(_) => (
            Map::new(),
            Some("Tool call arguments must be a JSON object.".to_owned()),
        ),
        Err(error) => (
            Map::new(),
            Some(format!("Invalid tool call arguments JSON: {error}")),
        ),
    }
}

struct Unique(Value);

impl<'de> Deserialize<'de> for Unique {
    fn deserialize<D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Self, D::Error> {
        deserializer.deserialize_any(Json).map(Self)
    }
}

struct Json;

impl<'de> Visitor<'de> for Json {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON value with unique object keys")
    }

    fn visit_map<A: MapAccess<'de>>(
        self,
        mut fields: A,
    ) -> Result<Value, A::Error> {
        let mut map = Map::new();
        while let Some(key) = fields.next_key::<String>()? {
            let Entry::Vacant(field) = map.entry(key) else {
                return Err(A::Error::custom("duplicate JSON field"));
            };
            field.insert(fields.next_value::<Unique>()?.0);
        }
        Ok(Value::Object(map))
    }

    fn visit_seq<A: SeqAccess<'de>>(
        self,
        mut items: A,
    ) -> Result<Value, A::Error> {
        let mut array = Vec::new();
        while let Some(Unique(item)) = items.next_element()? {
            array.push(item);
        }
        Ok(Value::Array(array))
    }

    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_bool<E>(self, value: bool) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_i64<E>(self, value: i64) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_u64<E>(self, value: u64) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_f64<E>(self, value: f64) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_str<E>(self, value: &str) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_string<E>(self, value: String) -> Result<Value, E> {
        Ok(Value::String(value))
    }
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn json_numbers_strings_and_depth_follow_serde_json() {
        let text = r#"{"a":[-9223372036854775808,18446744073709551615,1.5,-0.0,6.02e23,null,false,{"k":"\ud83d\udc08"}]}"#;
        assert_eq!(
            parse(text).unwrap(),
            serde_json::from_str::<serde_json::Value>(text).unwrap()
        );
        for depth in [4, 127, 128, 500] {
            let text = "[".repeat(depth) + "0" + &"]".repeat(depth);
            assert_eq!(
                parse(&text).is_ok(),
                serde_json::from_str::<serde_json::Value>(&text).is_ok()
            );
        }
    }
}

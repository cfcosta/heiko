//! A plugin's value with its type erased: its state in a run, its data,
//! its settings. The interface holds it as the plugin's own type, and
//! turns it into JSON only to send or store it.

use std::{
    any::{Any, type_name},
    collections::BTreeSet,
    fmt,
    sync::{Arc, Mutex, OnceLock},
};

use serde::{
    Deserialize,
    Deserializer,
    Serialize,
    Serializer,
    de::DeserializeOwned,
};
use serde_json::Value;

/// A plugin's value: typed once a plugin reads it, JSON while it
/// travels. Clones share the typed value until one changes it.
#[derive(Clone)]
pub struct PluginValue {
    json: OnceLock<Value>,
    typed: OnceLock<Typed>,
}

impl Default for PluginValue {
    fn default() -> Self {
        Self::from_json(Value::Null)
    }
}

#[derive(Clone)]
struct Typed {
    value: Arc<dyn Any + Send + Sync>,
    encode: fn(&(dyn Any + Send + Sync)) -> Value,
}

fn encode<T: Serialize + 'static>(value: &(dyn Any + Send + Sync)) -> Value {
    let value = value
        .downcast_ref::<T>()
        .expect("a typed value encodes as its own type");
    serde_json::to_value(value).unwrap_or_default()
}

impl Typed {
    fn new<T: Serialize + Send + Sync + 'static>(value: T) -> Self {
        Self {
            value: Arc::new(value),
            encode: encode::<T>,
        }
    }
}

/// `value` as a `T`, or `T`'s default when it is not one, said once per
/// type: a value the plugin can no longer read must not blank the rest.
pub(crate) fn decode<T: DeserializeOwned + Default>(value: &Value) -> T {
    if value.is_null() {
        return T::default();
    }
    match serde_json::from_value(value.clone()) {
        Ok(typed) => typed,
        Err(error) => {
            static LOGGED: Mutex<BTreeSet<&'static str>> =
                Mutex::new(BTreeSet::new());
            if LOGGED
                .lock()
                .expect("not poisoned")
                .insert(type_name::<T>())
            {
                eprintln!(
                    "heiko-ui-plugin: a {} could not be read, so it is \
                     empty: {error}",
                    type_name::<T>()
                );
            }
            T::default()
        }
    }
}

impl PluginValue {
    pub fn from_json(json: Value) -> Self {
        Self {
            json: OnceLock::from(json),
            typed: OnceLock::new(),
        }
    }

    pub fn typed<T: Serialize + Send + Sync + 'static>(value: T) -> Self {
        Self {
            json: OnceLock::new(),
            typed: OnceLock::from(Typed::new(value)),
        }
    }

    /// The value as JSON, as it travels.
    pub fn json(&self) -> &Value {
        self.json.get_or_init(|| {
            self.typed
                .get()
                .map_or(Value::Null, |typed| (typed.encode)(&*typed.value))
        })
    }

    /// Whether nothing was ever set.
    pub fn is_null(&self) -> bool {
        self.typed.get().is_none() && self.json.get().is_none_or(Value::is_null)
    }

    /// The value as `T`, returning a JSON error if it was stored as invalid
    /// JSON rather than falling back to `T::default()`.
    pub fn try_decode<T>(&self) -> Result<T, serde_json::Error>
    where
        T: DeserializeOwned + Clone + 'static,
    {
        if let Some(typed) = self.typed.get()
            && let Some(value) = typed.value.downcast_ref::<T>()
        {
            return Ok(value.clone());
        }
        serde_json::from_value(self.json().clone())
    }

    /// The value as `T`, read from its JSON the first time.
    pub fn get<T>(&self) -> &T
    where
        T: Serialize + DeserializeOwned + Default + Send + Sync + 'static,
    {
        let typed = self.typed.get_or_init(|| {
            Typed::new(decode::<T>(self.json.get().unwrap_or(&Value::Null)))
        });
        typed
            .value
            .downcast_ref()
            .expect("a plugin's value is always its own type")
    }

    /// The value as `T`, to change. Clones holding it keep the old one.
    pub fn get_mut<T>(&mut self) -> &mut T
    where
        T: Serialize
            + DeserializeOwned
            + Default
            + Clone
            + Send
            + Sync
            + 'static,
    {
        self.get::<T>();
        self.json.take();
        let typed = self.typed.get_mut().expect("read just now");
        if Arc::get_mut(&mut typed.value).is_none() {
            let copy: T = typed
                .value
                .downcast_ref::<T>()
                .expect("a plugin's value is always its own type")
                .clone();
            typed.value = Arc::new(copy);
        }
        Arc::get_mut(&mut typed.value)
            .expect("unshared just now")
            .downcast_mut()
            .expect("a plugin's value is always its own type")
    }
}

impl From<Value> for PluginValue {
    fn from(json: Value) -> Self {
        Self::from_json(json)
    }
}

impl PartialEq for PluginValue {
    fn eq(&self, other: &Self) -> bool {
        self.json() == other.json()
    }
}

impl fmt::Debug for PluginValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.json(), f)
    }
}

impl Serialize for PluginValue {
    fn serialize<S: Serializer>(
        &self,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        self.json().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for PluginValue {
    fn deserialize<D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Self, D::Error> {
        Value::deserialize(deserializer).map(Self::from_json)
    }
}

impl<C> minicbor::Encode<C> for PluginValue {
    fn encode<W: minicbor::encode::Write>(
        &self,
        e: &mut minicbor::Encoder<W>,
        ctx: &mut C,
    ) -> Result<(), minicbor::encode::Error<W::Error>> {
        heiko_cbor_json::encode(self.json(), e, ctx)
    }
}

impl<'b, C> minicbor::Decode<'b, C> for PluginValue {
    fn decode(
        d: &mut minicbor::Decoder<'b>,
        ctx: &mut C,
    ) -> Result<Self, minicbor::decode::Error> {
        heiko_cbor_json::decode(d, ctx).map(Self::from_json)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A value read as its type, changed, and sent reads back the same;
    /// a clone taken before the change keeps the old value. JSON a
    /// plugin cannot read is its type's default, not an error, and an
    /// empty value is null.
    #[hegel::test(test_cases = 100)]
    fn a_value_changes_alone_and_travels_whole(tc: hegel::TestCase) {
        use hegel::generators as gs;
        let list: Vec<u32> =
            tc.draw(gs::vecs(gs::integers::<u32>()).max_size(5));
        // 0: typed, 1: its JSON, 2: JSON of another shape, 3: default (null).
        let source: u8 = tc.draw(gs::integers::<u8>().max_value(3));
        let other = || -> serde_json::Value {
            match tc.draw(gs::integers::<u8>().max_value(3)) {
                0 => serde_json::json!({ "not": "a list" }),
                1 => serde_json::json!("text"),
                2 => serde_json::json!(tc.draw(gs::integers::<i64>())),
                _ => serde_json::json!([tc.draw(gs::booleans())]),
            }
        };
        let (mut value, first) = match source {
            0 => (PluginValue::typed(list.clone()), list),
            1 => (
                PluginValue::from_json(serde_json::to_value(&list).unwrap()),
                list,
            ),
            2 => (PluginValue::from_json(other()), Vec::new()),
            _ => (PluginValue::default(), Vec::new()),
        };
        let _ = format!("{value:?}");
        let _ = value.json();
        let more: u32 = tc.draw(gs::integers());
        assert_eq!(value.get::<Vec<u32>>(), &first);
        let before = value.clone();
        value.get_mut::<Vec<u32>>().push(more);
        let mut expected = first.clone();
        expected.push(more);
        assert_eq!(value.get::<Vec<u32>>(), &expected);
        assert_eq!(before.get::<Vec<u32>>(), &first);
        let sent: PluginValue =
            serde_json::from_str(&serde_json::to_string(&value).unwrap())
                .unwrap();
        assert_eq!(sent.get::<Vec<u32>>(), &expected);
        assert_eq!(sent, value);
        let empty = PluginValue::default();
        assert!(empty.is_null());
        assert_eq!(empty.json(), &Value::Null);
    }

    /// Pin: `PluginValue::default()` must never panic on `.json()`, `==`,
    /// `Debug`, or `Serialize`.
    #[test]
    fn default_value_serializes_and_compares_as_null() {
        let value = PluginValue::default();
        assert!(value.is_null());
        assert_eq!(value.json(), &Value::Null);
        assert_eq!(value, PluginValue::from_json(Value::Null));
        assert_eq!(format!("{value:?}"), "Null");
        assert_eq!(serde_json::to_string(&value).unwrap(), "null");
    }
}

// SPDX-License-Identifier: MIT

use serde::{
    Deserialize, Deserializer,
    de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor},
};
use serde_json::{Map, Value};
use std::fmt::{self, Write as _};

pub(crate) struct Unique<'a>(pub(crate) &'a mut String);

impl<'de> DeserializeSeed<'de> for Unique<'_> {
    type Value = Value;

    fn deserialize<D: de::Deserializer<'de>>(self, deserializer: D) -> std::result::Result<Value, D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Unique<'_> {
    type Value = Value;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a theme object, list, string or schema version")
    }

    fn visit_str<E>(self, value: &str) -> std::result::Result<Value, E> {
        Ok(Value::from(value))
    }

    fn visit_u64<E>(self, value: u64) -> std::result::Result<Value, E> {
        Ok(Value::from(value))
    }

    fn visit_bool<E>(self, value: bool) -> std::result::Result<Value, E> {
        Ok(Value::from(value))
    }

    fn visit_unit<E: de::Error>(self) -> std::result::Result<Value, E> {
        Err(E::custom("null is not allowed"))
    }

    fn visit_map<M: MapAccess<'de>>(self, mut input: M) -> std::result::Result<Value, M::Error> {
        let mut fields = Map::new();
        let base = self.0.len();
        while let Some(key) = input.next_key::<String>()? {
            append_key(self.0, &key);
            if fields.contains_key(&key) {
                return Err(de::Error::custom("duplicate key"));
            }
            fields.insert(key, input.next_value_seed(Unique(self.0))?);
            self.0.truncate(base);
        }
        Ok(Value::Object(fields))
    }

    fn visit_seq<S: SeqAccess<'de>>(self, mut input: S) -> std::result::Result<Value, S::Error> {
        let mut items = Vec::new();
        let base = self.0.len();
        loop {
            let _ = write!(self.0, "[{}]", items.len());
            let next = input.next_element_seed(Unique(self.0))?;
            self.0.truncate(base);
            let Some(item) = next else {
                return Ok(Value::Array(items));
            };
            items.push(item);
        }
    }
}

pub(crate) fn append_key(path: &mut String, key: &str) {
    if key.is_empty()
        || !key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        let _ = write!(path, "[{:?}]", key.chars().take(80).collect::<String>());
        return;
    }
    if !path.is_empty() {
        path.push('.');
    }
    path.extend(key.chars().take(80));
}

pub(crate) fn readable<'de, D: Deserializer<'de>, T: de::DeserializeOwned>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    Value::deserialize(deserializer).map(|value| serde_json::from_value(value).ok())
}

pub(crate) fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(deserializer: D) -> Result<Option<T>, D::Error> {
    T::deserialize(deserializer).map(Some)
}

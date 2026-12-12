// SPDX-License-Identifier: MIT

use super::{Result, ValidationError};
use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value};
use std::fmt::{self, Write as _};

pub(super) fn parse(bytes: &[u8], path: &str) -> Result<Value> {
    let mut decoder = serde_json::Deserializer::from_slice(bytes);
    let mut path = path.to_owned();
    let value = Unique(&mut path)
        .deserialize(&mut decoder)
        .and_then(|value| decoder.end().map(|()| value))
        .map_err(|error| ValidationError::invalid(&path, error))?;
    Ok(value)
}

struct Unique<'a>(&'a mut String);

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

fn append_key(path: &mut String, key: &str) {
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

pub(super) struct Field<'a> {
    pub(super) path: String,
    pub(super) value: &'a Value,
}

impl<'a> Field<'a> {
    pub(super) fn new(path: &str, value: &'a Value) -> Self {
        Self {
            path: path.to_owned(),
            value,
        }
    }

    pub(super) fn invalid(&self, message: impl fmt::Display) -> ValidationError {
        ValidationError::invalid(&self.path, message)
    }

    pub(super) fn child(&self, key: &str) -> String {
        let mut path = self.path.clone();
        append_key(&mut path, key);
        path
    }

    pub(super) fn get(&self, key: &str) -> Option<Self> {
        self.value.get(key).map(|value| Self {
            path: self.child(key),
            value,
        })
    }

    pub(super) fn require(&self, key: &str) -> Result<Self> {
        self.get(key)
            .ok_or_else(|| ValidationError::invalid(&self.child(key), "missing required field"))
    }

    pub(super) fn object(&self) -> Result<&'a Map<String, Value>> {
        self.value.as_object().ok_or_else(|| self.invalid("expected an object"))
    }

    pub(super) fn only(&self, keys: &[&str]) -> Result<()> {
        for key in self.object()?.keys() {
            if !keys.contains(&key.as_str()) {
                return Err(ValidationError::invalid(&self.child(key), "unknown field"));
            }
        }
        Ok(())
    }

    pub(super) fn array(&self) -> Result<&'a [Value]> {
        self.value
            .as_array()
            .map(Vec::as_slice)
            .ok_or_else(|| self.invalid("expected an array"))
    }

    pub(super) fn text(&self) -> Result<&'a str> {
        self.value.as_str().ok_or_else(|| self.invalid("expected a string"))
    }

    pub(super) fn slug(&self) -> Result<&'a str> {
        let slug = self.text()?;
        check_slug(slug, &self.path)?;
        Ok(slug)
    }
}

pub(super) fn check_slug(slug: &str, path: &str) -> Result<()> {
    crate::validate_slug(slug).map_err(|_| {
        ValidationError::invalid(
            path,
            "expected 1–64 lowercase ASCII letters, digits or internal hyphens",
        )
    })
}

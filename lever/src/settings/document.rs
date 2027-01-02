// SPDX-License-Identifier: MIT

use super::{LeverSettings, SETTINGS_VERSION, unsupported_version};
use serde::de::value::MapAccessDeserializer;
use serde::de::{Deserialize, DeserializeSeed, Deserializer, Error, IntoDeserializer, MapAccess, SeqAccess, Visitor};
use std::collections::HashSet;
use std::fmt;

pub(super) fn parse(raw: &[u8]) -> serde_json::Result<LeverSettings> {
    let mut json = serde_json::Deserializer::from_slice(raw);
    let settings = LeverSettings::deserialize(Document(&mut json))?;
    json.end()?;
    Ok(settings)
}

pub(super) fn problem(raw: &[u8], error: &serde_json::Error) -> String {
    #[derive(serde::Deserialize)]
    struct Header {
        version: u32,
    }

    match serde_json::from_slice::<Header>(raw) {
        Ok(Header { version }) if version != SETTINGS_VERSION && raw.trim_ascii_start().starts_with(b"{") => {
            format!("is invalid: {} ({error})", unsupported_version(version))
        }
        Err(syntax) if !syntax.is_data() => format!("is not valid JSON: {syntax}"),
        _ => format!("is invalid: {error}"),
    }
}

struct Document<T>(T);

macro_rules! forward_scalars {
    ($($method:ident),*) => {
        $(
            fn $method<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, D::Error> {
                self.0.$method(visitor)
            }
        )*
    };
}

impl<'de, D: Deserializer<'de>> Deserializer<'de> for Document<D> {
    type Error = D::Error;

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _: &'static str,
        fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, D::Error> {
        self.0.deserialize_map(Object {
            visitor,
            keys: Keys::Named(fields),
        })
    }

    fn deserialize_map<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, D::Error> {
        self.0.deserialize_map(Object {
            visitor,
            keys: Keys::Map(HashSet::new()),
        })
    }

    fn deserialize_seq<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, D::Error> {
        self.0.deserialize_seq(Document(visitor))
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _: &'static str,
        _: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, D::Error> {
        self.0.deserialize_any(Choice(visitor))
    }

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, D::Error> {
        self.0.deserialize_map(Document(visitor))
    }

    forward_scalars!(
        deserialize_bool,
        deserialize_i8,
        deserialize_i16,
        deserialize_i32,
        deserialize_i64,
        deserialize_i128,
        deserialize_u8,
        deserialize_u16,
        deserialize_u32,
        deserialize_u64,
        deserialize_u128,
        deserialize_f32,
        deserialize_f64,
        deserialize_char,
        deserialize_str,
        deserialize_string,
        deserialize_bytes,
        deserialize_byte_buf,
        deserialize_option,
        deserialize_unit,
        deserialize_identifier,
        deserialize_ignored_any
    );

    serde::forward_to_deserialize_any! { unit_struct newtype_struct tuple tuple_struct }
}

struct Choice<V>(V);

impl<'de, V: Visitor<'de>> Visitor<'de> for Choice<V> {
    type Value = V::Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.expecting(f)
    }

    fn visit_str<E: Error>(self, value: &str) -> Result<V::Value, E> {
        self.0.visit_enum(value.into_deserializer())
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<V::Value, A::Error> {
        let choice = self.0.visit_enum(MapAccessDeserializer::new(&mut map))?;
        if let Some(extra) = map.next_key::<String>()? {
            return Err(A::Error::custom(format_args!(
                "expected only one field, found an extra {:?}",
                short_key(&extra)
            )));
        }
        Ok(choice)
    }
}

enum Keys {
    Named(&'static [&'static str]),
    Map(HashSet<String>),
    Tagged(Option<String>),
}

struct Object<V> {
    visitor: V,
    keys: Keys,
}

impl<'de, V: Visitor<'de>> Visitor<'de> for Object<V> {
    type Value = V::Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a settings object")
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<V::Value, A::Error> {
        self.visitor.visit_map(Fields { map, keys: self.keys })
    }
}

fn short_key(key: &str) -> &str {
    &key[..key.floor_char_boundary(80)]
}

struct Fields<A> {
    map: A,
    keys: Keys,
}

impl<'de, A: MapAccess<'de>> MapAccess<'de> for Fields<A> {
    type Error = A::Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(&mut self, seed: K) -> Result<Option<K::Value>, A::Error> {
        let Some(key) = self.map.next_key::<String>()? else {
            return Ok(None);
        };
        match &mut self.keys {
            Keys::Named(allowed) if !allowed.contains(&key.as_str()) => {
                return Err(A::Error::custom(format_args!("unknown field {:?}", short_key(&key))));
            }
            Keys::Map(seen) => {
                if !seen.insert(key.clone()) {
                    return Err(A::Error::custom(format_args!("duplicate key {:?}", short_key(&key))));
                }
            }
            Keys::Tagged(tag) if matches!(key.as_str(), "mode" | "transport") => *tag = Some(key.clone()),
            _ => {}
        }
        seed.deserialize(key.into_deserializer()).map(Some)
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, A::Error> {
        let Keys::Tagged(tag) = &mut self.keys else {
            return self.map.next_value_seed(Document(seed));
        };
        let Some(tag) = tag.take() else {
            return self.map.next_value_seed(seed);
        };
        self.map
            .next_value_seed(Tag(seed))
            .map_err(|error| A::Error::custom(format_args!("In {tag}, {error}")))
    }
}

struct Tag<T>(T);

impl<'de, T: DeserializeSeed<'de>> DeserializeSeed<'de> for Tag<T> {
    type Value = T::Value;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<T::Value, D::Error> {
        deserializer.deserialize_str(self)
    }
}

impl<'de, T: DeserializeSeed<'de>> Visitor<'de> for Tag<T> {
    type Value = T::Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a string")
    }

    fn visit_str<E: Error>(self, value: &str) -> Result<T::Value, E> {
        self.0.deserialize(value.into_deserializer())
    }
}

impl<'de, V: Visitor<'de>> Visitor<'de> for Document<V> {
    type Value = V::Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.expecting(f)
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<V::Value, A::Error> {
        self.0.visit_map(Fields {
            map,
            keys: Keys::Tagged(None),
        })
    }

    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<V::Value, A::Error> {
        self.0.visit_seq(Document(seq))
    }
}

impl<'de, A: SeqAccess<'de>> SeqAccess<'de> for Document<A> {
    type Error = A::Error;

    fn next_element_seed<T: DeserializeSeed<'de>>(&mut self, seed: T) -> Result<Option<T::Value>, A::Error> {
        self.0.next_element_seed(Document(seed))
    }
}

impl<'de, T: DeserializeSeed<'de>> DeserializeSeed<'de> for Document<T> {
    type Value = T::Value;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<T::Value, D::Error> {
        self.0.deserialize(Document(deserializer))
    }
}

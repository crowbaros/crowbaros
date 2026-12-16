// SPDX-License-Identifier: MIT

use super::{Result, ValidationError};
use crate::json::{Unique, append_key};
use serde::de::DeserializeSeed;
use serde_json::{Map, Value};
use std::fmt;

pub(super) fn parse(bytes: &[u8], path: &str) -> Result<Value> {
    let mut decoder = serde_json::Deserializer::from_slice(bytes);
    let mut path = path.to_owned();
    let value = Unique(&mut path)
        .deserialize(&mut decoder)
        .and_then(|value| decoder.end().map(|()| value))
        .map_err(|error| ValidationError::invalid(&path, error))?;
    Ok(value)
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

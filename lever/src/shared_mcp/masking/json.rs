// SPDX-License-Identifier: MIT

use serde::{Deserialize, Deserializer, de::Visitor};
use std::borrow::Cow;
use std::collections::{HashMap, hash_map::Entry};
use zeroize::Zeroizing;

pub(super) struct Token {
    pub(super) decoded: Zeroizing<String>,
    pub(super) truncated: bool,
}

impl<'de> Deserialize<'de> for Token {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct StringBytes;

        impl Visitor<'_> for StringBytes {
            type Value = Token;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a JSON string")
            }

            fn visit_bytes<E>(self, bytes: &[u8]) -> Result<Token, E> {
                let decoded = String::from_utf8_lossy(bytes);
                Ok(Token {
                    truncated: matches!(decoded, Cow::Owned(_)),
                    decoded: Zeroizing::new(decoded.into_owned()),
                })
            }
        }

        deserializer.deserialize_bytes(StringBytes)
    }
}

#[derive(Default)]
pub(super) struct ObjectKeys(Vec<HashMap<String, Zeroizing<String>>>);

impl ObjectKeys {
    pub(super) fn syntax(&mut self, syntax: &str) {
        for byte in syntax.bytes() {
            match byte {
                b'{' => self.0.push(HashMap::new()),
                b'}' => {
                    self.0.pop();
                }
                _ => {}
            }
        }
    }

    pub(super) fn accepts(&mut self, name: &str, original: &str) -> bool {
        if !name.contains("[redacted]") {
            return true;
        }
        let Some(object) = self.0.last_mut() else {
            return false;
        };
        match object.entry(name.to_owned()) {
            Entry::Occupied(entry) => entry.get().as_str() == original,
            Entry::Vacant(entry) => {
                entry.insert(Zeroizing::new(original.to_owned()));
                true
            }
        }
    }
}

pub(super) fn escape_syntax(raw: &str, at: usize, len: usize) -> bool {
    let bytes = raw.as_bytes();
    let escaped = |start: usize| {
        bytes[start] == b'\\'
            && bytes[..start]
                .iter()
                .rev()
                .take_while(|b| **b == b'\\')
                .count()
                .is_multiple_of(2)
    };
    if len == 1 && at != 0 && matches!(bytes[at], b'n' | b'r' | b't' | b'b' | b'f') {
        return escaped(at - 1);
    }
    (2..=5).any(|offset| offset + len <= 6 && offset <= at && bytes[at - offset + 1] == b'u' && escaped(at - offset))
}

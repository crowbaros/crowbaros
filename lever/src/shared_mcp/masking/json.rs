// SPDX-License-Identifier: MIT

use std::collections::{HashMap, hash_map::Entry};
use zeroize::Zeroizing;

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

pub(super) fn unicode_digits(raw: &str, at: usize, len: usize) -> bool {
    let bytes = raw.as_bytes();
    (2..=5).any(|offset| {
        if offset + len > 6 || offset > at {
            return false;
        }
        let start = at - offset;
        bytes[start..].starts_with(b"\\u")
            && bytes[..start]
                .iter()
                .rev()
                .take_while(|b| **b == b'\\')
                .count()
                .is_multiple_of(2)
    })
}

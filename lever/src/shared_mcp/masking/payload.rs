// SPDX-License-Identifier: MIT

use super::{Field, Mask, Result};
use aho_corasick::{AhoCorasick, AhoCorasickKind};
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD},
};
use serde_json::Value;
use zeroize::Zeroizing;

const BINARY: &str = "The server sent binary data Lever could not safely forward. Check the resource.";

impl Mask<'_> {
    pub(super) fn binary(&self, encoded: &str) -> Result<()> {
        if self.values.iter().all(|(_, kind)| !kind.private()) {
            return Ok(());
        }
        self.identifier(encoded).map_err(|_| BINARY)?;
        let engine = if encoded.ends_with('=') {
            STANDARD
        } else {
            STANDARD_NO_PAD
        };
        let decoded = Zeroizing::new(engine.decode(encoded).map_err(|_| BINARY)?);
        let patterns = self.binary_patterns.get_or_init(|| {
            AhoCorasick::builder()
                .kind(Some(AhoCorasickKind::ContiguousNFA))
                .build(
                    self.values
                        .iter()
                        .filter_map(|(value, kind)| kind.private().then_some(value.as_bytes())),
                )
                .map_err(|_| BINARY)
        });
        if patterns.as_ref().map_err(|_| BINARY)?.is_match(decoded.as_slice()) {
            return Err(BINARY);
        }
        Ok(())
    }

    pub(super) fn content_text(&self, text: &mut String) -> Result<()> {
        if let Ok(mut document) = serde_json::from_str::<Value>(text) {
            if self.identifier(text).is_err() || text.contains('\\') {
                self.apply(&mut document, Field::Structured)?;
                let output = serde_json::to_string(&document).map_err(|_| super::PROTOCOL)?;
                self.identifier(&output)?;
                *text = output;
            }
        } else {
            self.text(text, false);
        }
        Ok(())
    }
}

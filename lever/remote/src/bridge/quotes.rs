// SPDX-License-Identifier: MIT

use super::wire::Quote;
use crowbar_protocol::quote::{MAX_TEXT_BYTES, Passage, blockquote, compose_message};

pub(super) fn message(text: String, quotes: &[Quote]) -> Result<String, &'static str> {
    if quotes.is_empty() {
        return Ok(text);
    }
    if quotes.iter().any(|quote| quote.text.len() > MAX_TEXT_BYTES) {
        return Err("A quote can be up to 64 KiB.");
    }
    let passages = quotes.iter().map(|quote| Passage {
        header: None,
        body: (!quote.text.trim().is_empty()).then(|| blockquote(quote.text.trim_end())),
        comment: &quote.comment,
    });
    Ok(compose_message(passages, &text))
}

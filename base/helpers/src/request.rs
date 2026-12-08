//! What every helper's socket shares: one JSON line in, one out.

use std::io::{BufRead, BufReader, Read};

/// The longest request line a helper reads, newline included.
pub(crate) const MAX_REQUEST: usize = 4096;

/// One request line of at most `max` bytes, ended by a newline.
pub(crate) fn read_line(stream: &mut impl Read, max: usize) -> Result<Vec<u8>, String> {
    read_buffered_line(&mut BufReader::new(stream), max)
}

pub(crate) fn read_buffered_line(stream: &mut impl BufRead, max: usize) -> Result<Vec<u8>, String> {
    crowbar_ipc::line::read_buffered_bounded_bytes(stream, max, true).map_err(|e| e.to_string())
}

/// A request line as a JSON object.
pub(crate) fn parse_object(line: &[u8]) -> Result<serde_json::Map<String, serde_json::Value>, String> {
    match serde_json::from_slice(line).map_err(|e| e.to_string())? {
        serde_json::Value::Object(object) => Ok(object),
        _ => Err("Request must be an object".into()),
    }
}

/// The reply for a refused or failed request.
pub(crate) fn refusal(error: impl std::fmt::Display) -> serde_json::Value {
    serde_json::json!({"ok": false, "error": error.to_string()})
}

//! Just enough JSON for Fulcrum's channels: one object per message, whose
//! values are strings, whole numbers, booleans, or null.
//!
//! A request on most channels is never more than that, so a nested value is
//! refused rather than read. The root helper's ask carries its act as
//! objects and arrays, read to a depth the reader names
//! ([`parse_object_nested`]). Nothing here can panic on what a peer sends.

use std::collections::BTreeMap;
use std::fmt::Write as _;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Value {
    String(String),
    Number(i64),
    Bool(bool),
    Null,
    Array(Vec<Value>),
    Object(BTreeMap<String, Value>),
}

/// Reads one flat object.
pub(crate) fn parse_object(text: &str) -> Result<BTreeMap<String, Value>, String> {
    parse_object_nested(text, 0)
}

/// Reads one object whose values may hold objects and arrays `depth` deep:
/// with a depth of 0, a nested value is refused.
pub(crate) fn parse_object_nested(text: &str, depth: usize) -> Result<BTreeMap<String, Value>, String> {
    let mut reader = Reader {
        bytes: text.as_bytes(),
        at: 0,
        depth,
    };
    reader.space();
    let object = reader.object()?;
    reader.space();
    if reader.at != reader.bytes.len() {
        return Err("more after the object".into());
    }
    Ok(object)
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
    /// How many more objects and arrays may nest inside the one being read.
    depth: usize,
}

impl Reader<'_> {
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.at).copied()
    }

    fn next(&mut self) -> Option<u8> {
        let byte = self.peek()?;
        self.at += 1;
        Some(byte)
    }

    fn space(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\r' | b'\n')) {
            self.at += 1;
        }
    }

    fn expect(&mut self, byte: u8) -> Result<(), String> {
        if self.next() == Some(byte) {
            Ok(())
        } else {
            Err(format!("expected {}", byte as char))
        }
    }

    fn object(&mut self) -> Result<BTreeMap<String, Value>, String> {
        self.expect(b'{')?;
        let mut object = BTreeMap::new();
        self.space();
        if self.peek() == Some(b'}') {
            self.at += 1;
            return Ok(object);
        }
        loop {
            self.space();
            let key = self.string()?;
            self.space();
            self.expect(b':')?;
            self.space();
            let value = self.value()?;
            if object.insert(key.clone(), value).is_some() {
                return Err(format!("the key {key:?} appears twice"));
            }
            self.space();
            match self.next() {
                Some(b',') => {}
                Some(b'}') => return Ok(object),
                _ => return Err("expected , or }".into()),
            }
        }
    }

    fn array(&mut self) -> Result<Vec<Value>, String> {
        self.expect(b'[')?;
        let mut items = Vec::new();
        self.space();
        if self.peek() == Some(b']') {
            self.at += 1;
            return Ok(items);
        }
        loop {
            self.space();
            items.push(self.value()?);
            self.space();
            match self.next() {
                Some(b',') => {}
                Some(b']') => return Ok(items),
                _ => return Err("expected , or ]".into()),
            }
        }
    }

    fn nested<T>(&mut self, read: impl FnOnce(&mut Self) -> Result<T, String>) -> Result<T, String> {
        let Some(inner) = self.depth.checked_sub(1) else {
            return Err("a value nests deeper than the request allows".into());
        };
        let outer = std::mem::replace(&mut self.depth, inner);
        let read = read(self);
        self.depth = outer;
        read
    }

    fn value(&mut self) -> Result<Value, String> {
        match self.peek() {
            Some(b'"') => self.string().map(Value::String),
            Some(b'-' | b'0'..=b'9') => self.number().map(Value::Number),
            Some(b't') => self.word("true").map(|()| Value::Bool(true)),
            Some(b'f') => self.word("false").map(|()| Value::Bool(false)),
            Some(b'n') => self.word("null").map(|()| Value::Null),
            Some(b'{') => self.nested(Self::object).map(Value::Object),
            Some(b'[') => self.nested(Self::array).map(Value::Array),
            _ => Err("expected a value".into()),
        }
    }

    fn word(&mut self, word: &str) -> Result<(), String> {
        if self.bytes[self.at..].starts_with(word.as_bytes()) {
            self.at += word.len();
            Ok(())
        } else {
            Err(format!("expected {word}"))
        }
    }

    fn number(&mut self) -> Result<i64, String> {
        let start = self.at;
        if self.peek() == Some(b'-') {
            self.at += 1;
        }
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.at += 1;
        }
        if matches!(self.peek(), Some(b'.' | b'e' | b'E')) {
            return Err("a request's numbers are whole".into());
        }
        std::str::from_utf8(&self.bytes[start..self.at])
            .ok()
            .and_then(|digits| digits.parse().ok())
            .ok_or_else(|| "a number out of range".into())
    }

    fn string(&mut self) -> Result<String, String> {
        self.expect(b'"')?;
        let mut out = String::new();
        loop {
            let start = self.at;
            while !matches!(self.peek(), None | Some(b'"' | b'\\')) {
                if self.peek().is_some_and(|byte| byte < 0x20) {
                    return Err("a control character in a string".into());
                }
                self.at += 1;
            }
            out.push_str(std::str::from_utf8(&self.bytes[start..self.at]).map_err(|_| "a string that is not UTF-8")?);
            match self.next() {
                Some(b'"') => return Ok(out),
                Some(b'\\') => {
                    let escaped = match self.next() {
                        Some(b'"') => '"',
                        Some(b'\\') => '\\',
                        Some(b'/') => '/',
                        Some(b'b') => '\u{8}',
                        Some(b'f') => '\u{c}',
                        Some(b'n') => '\n',
                        Some(b'r') => '\r',
                        Some(b't') => '\t',
                        Some(b'u') => {
                            let digits = self
                                .bytes
                                .get(self.at..self.at + 4)
                                .filter(|digits| digits.iter().all(u8::is_ascii_hexdigit))
                                .and_then(|digits| std::str::from_utf8(digits).ok())
                                .and_then(|digits| u32::from_str_radix(digits, 16).ok())
                                .ok_or("a bad \\u escape")?;
                            self.at += 4;
                            // Refuse UTF-16 surrogates rather than pairing them; no IPC request needs them.
                            char::from_u32(digits).ok_or("a \\u escape that is no character")?
                        }
                        _ => return Err("a bad escape".into()),
                    };
                    out.push(escaped);
                }
                _ => return Err("an unterminated string".into()),
            }
        }
    }
}

/// A string as JSON, quoted and escaped.
pub(crate) fn quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for character in text.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            control if (control as u32) < 0x20 || control == '\u{7f}' => {
                let _ = write!(out, "\\u{:04x}", control as u32);
            }
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flat_object_is_read() {
        let object = parse_object(r#" {"op": "focus_window", "id": "0x2a", "n": -3, "ok": true, "x": null} "#).unwrap();
        assert_eq!(object["op"], Value::String("focus_window".into()));
        assert_eq!(object["id"], Value::String("0x2a".into()));
        assert_eq!(object["n"], Value::Number(-3));
        assert_eq!(object["ok"], Value::Bool(true));
        assert_eq!(object["x"], Value::Null);
        assert_eq!(parse_object("{}").unwrap().len(), 0);
    }

    #[test]
    fn escapes_are_read_and_written() {
        let object = parse_object(r#"{"a":"tab\there \"q\" é"}"#).unwrap();
        assert_eq!(object["a"], Value::String("tab\there \"q\" é".into()));
        assert_eq!(quote("a\"b\\c\nd\u{1}"), r#""a\"b\\c\nd\u0001""#);
    }

    #[test]
    fn what_is_not_a_flat_object_is_refused() {
        for text in [
            "",
            "[]",
            r#"{"a":[1]}"#,
            r#"{"a":{"b":1}}"#,
            r#"{"a":1.5}"#,
            r#"{"a":1,"a":2}"#,
            r#"{"a":"unterminated}"#,
            r#"{"a":1} trailing"#,
            r#"{"a" 1}"#,
            r#"{"a":"\ud800"}"#,
            r#"{"a":"\u+041"}"#,
            r#"{"a":"\u-041"}"#,
            "{\"a\":\"\u{1}\"}",
            r#"{"a":99999999999999999999}"#,
        ] {
            assert!(parse_object(text).is_err(), "{text:?} was read");
        }
    }

    #[test]
    fn nested_values_are_read_only_as_deep_as_the_reader_allows() {
        let text = r#"{"act":{"title":"t","rows":[{"label":"l","value":"v","machine":true}]}}"#;
        assert!(parse_object(text).is_err());
        assert!(parse_object_nested(text, 2).is_err());
        let object = parse_object_nested(text, 3).unwrap();
        let Value::Object(act) = &object["act"] else {
            panic!("{object:?}");
        };
        let Value::Array(rows) = &act["rows"] else {
            panic!("{act:?}");
        };
        let Value::Object(row) = &rows[0] else {
            panic!("{rows:?}");
        };
        assert_eq!(row["machine"], Value::Bool(true));
        assert_eq!(parse_object_nested(r#"{"a":[],"b":{}}"#, 1).unwrap().len(), 2);
        for text in [
            r#"{"a":[1,]}"#,
            r#"{"a":[1 2]}"#,
            r#"{"a":{"b":1,}}"#,
            r#"{"a":[}"#,
            r#"{"a":{"b":1,"b":2}}"#,
        ] {
            assert!(parse_object_nested(text, 4).is_err(), "{text:?} was read");
        }
    }

    #[test]
    fn arbitrary_bytes_never_panic() {
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        for _ in 0..20_000 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let length = (seed % 24) as usize;
            const ALPHABET: &[u8] = b"{}[]\":,\\u0123456789abcdeftrunl- \x01";
            let bytes: Vec<u8> = (0..length)
                .map(|index| ALPHABET[((seed >> (index % 8 * 8)) as usize + index) % ALPHABET.len()])
                .collect();
            if let Ok(text) = std::str::from_utf8(&bytes) {
                let _ = parse_object(text);
                let _ = parse_object_nested(text, 5);
            }
        }
    }
}

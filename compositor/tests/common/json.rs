use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Json {
    Null,
    Bool(bool),
    Number(i64),
    String(String),
    Array(Vec<Json>),
    Object(BTreeMap<String, Json>),
}

impl Json {
    pub(crate) fn read(text: &str) -> Json {
        let mut reader = Reader {
            chars: text.chars().collect(),
            at: 0,
        };
        let value = reader.value();
        reader.space();
        assert_eq!(reader.at, reader.chars.len(), "more after the document: {text}");
        value
    }

    pub(crate) fn get(&self, name: &str) -> Option<&Json> {
        match self {
            Json::Object(fields) => fields.get(name),
            other => panic!("{other:?} is no object"),
        }
    }

    pub(crate) fn field(&self, name: &str) -> &Json {
        self.get(name)
            .unwrap_or_else(|| panic!("no field {name:?} in {self:?}"))
    }

    pub(crate) fn text(&self) -> &str {
        match self {
            Json::String(text) => text,
            other => panic!("{other:?} is no string"),
        }
    }

    pub(crate) fn items(&self) -> &[Json] {
        match self {
            Json::Array(items) => items,
            other => panic!("{other:?} is no array"),
        }
    }
}

struct Reader {
    chars: Vec<char>,
    at: usize,
}

impl Reader {
    fn space(&mut self) {
        while self.chars.get(self.at).is_some_and(char::is_ascii_whitespace) {
            self.at += 1;
        }
    }

    fn peek(&mut self) -> char {
        self.space();
        *self.chars.get(self.at).expect("the document ends early")
    }

    fn take(&mut self, wanted: char) -> bool {
        let found = self.peek() == wanted;
        self.at += usize::from(found);
        found
    }

    fn word(&mut self, word: &str, value: Json) -> Json {
        for wanted in word.chars() {
            assert_eq!(self.chars.get(self.at), Some(&wanted), "expected {word}");
            self.at += 1;
        }
        value
    }

    fn value(&mut self) -> Json {
        match self.peek() {
            '{' => self.object(),
            '[' => self.array(),
            '"' => Json::String(self.string()),
            't' => self.word("true", Json::Bool(true)),
            'f' => self.word("false", Json::Bool(false)),
            'n' => self.word("null", Json::Null),
            _ => self.number(),
        }
    }

    fn object(&mut self) -> Json {
        assert!(self.take('{'));
        let mut fields = BTreeMap::new();
        while !self.take('}') {
            assert!(fields.is_empty() || self.take(','), "an object without its comma");
            self.space();
            let key = self.string();
            assert!(self.take(':'), "{key:?} has no value");
            let value = self.value();
            assert!(fields.insert(key.clone(), value).is_none(), "{key:?} appears twice");
        }
        Json::Object(fields)
    }

    fn array(&mut self) -> Json {
        assert!(self.take('['));
        let mut items = Vec::new();
        while !self.take(']') {
            assert!(items.is_empty() || self.take(','), "an array without its comma");
            items.push(self.value());
        }
        Json::Array(items)
    }

    fn number(&mut self) -> Json {
        let start = self.at;
        while self.chars.get(self.at).is_some_and(|c| c.is_ascii_digit() || *c == '-') {
            self.at += 1;
        }
        let digits: String = self.chars[start..self.at].iter().collect();
        Json::Number(
            digits
                .parse()
                .unwrap_or_else(|_| panic!("{digits:?} is no whole number")),
        )
    }

    fn string(&mut self) -> String {
        assert_eq!(self.chars.get(self.at), Some(&'"'), "expected a string");
        self.at += 1;
        let mut out = String::new();
        loop {
            let next = *self.chars.get(self.at).expect("an unterminated string");
            self.at += 1;
            match next {
                '"' => return out,
                '\\' => {
                    let escaped = self.chars[self.at];
                    self.at += 1;
                    out.push(match escaped {
                        'n' => '\n',
                        'r' => '\r',
                        't' => '\t',
                        'b' => '\u{8}',
                        'f' => '\u{c}',
                        'u' => {
                            let digits: String = self.chars[self.at..self.at + 4].iter().collect();
                            self.at += 4;
                            char::from_u32(u32::from_str_radix(&digits, 16).expect("a \\u escape"))
                                .expect("a \\u escape that is a character")
                        }
                        other => other,
                    });
                }
                other => out.push(other),
            }
        }
    }
}

use super::plain;
use crowbar_ipc::secret::{Secret, wipe};
use crowbar_protocol::lever::{ClientRequest, MAX_SECRET_FIELD_BYTES, MAX_SECRET_FIELDS, SecretField, SecretValue};
use rustix::termios::{self, LocalModes, OptionalActions, SpecialCodeIndex, Termios};
use std::collections::BTreeMap;
use std::io::{self, IsTerminal, Write, stderr, stdin};

pub(crate) struct PrivateInput {
    saved: Termios,
    fields: Vec<SecretField>,
    index: usize,
    line: Secret,
    overflow: bool,
    values: BTreeMap<String, SecretValue>,
}

impl PrivateInput {
    pub(crate) fn open(fields: &[SecretField]) -> Option<Self> {
        let input = stdin();
        if !input.is_terminal() || !(1..=MAX_SECRET_FIELDS).contains(&fields.len()) {
            return None;
        }
        let saved = termios::tcgetattr(&input).ok()?;
        let mut quiet = saved.clone();
        quiet
            .local_modes
            .remove(LocalModes::ICANON | LocalModes::ECHO | LocalModes::ECHONL | LocalModes::IEXTEN);
        quiet.special_codes[SpecialCodeIndex::VMIN] = 1;
        quiet.special_codes[SpecialCodeIndex::VTIME] = 0;
        termios::tcsetattr(&input, OptionalActions::Flush, &quiet).ok()?;
        let entry = Self {
            saved,
            fields: fields.to_vec(),
            index: 0,
            line: Secret::with_capacity(MAX_SECRET_FIELD_BYTES),
            overflow: false,
            values: BTreeMap::new(),
        };
        eprintln!("  Ctrl+D declines this request.");
        entry.prompt();
        Some(entry)
    }

    fn prompt(&self) {
        let field = &self.fields[self.index];
        let optional = if field.optional { " (optional)" } else { "" };
        let hidden = if field.secret { " (hidden)" } else { "" };
        if let Some(placeholder) = &field.placeholder {
            eprintln!("  {}", plain(placeholder));
        }
        eprint!("  {}{optional}{hidden}: ", plain(&field.label));
        let _ = stderr().flush();
    }

    pub(crate) fn read(&mut self) -> io::Result<Option<String>> {
        let mut byte = [0];
        let count = rustix::io::read(stdin(), &mut byte)?;
        let result = if count == 0 {
            Some(String::from("\x04"))
        } else {
            self.feed(byte[0])
        };
        wipe(&mut byte);
        Ok(result)
    }

    fn feed(&mut self, byte: u8) -> Option<String> {
        let visible = !self.fields[self.index].secret && stderr().is_terminal();
        match byte {
            4 => return Some(String::from("\x04")),
            b'\r' | b'\n' => {
                if !self.overflow
                    && let Ok(line) = std::str::from_utf8(self.line.as_bytes())
                {
                    let line = line.to_owned();
                    self.line.clear();
                    return Some(line);
                }
                self.line.clear();
                self.overflow = false;
                eprintln!("\n  Use one line of up to {MAX_SECRET_FIELD_BYTES} bytes.");
                self.prompt();
            }
            8 | 127 if !self.line.is_empty() => {
                self.line.pop();
                while !self.line.is_empty() && std::str::from_utf8(self.line.as_bytes()).is_err() {
                    self.line.pop();
                }
                if visible {
                    eprint!("\x08 \x08");
                }
            }
            21 => {
                self.line.clear();
                self.overflow = false;
                eprintln!();
                self.prompt();
            }
            b'\t' | 32..=126 | 128..=255 => {
                if !self.line.push(byte) {
                    self.overflow = true;
                } else if visible {
                    let _ = stderr().write_all(&[byte]);
                }
            }
            _ => {}
        }
        None
    }

    pub(crate) fn accept(&mut self, thread: &str, request: &str, line: String) -> Option<ClientRequest> {
        eprintln!();
        let line = SecretValue::new(line);
        let values = if line.as_str() == "\x04" {
            None
        } else {
            let field = &self.fields[self.index];
            if !line.as_str().is_empty() {
                self.values.insert(field.name.clone(), line);
            } else if !field.optional {
                eprintln!("  This field is required.");
                self.prompt();
                return None;
            }
            self.index += 1;
            if self.index < self.fields.len() {
                self.prompt();
                return None;
            }
            Some(std::mem::take(&mut self.values))
        };
        Some(ClientRequest::AnswerSecret {
            thread: thread.to_owned(),
            request: request.to_owned(),
            values,
        })
    }
}

impl Drop for PrivateInput {
    fn drop(&mut self) {
        while let Err(rustix::io::Errno::INTR) = termios::tcsetattr(stdin(), OptionalActions::Flush, &self.saved) {}
    }
}

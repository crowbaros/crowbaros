use super::{AGENT, DENY, Review};
use rusqlite::{Connection, OpenFlags};
use std::fmt::Write;
use std::path::Path;

#[derive(Clone, Copy, PartialEq)]
enum Value<'a> {
    Int(u64),
    Bytes(&'a [u8]),
    Fixed,
}

fn varint(input: &mut &[u8]) -> Option<u64> {
    let mut value = 0;
    for shift in (0..64).step_by(7) {
        let (&byte, rest) = input.split_first()?;
        *input = rest;
        if shift == 63 && byte > 1 {
            return None;
        }
        value |= u64::from(byte & 127) << shift;
        if byte & 128 == 0 {
            return Some(value);
        }
    }
    None
}

struct Message<'a>(Vec<(u64, Value<'a>)>);

impl<'a> Message<'a> {
    fn parse(mut data: &'a [u8]) -> Option<Self> {
        let mut fields = Vec::new();
        while !data.is_empty() {
            let tag = varint(&mut data)?;
            if !(1..1 << 29).contains(&(tag >> 3)) || fields.len() >= 2048 {
                return None;
            }
            let field = match tag & 7 {
                0 => Value::Int(varint(&mut data)?),
                2 => {
                    let len = usize::try_from(varint(&mut data)?).ok()?;
                    let (value, rest) = data.split_at_checked(len)?;
                    data = rest;
                    Value::Bytes(value)
                }
                n @ (1 | 5) => {
                    data = data.get(if n == 1 { 8.. } else { 4.. })?;
                    Value::Fixed
                }
                _ => return None,
            };
            fields.push((tag >> 3, field));
        }
        Some(Self(fields))
    }

    fn values(&self, tag: u64) -> impl Iterator<Item = Value<'a>> + '_ {
        self.0.iter().filter_map(move |&(n, v)| (n == tag).then_some(v))
    }

    fn one(&self, tag: u64) -> Option<Value<'a>> {
        let mut values = self.values(tag);
        let value = values.next()?;
        values.next().is_none().then_some(value)
    }

    fn bytes(&self, tag: u64) -> Option<&'a [u8]> {
        match self.one(tag)? {
            Value::Bytes(bytes) => Some(bytes),
            _ => None,
        }
    }

    fn child(&self, tag: u64) -> Option<Self> {
        Self::parse(self.bytes(tag)?)
    }

    fn only(&self, tags: &[u64]) -> bool {
        self.0.iter().all(|(tag, _)| tags.contains(tag))
    }
}

fn uri(path: &str) -> String {
    let mut uri = String::from("file://");
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || b"/-_.~".contains(&byte) {
            uri.push(char::from(byte));
        } else {
            let _ = write!(uri, "%{byte:02X}");
        }
    }
    uri
}

fn read_only(policy: Message<'_>, cwd: &str) -> Option<()> {
    let rules = policy.child(2)?;
    let workspace = policy.child(3)?;
    (policy.only(&[1, 2, 3, 5, 6])
        && policy.child(1)?.0 == [(1, Value::Int(1))]
        && rules.only(&[2, 3])
        && rules.values(2).eq(DENY.iter().map(|s| Value::Bytes(s.as_bytes())))
        && rules
            .values(3)
            .all(|ask| ask == Value::Bytes(b"mcp(chrome_devtools/evaluate_script)"))
        && workspace.only(&[1, 3])
        && workspace.bytes(1)? == format!("read_file({cwd})").as_bytes()
        && workspace.bytes(3)? == b"write_file(/)"
        && policy.one(5)? == Value::Int(1)
        && policy.one(6)? == Value::Int(1))
    .then_some(())
}

fn files(loaded: Message<'_>, agent: &Path, hook: &Path, cwd: &str) -> Option<()> {
    let mut agent_seen = false;
    let mut hook_seen = false;
    for item in loaded.values(1) {
        let Value::Bytes(data) = item else { return None };
        let source = Message::parse(data)?;
        let path = Path::new(std::str::from_utf8(source.bytes(3)?).ok()?);
        match source.one(1)? {
            Value::Int(4) if path == agent && !agent_seen && source.bytes(2)? == AGENT.as_bytes() => agent_seen = true,
            Value::Int(6) if path == hook && !hook_seen => hook_seen = true,
            Value::Int(1)
                if matches!(path.file_name()?.to_str()?, "AGENTS.md" | "GEMINI.md")
                    && Path::new(cwd).starts_with(path.parent()?) => {}
            _ => return None,
        }
    }
    (agent_seen && hook_seen && loaded.only(&[1])).then_some(())
}

impl Review {
    fn matches(&self, session: &str, trajectory: &[u8], execution: &[u8], index: u64, error: &[u8]) -> Option<()> {
        let trajectory = Message::parse(trajectory)?;
        let executor = Message::parse(execution)?;
        let effective = executor.child(10)?;
        let settings = effective.child(1)?;
        let agent = self.agent();
        let cwd = &self.target.cwd;
        let folder = uri(cwd);
        let model = format!("{}-{}", self.target.model, self.target.effort);
        let step = Message::parse(error)?;
        let tools = settings.child(46)?;
        if trajectory.bytes(6)? != session.as_bytes()
            || trajectory.child(1)?.bytes(1)? != folder.as_bytes()
            || trajectory.bytes(7)? != folder.as_bytes()
            || trajectory.child(4)?.bytes(1)? != AGENT.as_bytes()
            || trajectory.child(10)?.bytes(5)? != b"off"
            || executor.one(1)? != Value::Int(9)
            || executor.one(3)? != Value::Int(index)
            || step.child(5)?.child(20)?.bytes(4)? != session.as_bytes()
            || step.child(24)?.child(3)?.bytes(1)? != self.marker.as_bytes()
            || effective.bytes(12)? != folder.as_bytes()
            || settings.bytes(28)? != model.as_bytes()
            || settings.child(57)?.bytes(8)? != uri(agent.to_str()?).as_bytes()
            || !tools.only(&[2, 3, 5])
            || tools.child(3)?.0 != [(1, Value::Bytes(b"read_file")), (2, Value::Int(1))]
        {
            return None;
        }
        read_only(settings.child(13)?.child(42)?, cwd)?;
        files(executor.child(18)?, &agent, &self.hook(), cwd)
    }

    pub(super) fn verify(&self, session: &str) -> Option<()> {
        if !super::super::workers::uuid(session) {
            return None;
        }
        let path = self
            .home
            .join(".gemini/antigravity-cli/conversations")
            .join(format!("{session}.db"));
        crowbar_fs::refuse_symlink_ancestors(&path).ok()?;
        let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW)
            .ok()?;
        db.busy_timeout(std::time::Duration::from_millis(250)).ok()?;
        db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON;")
            .ok()?;
        db.query_row(
            "SELECT meta.data, executor.data, step.idx, step.step_payload
             FROM trajectory_metadata_blob meta, executor_metadata executor, steps step
             WHERE meta.id='main' AND executor.idx=(SELECT MAX(idx) FROM executor_metadata)
               AND step.idx=(SELECT MAX(idx) FROM steps) AND step.step_type=17 AND step.status=3
               AND NOT EXISTS (SELECT 1 FROM parent_references)
               AND length(meta.data)<=131072 AND length(executor.data)<=131072 AND length(step.step_payload)<=16384",
            [],
            |r| {
                Ok(self.matches(
                    session,
                    r.get_ref(0)?.as_blob()?,
                    r.get_ref(1)?.as_blob()?,
                    u64::from(r.get::<_, u32>(2)?),
                    r.get_ref(3)?.as_blob()?,
                ))
            },
        )
        .ok()?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn malformed_and_ambiguous_session_fields_are_not_evidence() {
        for wire in [
            b"\x00\x01".as_slice(),
            b"\x08\x80",
            b"\x0a\x03a",
            b"\x12\x80",
            b"\x0b",
            b"\x09",
            b"\x15",
            b"\x08\xff\xff\xff\xff\xff\xff\xff\xff\xff\x02",
        ] {
            assert!(Message::parse(wire).is_none());
        }
        let fields = Message::parse(b"\x0a\x01a\x0a\x01a\x10\x01").unwrap();
        assert!(fields.bytes(1).is_none());
        assert!(fields.bytes(2).is_none());
        assert!(fields.bytes(3).is_none());
        assert!(!fields.only(&[1]));
        assert!(Message::parse(&b"\x08\x01".repeat(2049)).is_none());
    }
}

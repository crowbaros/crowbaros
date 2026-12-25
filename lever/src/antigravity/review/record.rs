use super::super::workers::uuid;
use super::{DENY, INSTRUCTIONS, Limited, plain_workspace};
use rusqlite::{Connection, OpenFlags};
use std::fmt::Write;
use std::io::{ErrorKind, Read};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::{Duration, Instant};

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

/// Whether the agent's own definition decides what it can do. Refuses the
/// CLI's other planners (2, 26, 36, 44), another agent or its settings
/// (39, 40, 41, 42), an autonomous run (55) and planned execution (60).
fn own_agent(planner: &Message<'_>) -> bool {
    let others = [2, 26, 36, 39, 40, 41, 42, 44, 60];
    planner.0.iter().all(|(tag, _)| !others.contains(tag)) && planner.values(55).all(|value| value == Value::Int(0))
}

/// Whether a read outside the folder still asks. Refuses automatic answers
/// (46, and 53 unless it denies), folders that need no request (10.16) and
/// a message tool added to the agent's own (50).
fn asks(tools: &Message<'_>) -> Option<bool> {
    for file in tools.values(10) {
        let Value::Bytes(file) = file else { return None };
        if Message::parse(file)?.values(16).next().is_some() {
            return Some(false);
        }
    }
    Some(
        [46, 50]
            .iter()
            .all(|&tag| tools.values(tag).all(|value| value == Value::Int(0)))
            && tools.values(53).all(|value| matches!(value, Value::Int(0 | 2))),
    )
}

fn read_tool(tools: Message<'_>) -> Option<()> {
    let sections = [
        "user_information",
        "mcp_servers",
        "skills",
        "user_rules",
        "messaging",
        "artifacts",
        "guidelines",
        "communication_style",
    ];
    let checks = [
        "message_continue_check",
        "terminal_step_check",
        "max_generator_invocations_check",
        "empty_output_continuation_check",
        "force_invocation",
        "no_tool_call_check",
    ];
    let mut prompts = tools.values(2);
    let Value::Bytes(first) = prompts.next()? else {
        return None;
    };
    let prompt = Message::parse(first)?;
    if !tools.only(&[2, 3, 5])
        || !prompt.only(&[1])
        || prompt.child(1)?.0
            != [
                (1, Value::Bytes(b"System Prompt")),
                (2, Value::Bytes(INSTRUCTIONS.as_bytes())),
            ]
        || tools.child(3)?.0 != [(1, Value::Bytes(b"read_file")), (2, Value::Int(1))]
    {
        return None;
    }
    for section in sections {
        let Value::Bytes(data) = prompts.next()? else {
            return None;
        };
        if Message::parse(data)?.0 != [(2, Value::Bytes(section.as_bytes()))] {
            return None;
        }
    }
    let mut guards = tools.values(5);
    for check in checks {
        let Value::Bytes(data) = guards.next()? else {
            return None;
        };
        if Message::parse(data)?.0 != [(1, Value::Bytes(check.as_bytes())), (2, Value::Int(1))] {
            return None;
        }
    }
    (prompts.next().is_none() && guards.next().is_none()).then_some(())
}

fn index_matches(message: &Message<'_>, tag: u64, number: u32) -> bool {
    if number == 0 {
        message.values(tag).next().is_none()
    } else {
        message.one(tag) == Some(Value::Int(u64::from(number)))
    }
}

fn step<'a>(data: &'a [u8], index: u32, session: &str, run: &[u8]) -> Option<Message<'a>> {
    let step = Message::parse(data)?;
    let metadata = step.child(5)?;
    let origin = metadata.child(20)?;
    (metadata.bytes(12)? == run
        && origin.bytes(4)? == session.as_bytes()
        && index_matches(&origin, 2, index)
        && step.one(4)? == Value::Int(3))
    .then_some(step)
}

impl Limited {
    fn matches(&self, session: &str, row: &rusqlite::Row<'_>) -> Option<()> {
        let blob = |index: usize| row.get_ref(index).ok()?.as_blob().ok();
        let trajectory = Message::parse(blob(0)?)?;
        let executor = Message::parse(blob(1)?)?;
        let last = row.get::<_, u32>(2).ok()?;
        let submitted = row.get::<_, u32>(4).ok()?;
        let run = executor.bytes(9)?;
        let end = step(blob(3)?, last, session, run)?;
        let input = step(blob(5)?, submitted, session, run)?;
        let contents = input.child(19)?;
        let effective = executor.child(10)?;
        let settings = effective.child(1)?;
        let sources = settings.child(57)?;
        let cwd = &self.target.cwd;
        let folder = uri(cwd);
        let model = format!("{}-{}", self.target.model, self.target.effort);
        if !uuid(std::str::from_utf8(run).ok()?)
            || trajectory.bytes(6)? != session.as_bytes()
            || trajectory.child(1)?.bytes(1)? != folder.as_bytes()
            || trajectory.bytes(7)? != folder.as_bytes()
            || trajectory.child(4)?.bytes(1)? != self.agent_name.as_bytes()
            || trajectory.child(10)?.bytes(5)? != b"off"
            || executor.one(1)? != Value::Int(2)
            || !index_matches(&executor, 3, last)
            || input.one(1)? != Value::Int(14)
            || contents.bytes(2)? != self.marker.as_bytes()
            || contents.child(3)?.bytes(1)? != self.marker.as_bytes()
            || (last != submitted
                && (submitted.checked_add(1)? != last
                    || end.one(1)? != Value::Int(101)
                    || end.child(114)?.child(4)?.bytes(2)? != session.as_bytes()
                    || end.child(114)?.child(4)?.bytes(3)? != b"system"))
            || effective.bytes(12)? != folder.as_bytes()
            || settings.bytes(28)? != model.as_bytes()
            || sources.bytes(8)? != uri(self.agent().to_str()?).as_bytes()
            || !executor.bytes(18)?.is_empty()
        {
            return None;
        }
        for tag in [2, 4, 7, 9] {
            if sources.child(tag)?.0 != [(1, Value::Int(0))] {
                return None;
            }
        }
        if sources.values(3).next().is_some() && sources.child(3)?.0 != [(1, Value::Int(0))]
            || sources.values(6).next().is_some()
            || !sources.values(14).all(|value| value == Value::Int(0))
        {
            return None;
        }
        let tools = settings.child(13)?;
        if !own_agent(&settings) || !asks(&tools)? {
            return None;
        }
        read_tool(settings.child(46)?)?;
        read_only(tools.child(42)?, cwd)
    }

    fn database(&self, session: &str) -> Option<Connection> {
        if !uuid(session) {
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
        Some(db)
    }

    pub(super) fn wait_for_marker(&self, session: &str, mut cancel: &UnixStream) -> bool {
        let deadline = Instant::now() + Duration::from_secs(2);
        if !uuid(session) || cancel.set_read_timeout(Some(Duration::from_millis(10))).is_err() {
            return false;
        }
        while Instant::now() < deadline {
            if let Some(db) = self.database(session)
                && db
                    .query_row(
                        "SELECT instr(step_payload,?1)>0 FROM steps
                     WHERE idx=(SELECT MAX(idx) FROM steps WHERE step_type=14)
                       AND status=3 AND length(step_payload)<=16384",
                        [self.marker.as_bytes()],
                        |r| r.get::<_, bool>(0),
                    )
                    .unwrap_or(false)
            {
                return true;
            }
            if !matches!(cancel.read(&mut [0]), Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut))
            {
                break;
            }
        }
        false
    }

    pub(super) fn verify(&self, session: &str) -> Option<()> {
        if !plain_workspace(Path::new(&self.target.cwd)) {
            return None;
        }
        self.database(session)?
            .query_row(
                "SELECT meta.data, executor.data, last.idx, last.step_payload, input.idx, input.step_payload
             FROM trajectory_metadata_blob meta, executor_metadata executor, steps last, steps input
             WHERE meta.id='main' AND executor.idx=(SELECT MAX(idx) FROM executor_metadata)
               AND last.idx=(SELECT MAX(idx) FROM steps) AND last.step_type IN (14,101) AND last.status=3
               AND input.idx=(SELECT MAX(idx) FROM steps WHERE step_type=14) AND input.status=3
               AND NOT EXISTS (SELECT 1 FROM parent_references)
               AND length(meta.data)<=131072 AND length(executor.data)<=131072
               AND length(last.step_payload)<=16384 AND length(input.step_payload)<=16384",
                [],
                |r| Ok(self.matches(session, r)),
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

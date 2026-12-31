use crate::sys::{self, PidFd};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{BufRead, BufReader};

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(super) struct ProcessId {
    pub(super) started: u64,
    pub(super) pid: u32,
}

pub(super) struct Process {
    pub(super) id: ProcessId,
    pub(super) fd: PidFd,
}

impl Process {
    pub(super) fn open(pid: u32) -> Option<Self> {
        let fd = PidFd::open(pid).ok()?;
        let id = ProcessId {
            started: sys::start_time(pid)?,
            pid,
        };
        (!fd.has_exited()).then_some(Self { id, fd })
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum Listener {
    Tcp(u16),
    Local,
}

pub(super) struct Child {
    pub(super) process: Process,
    pub(super) sockets: HashMap<u64, Listener>,
    pub(super) parent: Option<u32>,
    pub(super) group: Option<u32>,
    pub(super) session: Option<u32>,
    pub(super) arguments: Vec<[u8; 32]>,
    pub(super) name: Option<String>,
}

pub(super) struct Families<'a> {
    pub(super) by_pid: HashMap<u32, &'a Child>,
    children: HashMap<u32, Vec<ProcessId>>,
}

impl<'a> Families<'a> {
    pub(super) fn from_children(children: impl IntoIterator<Item = &'a Child>) -> Self {
        let mut families = Self {
            by_pid: HashMap::new(),
            children: HashMap::new(),
        };
        for child in children {
            let id = child.process.id;
            families.by_pid.insert(id.pid, child);
            if let Some(parent) = child.parent {
                families.children.entry(parent).or_default().push(id);
            }
        }
        families
    }

    pub(super) fn follow_adoptions(
        &mut self,
        parents: &mut HashMap<ProcessId, ProcessId>,
        commands: &HashSet<ProcessId>,
        traced: &super::CommandRoots,
    ) {
        let previous = std::mem::take(parents);
        for child in self.by_pid.values() {
            let id = child.process.id;
            if !commands.contains(&id)
                && let Some(parent) = child.parent.and_then(|pid| self.by_pid.get(&pid))
                && parent.process.id.started <= id.started
            {
                parents.insert(id, parent.process.id);
            }
        }
        let seen = |id: ProcessId| self.by_pid.get(&id.pid).is_some_and(|p| p.process.id == id);
        for &id in previous.keys() {
            if commands.contains(&id) || parents.contains_key(&id) || !seen(id) && !traced.contains_key(&id) {
                continue;
            }
            let mut ancestor = id;
            for _ in 0..previous.len() {
                let Some(&parent) = previous.get(&ancestor) else { break };
                if seen(parent) || traced.contains_key(&parent) {
                    parents.entry(id).or_insert(parent);
                    if !seen(id) {
                        break;
                    }
                    if seen(parent) {
                        self.children.entry(parent.pid).or_default().push(id);
                        break;
                    }
                }
                if commands.contains(&parent) {
                    break;
                }
                ancestor = parent;
            }
        }
    }

    pub(super) fn branch(&self, mut roots: Vec<ProcessId>, other_jobs: &HashSet<ProcessId>) -> HashSet<ProcessId> {
        roots.retain(|id| self.by_pid.get(&id.pid).is_some_and(|p| p.process.id == *id));
        let mut result = HashSet::new();
        while let Some(id) = roots.pop() {
            if result.insert(id)
                && let Some(found) = self.children.get(&id.pid)
            {
                roots.extend(
                    found
                        .iter()
                        .copied()
                        .filter(|child| child.started >= id.started && !other_jobs.contains(child)),
                );
            }
        }
        result
    }
}

pub(super) fn process_arguments(raw: &[u8], name: Option<&str>) -> Vec<[u8; 32]> {
    let mut matches = vec![Sha256::digest(raw).into()];
    let Some(end) = raw.iter().position(|b| *b == 0) else {
        return matches;
    };
    let rest = &raw[end + 1..];
    const COMM_BYTES: usize = 15;
    if let Some(name) = name
        && name.as_bytes() == &raw[..end.min(COMM_BYTES)]
        && !rest.is_empty()
        && rest.iter().all(|&byte| byte == 0)
        && let Ok(title) = str::from_utf8(&raw[..end])
        && let Some(script) = title.strip_prefix("npm run ")
        && !script.is_empty()
        && !script.contains(char::is_whitespace)
    {
        matches.push(Sha256::digest(format!("npm\0run\0{script}\0")).into());
    }
    let program = raw[..end].rsplit(|b| *b == b'/').next().unwrap_or_default();
    if !matches!(
        program,
        b"python3" | b"python" | b"node" | b"ruby" | b"perl" | b"sh" | b"bash" | b"dash" | b"zsh"
    ) {
        return matches;
    }
    let Some(script) = rest.split(|b| *b == 0).next() else {
        return matches;
    };
    if script.starts_with(b"/") || script.starts_with(b"./") || script.starts_with(b"../") {
        matches.push(Sha256::digest(rest).into());
        if script.starts_with(b"/")
            && let Some(last) = script.iter().rposition(|b| *b == b'/')
        {
            matches.push(Sha256::digest(&rest[last + 1..]).into());
        }
    }
    matches
}

pub(super) fn commands(pids: Vec<u32>, terminal_helper: &[&str], reported: &HashSet<ProcessId>) -> Vec<Child> {
    let mut commands = Vec::new();
    let mut servers = Vec::new();
    let mut helpers = HashSet::new();
    for pid in pids {
        let Some(process) = Process::open(pid) else {
            continue;
        };
        let name = sys::process_command(pid);
        let args = sys::command_arguments(pid);
        if args.shared_server {
            servers.push(process.id);
        }
        if sys::is_harness_helper(name.as_deref(), &args, terminal_helper) {
            helpers.insert(process.id);
        }
        let arguments = process_arguments(&args.raw, name.as_deref());
        let family = sys::parent_group_session(pid).filter(|_| !process.fd.has_exited());
        commands.push(Child {
            process,
            name,
            sockets: HashMap::new(),
            parent: family.map(|(parent, _, _)| parent),
            group: family.map(|(_, group, _)| group),
            session: family.map(|(_, _, session)| session),
            arguments,
        });
    }
    if !servers.is_empty() {
        helpers.extend(Families::from_children(&commands).branch(servers, reported));
    }
    commands.retain(|child| !helpers.contains(&child.process.id));
    commands
}

pub(super) fn children(pids: Vec<u32>, terminal_helper: &[&str], reported: &HashSet<ProcessId>) -> Vec<Child> {
    let mut children = commands(pids, terminal_helper, reported);
    let mut sockets: HashMap<u64, Vec<usize>> = HashMap::new();
    for (index, child) in children.iter().enumerate() {
        let pid = child.process.id.pid;
        let Ok(entries) = fs::read_dir(format!("/proc/{pid}/fd")) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(link) = fs::read_link(entry.path()) else {
                continue;
            };
            if let Some(inode) = link.to_str().and_then(socket_inode) {
                sockets.entry(inode).or_default().push(index);
            }
        }
    }
    if !sockets.is_empty() {
        for table in ["/proc/net/tcp", "/proc/net/tcp6", "/proc/net/unix"] {
            let Ok(file) = fs::File::open(table) else { continue };
            let parse = if table == "/proc/net/unix" {
                local_listener
            } else {
                tcp_listener
            };
            for row in BufReader::new(file).split(b'\n').map_while(Result::ok) {
                if let Some((inode, listener)) = parse(&String::from_utf8_lossy(&row))
                    && let Some(holders) = sockets.get(&inode)
                {
                    for &index in holders {
                        children[index].sockets.insert(inode, listener);
                    }
                }
            }
        }
    }
    children
}

pub(super) fn socket_inode(link: &str) -> Option<u64> {
    link.strip_prefix("socket:[")?.strip_suffix(']')?.parse().ok()
}

fn local_listener(row: &str) -> Option<(u64, Listener)> {
    let mut fields = row.split_whitespace();
    let flags = u32::from_str_radix(fields.nth(3)?, 16).ok()?;
    if flags & 0x10000 == 0 || !matches!(fields.next()?, "0001" | "0005") || fields.next()? != "01" {
        return None;
    }
    Some((fields.next()?.parse().ok()?, Listener::Local))
}

fn tcp_listener(row: &str) -> Option<(u64, Listener)> {
    let mut fields = row.split_whitespace();
    let (_, port) = fields.nth(1)?.rsplit_once(':')?;
    if fields.nth(1)? != "0A" {
        return None;
    }
    let inode = fields.nth(5)?.parse().ok()?;
    Some((inode, Listener::Tcp(u16::from_str_radix(port, 16).ok()?)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn local_listeners_exclude_connected_sockets_and_datagrams(
            inode in 1..=u64::MAX, kind in 1..=5u8, state in 1..=4u8, accepts in any::<bool>()
        ) {
            let flags = if accepts { "00010000" } else { "00000000" };
            let row = format!("0000000000000000: 00000002 00000000 {flags} {kind:04X} {state:02X} {inode} some path");
            let listener = accepts && matches!(kind,1 | 5) && state == 1;
            prop_assert_eq!(local_listener(&row), listener.then_some((inode,Listener::Local)));
        }

        #[test]
        fn only_listening_sockets_supply_a_port(
            inode in 1..=u64::MAX, port in 1..=u16::MAX,
            state in prop_oneof![Just(10u8),any::<u8>()], v6 in any::<bool>()
        ) {
            let address = if v6 { "00000000000000000000000000000000" } else { "0100007F" };
            let row = format!("   0: {address}:{port:04X} {address}:0000 {state:02X} 00000000:00000000 00:00000000 00000000  1000 0 {inode} 1");
            prop_assert_eq!(tcp_listener(&row), (state == 10).then_some((inode,Listener::Tcp(port))));
            prop_assert_eq!(socket_inode(&format!("socket:[{inode}]")), Some(inode));
            prop_assert_eq!(socket_inode(&format!("pipe:[{inode}]")), None);
        }
    }
}

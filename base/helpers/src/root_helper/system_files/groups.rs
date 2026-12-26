use std::fs;
use std::io;
use std::path::Path;
use std::process::{Command, Stdio};

const GROUPS: &str = "etc/group";
const ACCOUNTS: &str = "etc/passwd";
pub(super) const JOINED: &str = "someone is a member";
const FIRST_ORDINARY_ID: u32 = 1000;

pub(super) trait GroupTools: Send + Sync {
    fn add(&self, name: &str) -> Result<(), String>;
    fn remove(&self, name: &str) -> Result<(), String>;
}

pub(super) struct SystemGroupTools;

impl GroupTools for SystemGroupTools {
    fn add(&self, name: &str) -> Result<(), String> {
        ran(Command::new("/usr/bin/groupadd").arg(name))
    }

    fn remove(&self, name: &str) -> Result<(), String> {
        ran(Command::new("/usr/bin/groupdel").arg(name))
    }
}

fn ran(command: &mut Command) -> Result<(), String> {
    let output = command
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
        .map_err(|error| error.to_string())?;
    if output.status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&output.stderr);
    Err(said.trim().replace('\n', " "))
}

#[derive(Clone, Copy)]
pub(super) struct Group {
    pub(super) id: u32,
    pub(super) is_joined: bool,
}

impl Group {
    pub(super) fn why_not_an_apps_own(self, is_made_for_it: bool) -> Option<String> {
        if self.id < FIRST_ORDINARY_ID {
            Some(format!("its ID is {}, one of the system's", self.id))
        } else if self.is_joined && !is_made_for_it {
            Some(JOINED.into())
        } else {
            None
        }
    }
}

pub(super) struct AllGroups {
    groups: String,
    accounts: String,
}

impl AllGroups {
    pub(super) fn read(root: &Path) -> io::Result<Self> {
        let text = |file| Ok::<_, io::Error>(String::from_utf8_lossy(&fs::read(root.join(file))?).into_owned());
        Ok(Self {
            groups: text(GROUPS)?,
            accounts: text(ACCOUNTS)?,
        })
    }

    pub(super) fn named(&self, name: &str) -> io::Result<Option<Group>> {
        let line = self.groups.lines().find(|line| line.split(':').next() == Some(name));
        line.map(|line| {
            let id = id_in(line).ok_or_else(|| io::Error::other(format!("the group {name} has no ID")))?;
            Ok(Group {
                id,
                is_joined: self.is_joined(id),
            })
        })
        .transpose()
    }

    fn is_joined(&self, id: u32) -> bool {
        let has_members = |line: &str| line.split(':').nth(3).is_some_and(|members| !members.trim().is_empty());
        let of_this_id = |line: &&str| id_in(line) == Some(id);
        self.groups.lines().filter(of_this_id).any(has_members)
            || self
                .accounts
                .lines()
                .any(|account| primary_group_in(account) == Some(id))
    }
}

fn id_in(group: &str) -> Option<u32> {
    group.split(':').nth(2)?.parse().ok()
}

fn primary_group_in(account: &str) -> Option<u32> {
    account.split(':').nth(3)?.parse().ok()
}

use super::Failure;
use super::acts::ServiceAct;
use crowbar_ipc::root_helper::{RootErrorCode, SERVICE_DIR, SERVICE_SOURCE_DIR, kept_up_service};
use serde_json::Value;
use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt, symlink};
use std::path::PathBuf;
use std::time::{Duration, Instant};

const SUPERVISOR: &str = "/usr/bin/runsv";
const WITHIN: Duration = Duration::from_secs(15);
const POLL: Duration = Duration::from_millis(50);

pub(super) struct Services {
    pub(super) on: PathBuf,
    pub(super) source: PathBuf,
    pub(super) owner: u32,
    pub(super) supervisor: PathBuf,
    pub(super) within: Duration,
    pub(super) is_kept_up: fn(&str) -> bool,
}

type FolderId = (u64, u64);

fn folder_id(at: PathBuf) -> Option<FolderId> {
    fs::metadata(at).ok().map(|about| (about.dev(), about.ino()))
}

impl Services {
    pub(super) fn of_the_system() -> Self {
        Self {
            on: SERVICE_DIR.into(),
            source: SERVICE_SOURCE_DIR.into(),
            owner: 0,
            supervisor: SUPERVISOR.into(),
            within: WITHIN,
            is_kept_up: |name| kept_up_service(name).is_some(),
        }
    }

    pub(super) fn check(&self, verb: ServiceAct, name: &str) -> Result<(), String> {
        match verb {
            ServiceAct::Enable => self.can_turn_on(name),
            ServiceAct::Disable if !self.is_linked(name) => {
                Err(format!("No service named '{name}' is turned on in {SERVICE_DIR}."))
            }
            ServiceAct::Start | ServiceAct::Stop | ServiceAct::Restart if !self.on.join(name).is_dir() => {
                Err(format!("No service named '{name}' is enabled in {SERVICE_DIR}."))
            }
            _ => Ok(()),
        }
    }

    fn can_turn_on(&self, name: &str) -> Result<(), String> {
        let source = self.source.join(name);
        let is_a_folder = fs::symlink_metadata(&source).is_ok_and(|about| about.is_dir() && about.uid() == self.owner);
        let can_run = fs::metadata(source.join("run"))
            .is_ok_and(|about| about.is_file() && about.uid() == self.owner && about.permissions().mode() & 0o111 != 0);
        if !is_a_folder || !can_run {
            return Err(format!("No service named '{name}' is in {SERVICE_SOURCE_DIR}."));
        }
        if source.join("down").exists() {
            return Err(format!(
                "{SERVICE_SOURCE_DIR}/{name}/down keeps '{name}' from starting with the machine. Remove that file first."
            ));
        }
        let is_free = fs::symlink_metadata(self.on.join(name)).is_err();
        if is_free || self.is_linked(name) {
            return Ok(());
        }
        Err(format!(
            "{SERVICE_DIR}/{name} is there already and is no link to {SERVICE_SOURCE_DIR}/{name}, so it is left as it is."
        ))
    }

    fn is_linked(&self, name: &str) -> bool {
        let source = self.source.join(name);
        fs::read_link(self.on.join(name)).is_ok_and(|to| {
            let same = |to: PathBuf| fs::canonicalize(to).ok().zip(fs::canonicalize(&source).ok());
            to == source || same(self.on.join(to)).is_some_and(|(to, source)| to == source)
        })
    }

    fn is_taken_up(&self, name: &str) -> bool {
        fs::OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(self.source.join(name).join("supervise/ok"))
            .is_ok()
    }

    pub(super) fn supervised_folders(&self, name: &str) -> BTreeSet<Option<FolderId>> {
        let command = format!("runsv\0{name}\0");
        let replaced = PathBuf::from(format!("{} (deleted)", self.supervisor.display()));
        let is_its_supervisor = |process: &PathBuf| {
            fs::metadata(process).is_ok_and(|about| about.uid() == self.owner)
                && fs::read(process.join("cmdline")).is_ok_and(|said| said == command.as_bytes())
                && fs::read_link(process.join("exe")).is_ok_and(|runs| runs == self.supervisor || runs == replaced)
        };
        let processes = fs::read_dir("/proc").into_iter().flatten().flatten();
        (processes.map(|process| process.path()))
            .filter(is_its_supervisor)
            .map(|process| folder_id(process.join("cwd")))
            .collect()
    }

    fn is_up(&self, name: &str) -> bool {
        let linked = folder_id(self.on.join(name));
        self.is_linked(name)
            && self.is_taken_up(name)
            && self.supervised_folders(name).iter().all(|folder| *folder == linked)
    }

    fn must_run_on(&self, name: &str) -> bool {
        (self.is_kept_up)(name) && self.is_linked(name) && !self.supervised_folders(name).is_empty()
    }

    fn comes_to(&self, is_so: impl Fn() -> bool) -> bool {
        let until = Instant::now() + self.within;
        while !is_so() {
            if Instant::now() >= until {
                return false;
            }
            std::thread::sleep(POLL);
        }
        true
    }

    fn let_go(&self, name: &str) -> io::Result<bool> {
        if self.is_linked(name) {
            fs::remove_file(self.on.join(name))?;
        }
        Ok(self.comes_to(|| self.supervised_folders(name).is_empty()))
    }

    pub(super) fn turn_on(&self, name: &str, start: impl FnOnce() -> Result<Value, Failure>) -> Result<Value, Failure> {
        self.can_turn_on(name)
            .map_err(|message| (RootErrorCode::InvalidInput, message))?;
        let seconds = self.within.as_secs();
        let is_off = |why: String| (RootErrorCode::IoError, format!("'{name}' was not turned on: {why}"));
        let is_on = |why: String| format!("'{name}' starts with the machine, and did not start now: {why}");
        if !self.is_up(name) && !self.must_run_on(name) {
            if !self.let_go(name).map_err(|e| is_off(e.to_string()))? {
                return Err(is_off(format!(
                    "runit did not let its earlier run go within {seconds} seconds. Try again later, or after a restart."
                )));
            }
            symlink(self.source.join(name), self.on.join(name)).map_err(|e| is_off(e.to_string()))?;
        }
        if !self.comes_to(|| self.is_taken_up(name)) {
            let why = format!("runit did not take it up within {seconds} seconds.");
            return Err((RootErrorCode::IoError, is_on(why)));
        }
        start().map_err(|(code, why)| (code, is_on(why)))
    }

    pub(super) fn turn_off(
        &self,
        name: &str,
        stop: impl FnOnce() -> Result<Value, Failure>,
        was_not_running: impl FnOnce() -> Result<Value, Failure>,
    ) -> Result<Value, Failure> {
        self.check(ServiceAct::Disable, name)
            .map_err(|message| (RootErrorCode::InvalidInput, message))?;
        let failed = |why: String| (RootErrorCode::IoError, why);
        let is_reached = self.is_taken_up(name);
        let stopped = if is_reached { stop()? } else { was_not_running()? };
        let is_let_go = self
            .let_go(name)
            .map_err(|e| failed(format!("'{name}' stopped, and still starts with the machine: {e}")))?;
        if !is_let_go && !is_reached {
            return Err(failed(format!(
                "'{name}' no longer starts with the machine, and may still run: runit did not let it go within {} seconds.",
                self.within.as_secs()
            )));
        }
        Ok(stopped)
    }
}

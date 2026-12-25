// SPDX-License-Identifier: MIT
//! The person's update check: every 6 hours it has the `crowbar` command look
//! for updates to Void's packages and to the vendor apps that do not update
//! themselves. What it found is kept for the bar and for Software, and an
//! update made since, by whichever program, is taken out. It installs nothing
//! and tells nobody.

#![forbid(unsafe_code)]

mod network;
mod plan;

use crowbar_actions::error::ActionError;
use crowbar_actions::job::Jobs;
use crowbar_actions::software::updates::{InstalledWatcher, ReadyUpdates, UpdateReport, UpdatesFound};
use crowbar_actions::software::{self, updates};
use crowbar_actions::vendor_apps::catalog::Machine;
use crowbar_protocol::describe::CROWBAR_PROGRAM;
use network::Routes;
use plan::{INTERVAL, Plan, RETRY};
use rustix::process::{Pid, Signal, kill_process_group};
use std::collections::HashMap;
use std::io;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const LOOK: Duration = Duration::from_secs(60);
const PAUSE: Duration = Duration::from_secs(1);
const CHECK_TIME: Duration = Duration::from_secs(5 * 60);

struct Service {
    jobs: Jobs,
    machine: Machine,
    installed: fn() -> Result<HashMap<String, String>, ActionError>,
    uptime: Box<dyn Fn() -> u64>,
    plan: Plan,
    changed: bool,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|home| home.is_absolute())
        .ok_or("HOME is not set to a folder's full path")?;
    let machine = Machine::of(home);
    let jobs = Jobs::for_user()?;
    let mut watcher = InstalledWatcher::new(jobs.clone(), machine.clone())?;
    let mut service = Service {
        jobs,
        machine,
        installed: software::installed_versions,
        uptime: Box::new(updates::uptime),
        plan: Plan::default(),
        changed: true,
    };
    loop {
        service.look(Path::new(CROWBAR_PROGRAM), now(), network::default_routes());
        match watcher.wait(LOOK) {
            Ok(true) => {
                service.changed = true;
                std::thread::sleep(PAUSE);
            }
            Ok(false) => {}
            Err(error) => {
                eprintln!("could not wait for a change to what is installed: {error}");
                std::thread::sleep(LOOK);
            }
        }
    }
}

impl Service {
    fn look(&mut self, crowbar: &Path, now: u64, routes: Routes) {
        self.plan.on_network(routes);
        if UpdateReport::read(&self.jobs).is_ok_and(|update| update.state.is_under_way()) {
            return;
        }
        if self.changed {
            let left = (self.installed)()
                .and_then(|installed| updates::leave_what_waits(&self.jobs, &installed, &self.machine));
            match left {
                Ok(()) => self.changed = false,
                Err(error) => eprintln!("could not compare the updates with what is installed: {error}"),
            }
        }
        let complete_at = ReadyUpdates::read(&self.jobs).complete_at;
        if !self.plan.is_due(now, (self.uptime)(), complete_at) {
            return;
        }
        let found = check(crowbar, CHECK_TIME);
        let up = (self.uptime)();
        match found {
            Ok(None) => self.plan.checked(up),
            Ok(Some(missed)) => {
                eprintln!("a part of the update check failed: {missed}");
                self.plan.check_failed(up, complete_at, INTERVAL);
            }
            Err(error) => {
                eprintln!("the update check failed: {error}");
                self.plan.check_failed(up, complete_at, RETRY);
            }
        }
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

fn check(crowbar: &Path, patience: Duration) -> Result<Option<String>, String> {
    let mut child = Command::new(crowbar)
        .args(["software", "check", "--json"])
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("could not start {}: {e}", crowbar.display()))?;
    let read = |pipe: Option<Box<dyn io::Read + Send>>| {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            if let Some(mut pipe) = pipe {
                let _ = pipe.read_to_end(&mut bytes);
            }
            bytes
        })
    };
    let stdout = read(child.stdout.take().map(|p| Box::new(p) as Box<dyn io::Read + Send>));
    let stderr = read(child.stderr.take().map(|p| Box::new(p) as Box<dyn io::Read + Send>));
    let deadline = Instant::now() + patience;
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = kill_process_group(Pid::from_child(&child), Signal::KILL);
            let _ = child.wait();
            return Err(format!("it took longer than {} s", patience.as_secs()));
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let (stdout, stderr) = (stdout.join().unwrap_or_default(), stderr.join().unwrap_or_default());
    if !status.success() {
        return Err(format!("{status}: {}", String::from_utf8_lossy(&stderr).trim()));
    }
    let found: UpdatesFound =
        serde_json::from_slice(&stdout).map_err(|e| format!("its answer could not be read: {e}"))?;
    Ok(found.out_of_reach())
}

#[cfg(test)]
mod tests;

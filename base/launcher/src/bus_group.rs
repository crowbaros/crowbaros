use crate::sys;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;

#[derive(Clone)]
pub(super) struct BusGroup(Option<Arc<File>>);

impl BusGroup {
    pub(super) fn prepare(dir: &Path, log: &mut dyn FnMut(&str)) -> Self {
        match open(dir) {
            Ok(procs) => Self(Some(Arc::new(procs))),
            Err(error) => {
                log(&format!(
                    "The buses' control group {} could not be made: {error}. \
                     A program that a bus starts for a thread will be taken for the person's",
                    dir.display()
                ));
                Self(None)
            }
        }
    }

    pub(super) fn hold(&self, mut command: Command) -> Command {
        if let Some(procs) = &self.0 {
            sys::enter_group(&mut command, Arc::clone(procs));
        }
        command
    }
}

fn open(dir: &Path) -> io::Result<File> {
    match fs::create_dir(dir) {
        Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error),
        _ => {}
    }
    OpenOptions::new().write(true).open(dir.join("cgroup.procs"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Stdio;
    use tempfile::TempDir;

    fn group(dir: &TempDir) -> std::path::PathBuf {
        let group = dir.path().join("crowbar-bus");
        fs::create_dir(&group).unwrap();
        File::create(group.join("cgroup.procs")).unwrap();
        group
    }

    fn prints_its_descriptors() -> Command {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "readlink /proc/$$/fd/*; echo ran"]);
        command
    }

    #[test]
    fn each_bus_enters_the_group_before_it_runs_and_keeps_no_way_to_it() {
        let dir = TempDir::new().unwrap();
        let group = group(&dir);
        let mut logged = Vec::new();
        for starts in 1..=3 {
            let held = BusGroup::prepare(&group, &mut |line| logged.push(line.to_owned()));
            for _ in 0..2 {
                let out = held.clone().hold(prints_its_descriptors()).output().unwrap();
                let said = String::from_utf8(out.stdout).unwrap();
                assert!(said.ends_with("ran\n") && !said.contains("cgroup.procs"), "{said}");
            }
            assert_eq!(
                fs::read_to_string(group.join("cgroup.procs")).unwrap(),
                "0\n0\n",
                "launcher {starts}"
            );
            fs::write(group.join("cgroup.procs"), "").unwrap();
        }
        assert!(logged.is_empty(), "{logged:?}");
    }

    #[test]
    fn a_group_that_cannot_be_made_is_logged_and_the_bus_still_starts() {
        let dir = TempDir::new().unwrap();
        let missing = dir.path().join("no-hierarchy/crowbar-bus");
        let mut logged = Vec::new();
        let held = BusGroup::prepare(&missing, &mut |line| logged.push(line.to_owned()));
        assert_eq!(logged.len(), 1);
        assert!(
            logged[0].contains("no-hierarchy/crowbar-bus could not be made"),
            "{logged:?}"
        );
        assert!(held.hold(prints_its_descriptors()).output().unwrap().status.success());
    }

    #[test]
    fn a_bus_that_cannot_enter_the_group_says_so_and_still_starts() {
        let full = Arc::new(OpenOptions::new().write(true).open("/dev/full").unwrap());
        let out = BusGroup(Some(full))
            .hold(prints_its_descriptors())
            .stderr(Stdio::piped())
            .output()
            .unwrap();
        assert!(out.status.success());
        let said = String::from_utf8(out.stderr).unwrap();
        assert!(said.contains("could not enter its control group"), "{said}");
    }
}

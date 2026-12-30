use super::super::acts::{ResolvedAct, ServiceAct, SoftwareAct};
use super::super::fulcrum::AskOutcome;
use super::super::services::Services;
use super::{FakeBackend, PERSON_UID, exchange_pair, exchange_stream, person_cred};
use crowbar_ipc::root_helper::{KEPT_UP_SERVICES, RootAct, RootErrorCode, RootReply, RootRequest};
use serde_json::{Value, json};
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt, symlink};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use tempfile::TempDir;

const LONG: Duration = Duration::from_secs(30);
const SHORT: Duration = Duration::from_millis(200);

struct Machine {
    dir: TempDir,
    services: Services,
}

impl Machine {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let services = Services {
            on: dir.path().join("service"),
            source: dir.path().join("sv"),
            owner: fs::metadata(dir.path()).unwrap().uid(),
            supervisor: fs::canonicalize("/bin/sh").unwrap(),
            within: SHORT,
            is_kept_up: |name| name.starts_with("kept"),
        };
        for folder in [&services.on, &services.source] {
            fs::create_dir(folder).unwrap();
        }
        Self { dir, services }
    }

    fn installs(&self, name: &str) -> PathBuf {
        let source = self.services.source.join(name);
        fs::create_dir_all(&source).unwrap();
        fs::create_dir_all(self.supervise(name)).unwrap();
        symlink(self.supervise(name), source.join("supervise")).unwrap();
        fs::write(source.join(name), RUNSV).unwrap();
        fs::write(source.join("run"), "#!/bin/sh\n").unwrap();
        fs::set_permissions(source.join("run"), fs::Permissions::from_mode(0o755)).unwrap();
        source
    }

    fn supervise(&self, name: &str) -> PathBuf {
        self.dir.path().join(format!("supervise.{name}"))
    }

    fn package_goes(&self, name: &str) {
        let gone = tempfile::tempdir_in(self.dir.path()).unwrap().keep();
        fs::rename(self.services.source.join(name), gone.join(name)).unwrap();
    }

    fn supervisor_lingers(&self, name: &str) {
        fs::write(self.supervise(name).join("lingers"), "").unwrap();
    }

    fn supervisor_can_go(&self, name: &str) {
        fs::remove_file(self.supervise(name).join("lingers")).unwrap();
    }

    fn is_run_from_where_its_link_leads(&self, name: &str) -> bool {
        let linked = fs::metadata(self.link(name)).unwrap();
        let folders = self.services.supervised_folders(name);
        !folders.is_empty()
            && folders
                .iter()
                .all(|folder| *folder == Some((linked.dev(), linked.ino())))
    }

    fn link(&self, name: &str) -> PathBuf {
        self.services.on.join(name)
    }

    fn target(&self, name: &str) -> Option<PathBuf> {
        fs::read_link(self.link(name)).ok()
    }
}

const RUNSV: &str = r#"supervise=$(readlink supervise)
exec 9> "$supervise/lock"
flock -n 9 || exit 111
[ -p "$supervise/ok" ] || mkfifo "$supervise/ok"
exec 8<> "$supervise/ok"
trap 'is_told=yes' TERM
while [ -z "$is_told" ] || [ -e "$supervise/lingers" ]; do sleep 0.02; done
"#;

struct Runit {
    ends: Arc<AtomicBool>,
    looks: Option<JoinHandle<()>>,
}

impl Runit {
    fn looks_at(folder: &Path) -> Self {
        let ends = Arc::new(AtomicBool::new(false));
        let (folder, told) = (folder.to_path_buf(), ends.clone());
        let looks = Some(thread::spawn(move || supervise(&folder, &told)));
        thread::sleep(SHORT);
        Self { ends, looks }
    }
}

impl Drop for Runit {
    fn drop(&mut self) {
        self.ends.store(true, Ordering::SeqCst);
        self.looks.take().unwrap().join().unwrap();
    }
}

fn supervise(services: &Path, ends: &AtomicBool) {
    let changed = || {
        fs::metadata(services)
            .map(|about| (about.mtime(), about.mtime_nsec()))
            .ok()
    };
    let mut known: HashMap<(u64, u64), Child> = HashMap::new();
    let mut leaving: Vec<Child> = Vec::new();
    let mut seen = None;
    while !ends.load(Ordering::SeqCst) {
        thread::sleep(Duration::from_millis(10));
        leaving.retain_mut(|runsv| runsv.try_wait().unwrap().is_none());
        let before = known.len();
        known.retain(|_, runsv| runsv.try_wait().unwrap().is_none());
        let now = changed();
        if now == seen && known.len() == before {
            continue;
        }
        seen = now;
        thread::sleep(Duration::from_millis(10));
        let mut there = HashSet::new();
        for link in fs::read_dir(services).unwrap().flatten() {
            let Ok(folder) = fs::metadata(link.path()) else {
                continue;
            };
            let folder = (folder.dev(), folder.ino());
            there.insert(folder);
            known.entry(folder).or_insert_with(|| {
                let mut runsv = Command::new("/bin/sh");
                runsv.arg0("runsv").arg(link.file_name()).current_dir(link.path());
                runsv.spawn().unwrap()
            });
        }
        let gone: Vec<_> = known.extract_if(|folder, _| !there.contains(folder)).collect();
        for (_, runsv) in gone {
            let term = format!("kill -TERM {}", runsv.id());
            assert!(Command::new("/bin/sh").args(["-c", &term]).status().unwrap().success());
            leaving.push(runsv);
        }
    }
    for mut runsv in known.into_values().chain(leaving) {
        runsv.kill().unwrap();
        runsv.wait().unwrap();
    }
}

fn is_supervised(source: &Path) -> fs::File {
    let ok = source.join("supervise/ok");
    assert!(Command::new("mkfifo").arg(&ok).status().unwrap().success());
    fs::OpenOptions::new().read(true).write(true).open(ok).unwrap()
}

fn supervisor_ends(ok: fs::File, source: &Path) {
    drop(ok);
    let mut open = fs::OpenOptions::new();
    open.write(true).custom_flags(libc::O_NONBLOCK);
    let until = Instant::now() + LONG;
    while open.open(source.join("supervise/ok")).is_ok() {
        assert!(
            Instant::now() < until,
            "a program that another test started keeps it open"
        );
        thread::sleep(Duration::from_millis(1));
    }
}

fn never() -> Result<Value, (RootErrorCode, String)> {
    panic!("sv does not run")
}

#[test]
fn a_service_is_linked_and_then_started_once_its_supervisor_is_there() {
    let machine = Machine::new();
    let source = machine.installs("tor");
    let _supervisor = is_supervised(&source);
    for _ in 0..2 {
        let started = Cell::new(false);
        let on = machine.services.turn_on("tor", || {
            assert_eq!(machine.target("tor"), Some(source.clone()), "it is linked first");
            started.set(true);
            Ok(json!(1))
        });
        assert_eq!(on, Ok(json!(1)));
        assert!(started.get());
    }
}

#[test]
fn a_service_that_does_not_come_up_stays_on_and_the_answer_says_that_it_starts_with_the_machine() {
    let machine = Machine::new();
    let source = machine.installs("tor");
    let (_, why) = machine.services.turn_on("tor", never).unwrap_err();
    assert!(
        why.contains("starts with the machine") && why.contains("did not take it up"),
        "{why}"
    );
    supervisor_ends(is_supervised(&source), &source);
    let (_, why) = machine.services.turn_on("tor", never).unwrap_err();
    assert!(
        why.contains("did not take it up"),
        "one left by an earlier supervisor: {why}"
    );
    fs::remove_file(source.join("supervise/ok")).unwrap();
    let _supervisor = is_supervised(&source);
    let failed = || Err((RootErrorCode::IoError, "timeout: down: tor".into()));
    let (_, why) = machine.services.turn_on("tor", failed).unwrap_err();
    assert!(
        why.contains("starts with the machine") && why.contains("timeout: down: tor"),
        "{why}"
    );
    assert_eq!(machine.target("tor"), Some(source));
}

#[test]
fn what_is_no_service_of_roots_or_is_in_the_way_is_refused_and_left_as_it_is() {
    let machine = Machine::new();
    let refused = |name: &str, says: &str| {
        let why = machine.services.check(ServiceAct::Enable, name).unwrap_err();
        assert!(why.contains(says), "{name}: {why}");
        assert_eq!(machine.services.turn_on(name, never).unwrap_err().1, why);
    };
    refused("absent", "No service named 'absent' is in /etc/sv");
    let plain = machine.installs("plain");
    fs::set_permissions(plain.join("run"), fs::Permissions::from_mode(0o644)).unwrap();
    refused("plain", "No service named 'plain'");
    symlink(machine.installs("real"), machine.services.source.join("linked")).unwrap();
    refused("linked", "No service named 'linked'");
    let down = machine.installs("down");
    fs::write(down.join("down"), "").unwrap();
    refused("down", "Remove that file first");

    let taken = machine.installs("taken");
    symlink(&plain, machine.link("taken")).unwrap();
    refused("taken", "is there already");
    assert_eq!(machine.target("taken"), Some(plain));
    fs::create_dir(machine.link("real")).unwrap();
    refused("real", "is there already");
    assert!(taken.join("run").exists());

    let anothers = Services {
        owner: machine.services.owner + 1,
        on: machine.services.on.clone(),
        source: machine.services.source.clone(),
        supervisor: machine.services.supervisor.clone(),
        ..machine.services
    };
    machine.installs("tor");
    assert!(anothers.check(ServiceAct::Enable, "tor").is_err());
}

#[test]
fn a_service_is_turned_off_once_it_stopped_and_one_that_does_not_stop_stays_on() {
    let machine = Machine::new();
    let source = machine.installs("tor");
    let not_on = machine.services.check(ServiceAct::Disable, "tor").unwrap_err();
    assert!(not_on.contains("No service named 'tor' is turned on"), "{not_on}");
    assert!(machine.services.turn_off("tor", never, never).is_err());

    symlink(&source, machine.link("tor")).unwrap();
    let supervisor = is_supervised(&source);
    let failed = || Err((RootErrorCode::IoError, "timeout: run: tor".into()));
    let (_, why) = machine.services.turn_off("tor", failed, never).unwrap_err();
    assert_eq!(why, "timeout: run: tor");
    assert!(machine.target("tor").is_some());

    let stopped = machine.services.turn_off(
        "tor",
        || {
            assert!(machine.target("tor").is_some(), "sv reaches it through its link");
            Ok(json!(1))
        },
        never,
    );
    assert_eq!(stopped, Ok(json!(1)));
    assert_eq!(machine.target("tor"), None);
    assert!(source.join("run").exists());

    supervisor_ends(supervisor, &source);
    symlink(&source, machine.link("tor")).unwrap();
    fs::remove_file(source.join("run")).unwrap();
    assert_eq!(machine.services.turn_off("tor", never, || Ok(json!(2))), Ok(json!(2)));
    assert_eq!(machine.target("tor"), None, "nothing ran it, or its package is gone");
}

fn only_here(name: &str) -> String {
    format!("{name}-{}", std::process::id())
}

fn yes() -> Result<Value, (RootErrorCode, String)> {
    Ok(json!(1))
}

#[test]
fn a_link_that_a_removed_package_left_is_made_again_so_that_runit_takes_the_package_up_that_came_back() {
    let mut machine = Machine::new();
    machine.services.within = LONG;
    let name = &only_here("came-back");
    symlink(machine.services.source.join(name), machine.link(name)).unwrap();
    let _runit = Runit::looks_at(&machine.services.on);
    machine.installs(name);
    let turns_on = || {
        machine.services.turn_on(name, || {
            assert!(machine.is_run_from_where_its_link_leads(name));
            yes()
        })
    };
    assert_eq!(turns_on(), yes(), "after a restart, when the link led nowhere");

    let link = || fs::symlink_metadata(machine.link(name)).unwrap().ino();
    let before = link();
    assert_eq!(turns_on(), yes());
    assert_eq!(link(), before, "one that is up is left as it is");

    machine.package_goes(name);
    machine.installs(name);
    assert!(!machine.is_run_from_where_its_link_leads(name));
    assert_eq!(turns_on(), yes(), "at once, when the earlier one still ran");
}

struct Named(Child);

impl Named {
    fn runs(mut program: Command, name: &str, folder: &Path) -> Self {
        program.arg0("runsv").arg(name).current_dir(folder);
        let named = Self(program.stdin(Stdio::null()).spawn().unwrap());
        let (at, until) = (format!("/proc/{}/cmdline", named.0.id()), Instant::now() + LONG);
        while fs::read(&at).unwrap() != format!("runsv\0{name}\0").into_bytes() {
            assert!(Instant::now() < until, "it does not run");
            thread::sleep(Duration::from_millis(1));
        }
        named
    }
}

impl Drop for Named {
    fn drop(&mut self) {
        self.0.kill().unwrap();
        self.0.wait().unwrap();
    }
}

#[test]
fn a_program_that_only_names_itself_as_a_services_supervisor_is_not_taken_for_it() {
    let mut machine = Machine::new();
    machine.services.within = LONG;
    let name = &only_here("named");
    machine.installs(name);
    let _runit = Runit::looks_at(&machine.services.on);
    machine.services.turn_on(name, yes).unwrap();
    let is_left = |machine: &Machine| {
        let link = fs::symlink_metadata(machine.link(name)).unwrap().ino();
        (link, machine.services.supervised_folders(name))
    };
    let before = is_left(&machine);

    let waits = machine.dir.path().join(name);
    assert!(Command::new("mkfifo").arg(&waits).status().unwrap().success());
    let mut other = Named::runs(Command::new("cat"), name, machine.dir.path());
    machine.services.within = SHORT;
    assert_eq!(machine.services.turn_on(name, yes), yes());
    assert_eq!(is_left(&machine), before);
    assert!(other.0.try_wait().unwrap().is_none());
}

#[test]
fn a_supervisor_whose_program_an_update_replaced_is_still_known() {
    let mut machine = Machine::new();
    let name = &only_here("replaced");
    let program = machine.dir.path().join("runsv");
    let sh = fs::canonicalize("/bin/sh").unwrap();
    assert!(Command::new("cp").args([&sh, &program]).status().unwrap().success());
    fs::write(machine.dir.path().join(name), "while :; do sleep 0.02; done\n").unwrap();
    machine.services.supervisor = program.canonicalize().unwrap();
    let _runsv = Named::runs(Command::new(&program), name, machine.dir.path());
    assert_eq!(machine.services.supervised_folders(name).len(), 1);
    fs::remove_file(&program).unwrap();
    assert_eq!(machine.services.supervised_folders(name).len(), 1);
}

#[test]
fn a_supervisor_caught_as_it_starts_a_program_names_its_folder_once() {
    let mut machine = Machine::new();
    let name = &only_here("starting");
    machine.services.supervisor = fs::canonicalize("/bin/sh").unwrap();
    fs::write(machine.dir.path().join(name), "while :; do sleep 0.02; done\n").unwrap();
    let supervisor = || Command::new(&machine.services.supervisor);
    let _runsv = Named::runs(supervisor(), name, machine.dir.path());
    let _starting = Named::runs(supervisor(), name, machine.dir.path());
    assert_eq!(machine.services.supervised_folders(name).len(), 1);
}

#[test]
fn turning_a_service_on_that_base_keeps_up_never_ends_what_runs_of_it() {
    let is_kept_up = Services::of_the_system().is_kept_up;
    assert!(KEPT_UP_SERVICES.iter().all(|(name, _)| is_kept_up(name)));
    assert!(!is_kept_up("tailscaled"));

    let mut machine = Machine::new();
    machine.services.within = LONG;
    let name = &only_here("kept");
    symlink(machine.services.source.join(name), machine.link(name)).unwrap();
    let _runit = Runit::looks_at(&machine.services.on);
    machine.installs(name);
    assert_eq!(machine.services.turn_on(name, yes), yes(), "nothing ran of it");
    assert!(machine.is_run_from_where_its_link_leads(name));

    let is_left = |machine: &Machine| {
        let link = fs::symlink_metadata(machine.link(name)).unwrap().ino();
        (link, machine.services.supervised_folders(name))
    };
    let before = is_left(&machine);
    machine.package_goes(name);
    let came_back = machine.installs(name);
    assert_eq!(machine.services.turn_on(name, yes), yes(), "sv reaches the earlier run");
    thread::sleep(SHORT);
    assert_eq!(is_left(&machine), before);
    assert!(!machine.is_run_from_where_its_link_leads(name));

    fs::remove_file(came_back.join("supervise")).unwrap();
    machine.services.within = SHORT;
    let (_, why) = machine.services.turn_on(name, never).unwrap_err();
    assert!(why.contains("starts with the machine"), "{why}");
    thread::sleep(SHORT);
    assert_eq!(is_left(&machine), before, "sv does not reach the earlier run");
}

#[test]
fn a_service_is_off_when_only_its_supervisor_lingers_and_is_not_turned_on_again_before_that_is_gone() {
    let mut machine = Machine::new();
    let name = &only_here("lingers");
    machine.installs(name);
    let _runit = Runit::looks_at(&machine.services.on);
    machine.services.within = LONG;
    machine.services.turn_on(name, yes).unwrap();

    machine.supervisor_lingers(name);
    machine.services.within = SHORT;
    assert_eq!(
        machine.services.turn_off(name, yes, never),
        yes(),
        "sv said that it stopped"
    );
    assert_eq!(machine.target(name), None);
    for _ in 0..2 {
        let (_, why) = machine.services.turn_on(name, never).unwrap_err();
        assert!(
            why.contains("was not turned on") && why.contains("earlier run"),
            "{why}"
        );
        assert_eq!(machine.target(name), None);
    }

    machine.supervisor_can_go(name);
    machine.services.within = LONG;
    machine.services.turn_on(name, yes).unwrap();
    machine.services.turn_off(name, yes, never).unwrap();
    assert!(
        machine.services.supervised_folders(name).is_empty(),
        "it is let go before the act ends"
    );
}

#[test]
fn a_service_whose_package_is_gone_is_off_only_once_what_ran_of_it_has_ended() {
    let mut machine = Machine::new();
    let name = &only_here("gone");
    let _runit = Runit::looks_at(&machine.services.on);
    for lingers in [false, true] {
        machine.installs(name);
        machine.services.within = LONG;
        machine.services.turn_on(name, yes).unwrap();
        machine.package_goes(name);
        if lingers {
            machine.supervisor_lingers(name);
            machine.services.within = SHORT;
        }
        let off = machine.services.turn_off(name, never, yes);
        assert_eq!(machine.target(name), None);
        assert_eq!(machine.services.supervised_folders(name).is_empty(), !lingers);
        match off {
            Ok(_) => assert!(!lingers),
            Err((_, why)) => assert!(lingers && why.contains("may still run"), "{why}"),
        }
    }
}

#[test]
fn a_service_may_be_turned_on_that_an_earlier_act_of_the_list_installs_and_no_other_way_unless_it_is_there() {
    let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
    backend.ask_outcome = AskOutcome::Approved;
    let install = RootAct::software_install(&["tailscale".into()], Some(false));
    let on = RootAct::service(ServiceAct::Enable, "tailscaled");
    let list = |acts: Vec<RootAct>| RootRequest::Batch { acts, thread_id: None };
    for acts in [vec![on.clone()], vec![on.clone(), install.clone()]] {
        let reply = exchange_pair(person_cred(), PERSON_UID, &backend, list(acts)).unwrap();
        assert!(
            matches!(&reply, RootReply::Error { code: RootErrorCode::InvalidInput, message } if message.contains("tailscaled")),
            "{reply:?}"
        );
    }
    assert!(backend.asked_as().is_empty());
    let (_, reply) = exchange_stream(person_cred(), PERSON_UID, &backend, list(vec![install, on])).unwrap();
    assert!(matches!(reply, RootReply::Ok { .. }), "{reply:?}");
    assert_eq!(backend.asked_as().len(), 1, "one yes for both");
    assert_eq!(
        backend.executed(),
        [
            ResolvedAct::Software(SoftwareAct::install(vec!["tailscale".into()], false)),
            ResolvedAct::Service {
                verb: ServiceAct::Enable,
                name: "tailscaled".into()
            },
        ]
    );
}

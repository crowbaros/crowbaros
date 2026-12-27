//! Apps of Void's packages installed, set up and removed as the `crowbar`
//! command does it, with a stand-in for the system: its package database, its
//! services and its programs. A stand-in root helper carries out what it is
//! asked there. Nothing of the machine is read or changed.

use super::software_jobs::{finish, install, job, start};
use super::software_updates::{Machine, says};
use crowbar_actions::describe::{ActionId, descriptor_for};
use crowbar_actions::job::{AppOutcome, JobRequest, NextStep, StepName, StepState};
use crowbar_actions::software::updates::ReadyUpdates;
use crowbar_ipc::root_helper::{
    AskRefusal, OutputStream, RESTORE_WAITS, RootAct, RootAction, RootErrorCode, RootReply, RootRequest,
    SystemFilesInstalled, SystemFilesOf,
};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant, SystemTime};

const TAILSCALE: &str = include_str!("../../../recipes/tailscale.toml");
const FROM_VOID: [(&str, &str); 10] = [
    ("blender", include_str!("../../../recipes/blender.toml")),
    ("docker", include_str!("../../../recipes/docker.toml")),
    ("firefox", include_str!("../../../recipes/firefox.toml")),
    ("gimp", include_str!("../../../recipes/gimp.toml")),
    ("kdenlive", include_str!("../../../recipes/kdenlive.toml")),
    ("libreoffice", include_str!("../../../recipes/libreoffice.toml")),
    ("signal", include_str!("../../../recipes/signal.toml")),
    ("syncthing", include_str!("../../../recipes/syncthing.toml")),
    ("telegram", include_str!("../../../recipes/telegram.toml")),
    ("vivaldi", include_str!("../../../recipes/vivaldi.toml")),
];
const LINK: &str = "https://login.tailscale.com/a/0123456789abc";
const STAYS: &str = "This machine's sign-in and your permission to manage Tailscale stay, in /var/lib/tailscale.";
const TAILSCALE_PROGRAM: &str = r#"at=$(dirname "$0")/../..
state=$(cat "$at/state" 2> /dev/null)
case "$1" in
  status | up)
    if ! [ -e "$at/var/service/tailscaled" ] || [ -e "$at/stopped" ]; then
      echo 'failed to connect to local tailscaled' >&2
      exit 1
    fi ;;
esac
case "$1" in
  status) echo "${state:-Logged out.}"; [ "$state" = Running ] ;;
  up)
    if ! [ -e "$at/operator" ]; then
      printf "Access denied: checkprefs access denied\n\nUse 'sudo tailscale up'.\n" >&2
      exit 1
    fi
    echo $$ > "$at/up"
    printf '\nTo authenticate, visit:\n\n\thttps://login.tailscale.com/a/0123456789abc\n\n' >&2
    exec sleep 300 ;;
  *) exit 9 ;;
esac"#;

struct Void {
    machine: Machine,
}

#[derive(Clone, Copy, PartialEq)]
enum Answer {
    Yes,
    YesOnceNoted,
    No,
    FailsAt(usize),
}

impl Void {
    fn new() -> Self {
        let machine = Machine::new();
        let uid = rustix::process::geteuid().as_raw();
        let void = Self { machine };
        for folder in ["var/db/xbps", "var/service", "usr/bin", "etc/sv"] {
            fs::create_dir_all(void.system(folder)).unwrap();
        }
        let accounts = format!("root:x:0:0::/root:/bin/sh\nalex:x:{uid}:{uid}::/home/alex:/bin/sh\n");
        fs::write(void.system("etc/passwd"), accounts).unwrap();
        void.machine.installed("");
        void.has("mesa");
        void
    }

    fn system(&self, path: &str) -> PathBuf {
        self.machine.dir.0.join("system").join(path)
    }

    fn recipe(&self, name: &str, text: &str) {
        fs::write(self.machine.dir.0.join(format!("shipped/{name}.toml")), text).unwrap();
    }

    fn app(&self, name: &str, void: &str) {
        self.recipe(name, &format!("description = \"An app\"\n[void]\n{void}"));
    }

    fn package_files(&self, package: &str, files: &[&str]) {
        fs::write(
            self.machine.dir.0.join(format!("bin/files-{package}")),
            files.join("\n") + "\n",
        )
        .unwrap();
    }

    fn tailscale(&self) {
        self.recipe("tailscale", TAILSCALE);
        self.package_files("tailscale", &["/etc/sv/tailscaled/run", "/usr/bin/tailscale"]);
        self.machine.program("../system/usr/bin/tailscale", TAILSCALE_PROGRAM);
    }

    fn has(&self, package: &str) {
        carry_out(&self.machine.dir.0, &RootAct::software_install(&[package.into()], None));
    }

    fn turns_on(&self, service: &str) {
        turn_on(&self.machine.dir.0, service);
    }

    fn is_on(&self, service: &str) -> bool {
        self.system("var/service").join(service).is_dir()
    }

    fn noted(&self, file: &str) -> Value {
        let path = self.machine.dir.0.join("home/.local/share/crowbaros/apps").join(file);
        fs::read(path).map_or(Value::Null, |text| serde_json::from_slice(&text).unwrap())
    }

    fn reported(&self, service: &str, status: &str) {
        let row = |state| format!("{state}: /var/service/{service}: {status}\n");
        let state = if status.starts_with("(pid") { "run" } else { "down" };
        fs::write(self.machine.dir.0.join("services"), row(state)).unwrap();
    }

    fn set_up_a_while_ago(&self) {
        let apps = self.machine.dir.0.join("home/.local/share/crowbaros/apps");
        let note = fs::File::open(apps.join(".set-up.json")).or_else(|_| fs::File::open(apps));
        note.unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(60))
            .unwrap();
    }

    fn next(&self, begin: &[&str]) -> Value {
        self.json(&[&["vendor-apps", "next", "tailscale"][..], begin].concat())
    }

    fn answers(&self, answer: Answer) -> Receiver<RootRequest> {
        let dir = self.machine.dir.0.clone();
        self.machine.root_helper_told(move |request, framed| {
            if let Some(name) = asks_what_root_has(request) {
                let folder = dir.join("system/opt").join(&name);
                let app = folder.is_dir().then(|| SystemFilesOf {
                    name,
                    folder: folder.display().to_string(),
                    in_place: None,
                    changing: false,
                });
                let result = json!(SystemFilesInstalled { app });
                return says(framed, &[RootReply::Ok { result }]);
            }
            if answer == Answer::No {
                let message = AskRefusal::Refused.message();
                let code = RootErrorCode::PermissionDenied;
                return says(framed, &[RootReply::Error { code, message }]);
            }
            says(framed, &[RootReply::Running]);
            let acts = acts_of(request);
            for (at, act) in acts.iter().enumerate() {
                if answer == Answer::FailsAt(at) {
                    let message = format!("Batch failed at act {} of {}: no answer.", at + 1, acts.len());
                    let code = RootErrorCode::IoError;
                    return says(framed, &[RootReply::Error { code, message }]);
                }
                if answer == Answer::YesOnceNoted {
                    wait_until_noted(&dir, act);
                }
                for text in carry_out(&dir, act) {
                    let stream = OutputStream::Stdout;
                    says(framed, &[RootReply::Output { stream, text }]);
                }
            }
            let result = json!({"action": "install", "packages": [], "exit_code": 0});
            says(framed, &[RootReply::Ok { result }]);
        })
    }

    fn json(&self, args: &[&str]) -> Value {
        self.machine.json(&[args, &["--json"]].concat())
    }

    fn show(&self, name: &str) -> Value {
        self.json(&["vendor-apps", "show", name])
    }

    fn listed(&self, name: &str) -> Value {
        let list = self.json(&["vendor-apps", "list"]);
        let apps = list["apps"].as_array().unwrap();
        apps.iter().find(|app| app["name"] == name).unwrap().clone()
    }

    fn refused(&self, args: &[&str]) -> String {
        let out = self.machine.run(args);
        assert!(!out.status.success(), "{args:?}");
        String::from_utf8(out.stderr).unwrap()
    }
}

fn acts_of(request: &RootRequest) -> Vec<RootAct> {
    match request {
        RootRequest::Act { act, .. } => vec![act.clone()],
        RootRequest::Batch { acts, .. } => acts.clone(),
        RootRequest::Status { .. } => Vec::new(),
    }
}

fn asks_what_root_has(request: &RootRequest) -> Option<String> {
    let [RootAct::Action { thing, act, args }] = &acts_of(request)[..] else {
        return None;
    };
    let is_it = RootAction::named(thing, act) == Some(RootAction::SystemFilesInstalled);
    is_it.then(|| args["name"].as_str().unwrap().to_string())
}

fn lists_snapshots(request: &RootRequest) -> bool {
    acts_of(request) == [RootAct::snapshots_list()]
}

fn asked(told: &Receiver<RootRequest>) -> Vec<String> {
    let needs_a_yes = |request: &RootRequest| asks_what_root_has(request).is_none() && !lists_snapshots(request);
    let requests: Vec<RootRequest> = told.try_iter().filter(needs_a_yes).collect();
    assert!(requests.len() <= 1, "one yes: {requests:?}");
    let words = |act: &RootAct| match act {
        RootAct::Action { thing, act, args } => {
            let names: Vec<&str> = match &args["packages"] {
                Value::Array(names) => names.iter().map(|name| name.as_str().unwrap()).collect(),
                _ => vec![args["name"].as_str().unwrap()],
            };
            format!("{thing} {act} {}", names.join(" "))
        }
        RootAct::Command { argv, .. } => argv.join(" "),
    };
    requests.iter().flat_map(acts_of).map(|act| words(&act)).collect()
}

fn wait_until_noted(dir: &Path, act: &RootAct) {
    let RootAct::Action { act, args, .. } = act else {
        return;
    };
    let Some(package) = args["packages"][0].as_str().filter(|_| act == "install") else {
        return;
    };
    let note = dir.join("home/.local/share/crowbaros/apps/.packages.json");
    let is_noted = || fs::read_to_string(&note).is_ok_and(|text| text.contains(&format!("\"{package}\"")));
    let began = Instant::now();
    while !is_noted() {
        assert!(began.elapsed() < Duration::from_secs(20), "{package} is not noted");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn turn_on(dir: &Path, service: &str) {
    let source = dir.join("system/etc/sv").join(service);
    fs::create_dir_all(&source).unwrap();
    symlink(source, dir.join("system/var/service").join(service)).unwrap();
}

fn carry_out(dir: &Path, act: &RootAct) -> Vec<String> {
    let (thing, act, args) = match act {
        RootAct::Action { thing, act, args } => (thing, act, args),
        RootAct::Command { argv, .. } => {
            if argv.iter().any(|word| word.starts_with("--operator=")) {
                fs::write(dir.join("system/operator"), "").unwrap();
            }
            return Vec::new();
        }
    };
    let packages = || {
        let names = args["packages"].as_array().unwrap().iter();
        names.map(|name| name.as_str().unwrap().to_string()).collect::<Vec<_>>()
    };
    let rows = dir.join("bin/installed");
    let database = |package: &str| dir.join(format!("system/var/db/xbps/.{package}-files.plist"));
    let mut said = Vec::new();
    match (thing.as_str(), act.as_str()) {
        ("software", "install") => {
            for package in packages() {
                let row = format!("ii {package}-1_1 A package\n");
                fs::write(&rows, fs::read_to_string(&rows).unwrap() + &row).unwrap();
                let files = fs::read_to_string(dir.join(format!("bin/files-{package}"))).unwrap_or_default();
                let system = dir.join("system").display().to_string();
                let file = |path: &str| {
                    let path = path.strip_prefix(&system).unwrap_or(path);
                    format!("<dict><key>file</key><string>{path}</string></dict>")
                };
                let files: String = files.lines().map(file).collect();
                let list = format!("<plist><dict><key>files</key><array>{files}</array></dict></plist>");
                fs::write(database(&package), list).unwrap();
                said.push(format!("{package}-1_1.x86_64.xbps: 1000B [avg rate: 1MB/s]\n"));
                said.push("[*] Collecting package files\n".to_string());
                said.push(format!("{package}-1_1: configuring ...\n"));
            }
        }
        ("software", "remove") => {
            for package in packages() {
                let kept = fs::read_to_string(&rows).unwrap();
                let its = format!("ii {package}-");
                let kept: String = (kept.split_inclusive('\n').filter(|row| !row.starts_with(&its))).collect();
                fs::write(&rows, kept).unwrap();
                fs::remove_file(database(&package)).unwrap();
            }
        }
        ("services", "enable") => {
            let service = args["name"].as_str().unwrap();
            if !dir.join("system/var/service").join(service).exists() {
                turn_on(dir, service);
            }
            let _ = fs::remove_file(dir.join("system/stopped"));
        }
        ("services", "disable") => {
            fs::remove_file(dir.join("system/var/service").join(args["name"].as_str().unwrap())).unwrap();
        }
        ("system-files", "remove") => {
            fs::remove_dir(dir.join("system/opt").join(args["name"].as_str().unwrap())).unwrap();
        }
        other => panic!("{other:?}"),
    }
    said
}

#[test]
fn an_install_adds_packages_by_voids_list_of_now_and_stops_before_the_ask_where_it_would_change_one_that_is_there() {
    let new = "needed-1_1 install x86_64 https://repo.example.org 4000 1000\n";
    let update = format!("mesa-2_1 update x86_64 https://repo.example.org 4000 1000\n{new}");
    let instead = format!("mesa-1_1 remove x86_64 https://repo.example.org 4000 1000\n{new}");
    let no_answer = "ERROR: failed to open repository: https://repo.example.org: I/O error";
    let update_first = "The system has to be updated first: this needs other versions of packages that are installed (mesa-2_1). Void's packages are updated together, never one alone.";
    let instead_of = "It would take the place of mesa, so it was stopped. Remove mesa first, then try again.";
    let unresolved = "ERROR: Transaction aborted due to unresolved shlibs.";
    let conflict = "CONFLICT: needed-1_1 with installed pkg mesa-1_1 (matched by mesa)";
    let update_first_with_its_words = "The system has to be updated first: this does not go with the packages that are installed. Void's packages are updated together, never one alone. If no update waits, try again later.\n/usr/bin/xbps-install (exit status: 8): ERROR: Transaction aborted due to unresolved shlibs.";
    let conflict_with_its_words = "It conflicts with mesa, so it was stopped. Remove mesa first, then try again.\n/usr/bin/xbps-install (exit status: 11): CONFLICT: ";
    let broken = "ERROR: needed-1_1: broken.";
    let and_missing = format!("{no_answer}\nERROR: Package 'needed' not found in repository pool.");
    let and_broken = format!("{no_answer}\n{broken}");
    let and_conflict = format!("{no_answer}\n{conflict}");
    let and_missing_dependency =
        format!("{no_answer}\nMISSING: lib>=0\nERROR: Transaction aborted due to unresolved dependencies.");
    let library = "lib-1_1 install x86_64 https://repo.example.org 4000 1000\n";
    let with_library = format!("{library}{new}");
    let stale_library = and_missing_dependency.replace("lib>=0", "lib>=2_1");
    let and_virtual_breakage = and_missing_dependency.replace(
        "ERROR: Transaction aborted",
        "user-1_1 broken, needs 'virt<2' virtual pkg\nERROR: Transaction aborted",
    );
    let and_unresolved = format!("{no_answer}\n{unresolved}");
    for (now, says, status, before, refusal) in [
        (new, "", 0, "", None),
        (&*update, "", 0, new, Some(update_first)),
        (&*instead, "", 0, new, Some(instead_of)),
        (new, no_answer, 0, &*update, None),
        (&*update, no_answer, 0, new, Some(update_first)),
        (new, &*and_broken, 0, &*update, Some(update_first)),
        (new, &*and_broken, 0, new, Some(broken)),
        ("", &*and_missing, 2, new, None),
        ("", &*and_missing_dependency, 19, &*with_library, None),
        (
            "",
            &*and_virtual_breakage,
            19,
            &*with_library,
            Some("The system has to be updated first"),
        ),
        (
            "",
            &*stale_library,
            19,
            &*with_library,
            Some("The system has to be updated first"),
        ),
        (
            "",
            &*and_missing_dependency,
            19,
            new,
            Some("The system has to be updated first"),
        ),
        (new, broken, 0, new, Some(broken)),
        ("", &*and_conflict, 11, new, Some("It conflicts with mesa")),
        ("", &*and_unresolved, 8, new, Some("The system has to be updated first")),
        ("", no_answer, 2, new, None),
        ("", no_answer, 2, &*update, Some(update_first)),
        ("", unresolved, 8, new, Some(update_first_with_its_words)),
        ("", conflict, 11, new, Some(conflict_with_its_words)),
    ] {
        let void = Void::new();
        void.app("first", "packages = [\"tree\"]");
        void.machine.install("later");
        void.machine.recipe("later", "\n[root]\npackages = [\"nspr\"]\n");
        void.machine.publish("later", "2.0");
        void.machine.recipe("needy", "\n[root]\npackages = [\"nss\"]\n");
        void.machine.publish("needy", "1.0");
        let says_now = format!("printf '%s' '{now}'; printf '%s' \"{says}\" >&2; exit {status}");
        void.machine.program(
            "xbps-install",
            &format!(
                "case \"$*\" in
  '-M -n -- '*) {says_now} ;;
  '-n -- lib>=0') printf '{library}' ;;
  '-n -- lib>=2_1') exit 2 ;;
  '-n -- '*) printf '{before}' ;;
  *) exit 9 ;;
esac"
            ),
        );
        let told = void.answers(Answer::Yes);
        let update = JobRequest::Update { name: "later".into() };
        let packages = JobRequest::InstallPackages {
            packages: vec!["jq".into()],
        };
        let mut asked_for = Vec::new();
        for (request, package) in [
            (install(&void.machine, "first"), "tree"),
            (install(&void.machine, "needy"), "nss"),
            (update, "nspr"),
            (packages, "jq"),
        ] {
            let ended = finish(&void.machine, start(&void.machine, &request));
            let error = ended.error.map_or_default(|error| error.message);
            match refusal {
                None => {
                    assert_eq!(ended.outcome, AppOutcome::Done, "{request:?} {error}");
                    asked_for.push(json!({"packages": [package], "sync": true}));
                }
                Some(refusal) => {
                    assert_eq!(ended.outcome, AppOutcome::Failed, "{request:?}");
                    assert!(error.contains(refusal), "{request:?} {error}");
                    let waits = refusal.starts_with("The system has to be updated first");
                    assert_eq!(ReadyUpdates::read(&void.machine.jobs()).is_behind(), waits, "{error}");
                    let log = fs::read_to_string(void.machine.jobs().folder().join("app.log")).unwrap_or_default();
                    assert!(!log.contains("Downloading"), "{log}");
                }
            }
        }
        let ran = void.machine.run(&["software", "install", "bat"]);
        assert_eq!(ran.status.success(), refusal.is_none(), "{now} {says}");
        match refusal {
            None => asked_for.push(json!({"packages": ["bat"], "sync": true})),
            Some(refusal) => {
                let error = String::from_utf8_lossy(&ran.stderr);
                assert!(error.contains(refusal), "{error}");
            }
        }
        let args = |act: RootAct| match act {
            RootAct::Action { args, .. } => args,
            command @ RootAct::Command { .. } => panic!("{command:?}"),
        };
        let asked: Vec<Value> = told
            .try_iter()
            .filter(|request| !lists_snapshots(request))
            .flat_map(|request| acts_of(&request))
            .map(args)
            .collect();
        assert_eq!(asked, asked_for, "{now} {says}");
    }
}

#[test]
fn an_update_of_several_apps_reports_a_stale_system_even_when_every_app_failed() {
    let void = Void::new();
    for name in ["later", "last"] {
        void.machine.install(name);
        void.machine.recipe(name, "\n[root]\npackages = [\"nspr\"]\n");
        void.machine.publish(name, "2.0");
    }
    void.machine.program(
        "xbps-install",
        "echo 'ERROR: Transaction aborted due to unresolved shlibs.' >&2; exit 8",
    );
    let _told = void.answers(Answer::Yes);
    let jobs = void.machine.jobs();
    assert!(!ReadyUpdates::read(&jobs).is_behind());
    let ran = void.machine.run(&["vendor-apps", "update"]);
    assert!(!ran.status.success());
    assert!(ReadyUpdates::read(&jobs).is_behind());
}

#[test]
fn an_install_at_a_terminal_that_needs_an_update_invalidates_the_last_look_at_void() {
    for args in [["software", "install", "bat"], ["vendor-apps", "install", "first"]] {
        for (why, behind) in [
            ("ERROR: Transaction aborted due to unresolved dependencies.", true),
            (
                "CONFLICT: bat-1_1 with installed pkg other-2_1 (matched by other>=0)",
                false,
            ),
        ] {
            let void = Void::new();
            void.app("first", "packages = [\"bat\"]");
            void.machine
                .program("xbps-install", &format!("echo '{why}' >&2; exit 8"));
            let _told = void.answers(Answer::Yes);
            let jobs = void.machine.jobs();
            assert!(!ReadyUpdates::read(&jobs).is_behind());
            let ran = void.machine.run(&args);
            assert!(!ran.status.success());
            let error = String::from_utf8_lossy(&ran.stderr);
            assert!(error.contains(why), "{error}");
            assert_eq!(ReadyUpdates::read(&jobs).is_behind(), behind, "{args:?} {error}");
        }
    }
}

#[test]
fn an_install_that_an_older_system_stops_is_told_to_restart_first_while_the_system_waits_to_go_back() {
    let void = Void::new();
    void.app("first", "packages = [\"tree\"]");
    void.machine.install("later");
    void.machine.recipe("later", "\n[root]\npackages = [\"nspr\"]\n");
    void.machine.publish("later", "2.0");
    void.machine.recipe("needy", "\n[root]\npackages = [\"nss\"]\n");
    void.machine.publish("needy", "1.0");
    let behind = "printf 'mesa-2_1 update x86_64 https://repo.example.org 4000 1000\\n'";
    let unresolved = "echo 'ERROR: Transaction aborted due to unresolved shlibs.' >&2; exit 8";
    let update = JobRequest::Update { name: "later".into() };
    let packages = JobRequest::InstallPackages {
        packages: vec!["jq".into()],
    };
    let requests = [
        install(&void.machine, "first"),
        install(&void.machine, "needy"),
        update,
        packages,
    ];
    let told = void.answers(Answer::Yes);
    for (says, reason) in [
        (behind, "The system has to be updated first"),
        (unresolved, "due to unresolved shlibs"),
    ] {
        void.machine.program("xbps-install", says);
        for goes_back in [true, false] {
            for request in &requests {
                if goes_back {
                    void.machine.goes_back_to("before-work");
                }
                let ended = finish(&void.machine, start(&void.machine, request));
                assert_eq!(ended.outcome, AppOutcome::Failed, "{request:?}");
                let error = ended.error.unwrap().message;
                let expected = if goes_back { RESTORE_WAITS } else { reason };
                assert!(error.contains(expected), "{request:?} {goes_back}: {error}");
                assert_eq!(error.contains(RESTORE_WAITS), goes_back, "{request:?}: {error}");
            }
        }
    }
    void.machine.program("xbps-install", behind);
    void.machine.goes_back_to("before-work");
    let refused = void.refused(&["software", "install", "jq"]);
    assert!(refused.contains(RESTORE_WAITS), "{refused}");
    assert_eq!(asked(&told), [""; 0]);
}

#[test]
fn one_yes_installs_tailscale_turns_its_service_on_and_leads_to_the_sign_in_and_one_takes_it_all_away() {
    let void = Void::new();
    void.tailscale();
    let shown = void.show("tailscale");
    assert_eq!((&shown["kind"], &shown["origin"]), (&json!("void"), &json!("Void")));
    assert_eq!(
        (&shown["installed"], &shown["needs_root"]),
        (&json!(false), &json!(true))
    );
    assert_eq!(shown["missing_packages"], json!(["tailscale"]));
    let nothing = json!([]);
    assert_eq!(
        shown["setup"],
        json!({"unfinished": false, "services": ["tailscaled"], "services_off": [], "turns_off": [], "needed_by": [], "stays": STAYS})
    );
    let set = json!([{"argv": ["/usr/bin/tailscale", "set", "--operator=alex"], "cwd": "/"}]);
    assert_eq!((&shown["root_install"], &shown["root_remove"]), (&set, &nothing));
    assert_eq!(shown["next"]["label"], "Sign in");
    let too_soon = void.refused(&["vendor-apps", "next", "tailscale", "--begin"]);
    assert!(too_soon.contains("Tailscale is not installed"), "{too_soon}");

    let told = void.answers(Answer::Yes);
    let installed = void.json(&["vendor-apps", "install", "tailscale"]);
    assert_eq!(
        asked(&told),
        [
            "software install tailscale",
            "services enable tailscaled",
            "/usr/bin/tailscale set --operator=alex"
        ]
    );
    assert_eq!(
        (&installed["version"], &installed["root_acts_ran"]),
        (&json!("1_1"), &json!(3))
    );
    assert_eq!(
        (&installed["installed_path"], &installed["next"]),
        (&Value::Null, &shown["next"])
    );
    let listed = void.listed("tailscale");
    assert_eq!(
        (&listed["installed"], &listed["version"]),
        (&json!(true), &json!("1_1"))
    );
    assert_eq!(listed.get("setup_unfinished"), None);
    let shown = void.show("tailscale");
    assert_eq!(
        (&shown["removes_packages"], &shown["setup"]["turns_off"]),
        (&json!(["tailscale"]), &json!(["tailscaled"]))
    );

    let again = void.json(&["vendor-apps", "install", "tailscale"]);
    assert_eq!((again["root_acts_ran"].as_u64(), asked(&told).len()), (Some(0), 0));

    assert_eq!(
        void.next(&[]),
        json!({"name": "tailscale", "done": false, "link": null})
    );
    assert!(!void.system("up").exists(), "it is only begun when that is asked for");
    assert_eq!(
        void.next(&["--begin"]),
        json!({"name": "tailscale", "done": false, "link": LINK})
    );
    let up = fs::read_to_string(void.system("up")).unwrap();
    assert!(
        !Path::new("/proc").join(up.trim()).exists(),
        "the program is ended once it said where"
    );
    fs::write(void.system("state"), "Running").unwrap();
    assert_eq!(
        void.next(&["--begin"]),
        json!({"name": "tailscale", "done": true, "link": null})
    );

    assert_eq!(
        void.json(&["vendor-apps", "install", "tailscale"]).get("next"),
        None,
        "no step is left"
    );

    let removed = void.json(&["vendor-apps", "remove", "tailscale"]);
    assert_eq!(
        asked(&told),
        ["services disable tailscaled", "software remove tailscale"]
    );
    assert_eq!(
        (&removed["removed_packages"], &removed["turned_off"]),
        (&json!(["tailscale"]), &json!(["tailscaled"]))
    );
    assert!(!void.is_on("tailscaled"));
    assert_eq!(void.listed("tailscale")["installed"], false);
    assert_eq!(
        (void.noted(".set-up.json"), void.noted(".packages.json")),
        (Value::Null, Value::Null)
    );
}

#[test]
fn each_void_app_of_the_catalog_goes_in_with_one_yes_that_runs_no_command_and_leaves_with_one() {
    let void = Void::new();
    for (name, recipe) in FROM_VOID {
        void.recipe(name, recipe);
    }
    void.package_files("moby", &["/etc/sv/docker/run", "/usr/bin/dockerd"]);
    let told = void.answers(Answer::YesOnceNoted);
    let as_set = |names: &Value| -> BTreeSet<String> { serde_json::from_value(names.clone()).unwrap() };
    for (name, _) in FROM_VOID {
        let listed = void.listed(name);
        let packages: Vec<String> = serde_json::from_value(listed["packages"].clone()).unwrap();
        let is_docker = name == "docker";
        void.json(&["vendor-apps", "install", name]);
        let mut acts = vec![format!("software install {}", packages.join(" "))];
        acts.extend(is_docker.then(|| "services enable docker".to_string()));
        assert_eq!(asked(&told), acts);
        assert_eq!(void.listed(name).get("setup_unfinished"), None, "{name}");
        assert_eq!(void.show(name)["removes_packages_error"], Value::Null, "{name}");
    }
    for (name, _) in FROM_VOID {
        let packages = as_set(&void.listed(name)["packages"]);
        let removed = void.json(&["vendor-apps", "remove", name]);
        assert_eq!(as_set(&removed["removed_packages"]), packages);
        assert_eq!(asked(&told).len(), 1 + usize::from(name == "docker"), "{name}");
        assert_eq!(void.listed(name)["installed"], false);
    }
    assert!(!void.is_on("docker"));
}

#[test]
fn what_the_person_made_in_a_void_app_stays_when_what_it_keeps_goes_to_the_trash_and_is_named_before_and_after() {
    const OFFICE: &str = ".config/libreoffice/4/user";
    let made_and_its_own = [
        (
            "blender",
            &[
                ".config/blender/5.0/config/startup.blend",
                ".config/blender/5.0/scripts/addons/model.py",
            ][..],
            &[".cache/blender/asset-library-indices/index.json"][..],
            &[".config/blender".to_string()][..],
        ),
        (
            "gimp",
            &[
                ".config/GIMP/3.2/backups/backup-20261225.xcf",
                ".config/GIMP/3.2/brushes/leaf.gbr",
                ".config/GIMP/3.2/scripts/frame.scm",
            ][..],
            &[
                ".config/GIMP/3.2/gimprc",
                ".config/GIMP/3.2/tool-options/gimp-crop-tool",
                ".cache/gimp/3.2/swap",
            ][..],
            &["backups", "brushes", "scripts"].map(|folder| format!(".config/GIMP/3.2/{folder}"))[..],
        ),
        (
            "kdenlive",
            &[".local/share/kdenlive/library/intro.mlt"],
            &[".config/kdenliverc", ".local/share/kdenlive/layouts/mine.json"],
            &[".local/share/kdenlive/library".to_string()],
        ),
        (
            "libreoffice",
            &[
                ".config/libreoffice/4/user/backup/report.odt_0.odt",
                ".config/libreoffice/4/user/basic/Standard/script.xlb",
                ".config/libreoffice/4/user/registrymodifications.xcu",
                ".config/libreoffice/4/user/template/letter.ott",
                ".config/libreoffice/4/user/wordbook/standard.dic",
            ],
            &[],
            &[OFFICE.to_string()],
        ),
    ];
    let void = Void::new();
    let _told = void.answers(Answer::Yes);
    let home = void.machine.dir.0.join("home");
    for (name, made, its_own, folders) in made_and_its_own {
        let recipe = FROM_VOID.iter().find(|(app, _)| *app == name).unwrap().1;
        void.recipe(name, recipe);
        void.json(&["vendor-apps", "install", name]);
        assert_eq!(void.show(name)["work"], json!([]), "{name}: nothing is there yet");
        for file in made.iter().chain(its_own) {
            fs::create_dir_all(home.join(file).parent().unwrap()).unwrap();
            fs::write(home.join(file), file).unwrap();
        }
        assert_eq!(void.show(name)["work"], json!(folders), "{name}");
        let removed = void.json(&["vendor-apps", "remove", name, "--trash"]);
        assert_eq!(removed["work"], json!(folders), "{name}");
        for file in made {
            assert_eq!(fs::read_to_string(home.join(file)).ok().as_deref(), Some(*file));
        }
        for file in its_own {
            assert!(!home.join(file).exists(), "{file} is the app's own");
        }
    }
}

#[test]
fn packages_of_an_app_that_were_there_before_go_with_it_when_they_need_it_and_stay_when_they_do_not() {
    let void = Void::new();
    void.app(
        "office",
        "packages = [\"common\", \"writer\", \"calc\", \"fonts\"]\nentry = \"office.desktop\"\n",
    );
    let needs = |package: &str, by: &str| fs::write(void.machine.dir.0.join(format!("bin/needs-{package}")), by);
    for package in ["common", "writer", "fonts", "suite", "dictionary"] {
        void.has(package);
    }
    needs("common", "writer-1_1\n").unwrap();
    needs("writer", "dictionary-1_1\nsuite-1_1\n").unwrap();
    let told = void.answers(Answer::Yes);
    let shown = void.show("office");
    assert_eq!(shown["setup"]["needed_by"], json!(["dictionary", "suite"]));
    assert_eq!(shown["removes_packages"], json!([]));
    let said = void.refused(&["vendor-apps", "remove", "office"]);
    let why = "Office can't be removed: dictionary, suite need it.";
    assert!(said.contains(why), "{said}");
    assert_eq!(asked(&told), [""; 0]);

    needs("writer", "").unwrap();
    void.app("letters", "packages = [\"letters\", \"writer\"]\n");
    void.has("letters");
    assert_eq!(void.show("office")["setup"]["needed_by"], json!(["Letters"]));
    void.json(&["vendor-apps", "remove", "letters"]);
    asked(&told);

    let shown = void.show("office");
    assert_eq!(shown["setup"]["needed_by"], json!([]));
    assert_eq!(shown["removes_packages"], json!(["common", "writer"]));
    void.json(&["vendor-apps", "install", "office"]);
    assert_eq!(asked(&told), ["software install calc"]);
    needs("common", "calc-1_1\nwriter-1_1\n").unwrap();
    let removed = void.json(&["vendor-apps", "remove", "office"]);
    assert_eq!(removed["removed_packages"], json!(["calc", "common", "writer"]));
    assert_eq!(asked(&told), ["software remove calc common writer"]);
    assert_eq!(void.listed("office")["installed"], false);
}

#[test]
fn a_package_and_a_service_that_were_there_before_stay_and_the_app_s_own_go() {
    let void = Void::new();
    void.app(
        "engine",
        "packages = [\"engine\", \"client\"]\nservices = [\"engined\", \"shared\"]\n",
    );
    void.has("client");
    void.turns_on("shared");
    let told = void.answers(Answer::Yes);
    void.json(&["vendor-apps", "install", "engine"]);
    assert_eq!(asked(&told), ["software install engine", "services enable engined"]);
    void.json(&["vendor-apps", "remove", "engine"]);
    assert_eq!(asked(&told), ["services disable engined", "software remove engine"]);
    assert!(void.is_on("shared"));
}

#[test]
fn a_service_another_app_needs_too_stays_on_until_the_last_of_them_goes() {
    let void = Void::new();
    for app in ["one", "two"] {
        void.app(app, &format!("packages = [\"{app}\"]\nservices = [\"shared\"]\n"));
    }
    let told = void.answers(Answer::Yes);
    void.json(&["vendor-apps", "install", "one"]);
    assert_eq!(asked(&told), ["software install one", "services enable shared"]);
    void.json(&["vendor-apps", "install", "two"]);
    assert_eq!(asked(&told), ["software install two"]);
    void.json(&["vendor-apps", "remove", "one"]);
    assert_eq!(asked(&told), ["software remove one"]);
    assert!(void.is_on("shared"));
    assert_eq!(void.show("two")["setup"]["turns_off"], json!(["shared"]));
    void.json(&["vendor-apps", "remove", "two"]);
    assert_eq!(asked(&told), ["services disable shared", "software remove two"]);
    assert_eq!(void.noted(".set-up.json"), Value::Null);
}

#[test]
fn what_another_app_needs_stays_whatever_the_person_s_own_recipe_of_that_name_says() {
    let void = Void::new();
    for app in ["one", "two"] {
        void.app(
            app,
            &format!("packages = [\"{app}\", \"lib\"]\nservices = [\"shared\"]\n"),
        );
    }
    let told = void.answers(Answer::Yes);
    for app in ["one", "two"] {
        void.json(&["vendor-apps", "install", app]);
        asked(&told);
    }
    let removal = || {
        let shown = void.show("one");
        assert_eq!(shown["removes_packages_error"], Value::Null);
        (shown["removes_packages"].clone(), shown["setup"]["turns_off"].clone())
    };
    let its_own = (json!(["one"]), json!([]));
    assert_eq!(removal(), its_own);
    void.machine.own_recipe("two", "");
    assert_eq!(removal(), its_own);
    let own = void.machine.dir.0.join("home/.config/crowbaros/recipes/two.toml");
    fs::write(own, "broken = ").unwrap();
    assert_eq!(removal(), its_own);

    void.recipe("three", "[web]\nbroken = ");
    assert_eq!(removal(), its_own, "no Void app");
    void.recipe("two", "[void]\nbroken = ");
    let shown = void.show("one");
    let why = shown["removes_packages_error"].as_str().unwrap();
    assert!(why.contains("two.toml"), "{why}");
    let said = void.refused(&["vendor-apps", "remove", "one"]);
    assert!(said.contains("two.toml"), "{said}");
    assert_eq!(asked(&told), [""; 0]);
}

#[test]
fn a_void_app_whose_recipe_is_now_for_another_kind_is_shown_and_removed_as_the_void_app_it_is() {
    const SITE: &str = "description = \"A site\"\n[web]\naddress = \"https://tailscale.example.org/\"\n";
    for (own, why, now) in [
        (
            None,
            "It is installed as a Void app, but its recipe is for a download now.",
            Some("download"),
        ),
        (
            Some(SITE),
            "It is installed as a Void app, but its recipe is for a website now.",
            Some("web"),
        ),
        (Some("broken = "), "is refused", None),
    ] {
        let void = Void::new();
        void.tailscale();
        let told = void.answers(Answer::Yes);
        void.json(&["vendor-apps", "install", "tailscale"]);
        asked(&told);
        void.machine.own_recipe("tailscale", "");
        let path = void.machine.dir.0.join("home/.config/crowbaros/recipes/tailscale.toml");
        if let Some(own) = own {
            fs::write(&path, own).unwrap();
        }

        let shown = void.show("tailscale");
        for told in [&void.listed("tailscale"), &shown] {
            assert_eq!(
                [&told["kind"], &told["source"], &told["title"], &told["version"]],
                [&json!("void"), &json!("refused"), &json!("Tailscale"), &json!("1_1")]
            );
            assert_eq!(told["recipe_path"], path.to_str().unwrap());
        }
        let refused = shown["recipe_error"].as_str().unwrap();
        assert!(refused.contains(why), "{refused}");
        assert_eq!(
            (&shown["installed_path"], &shown["origin"]),
            (&Value::Null, &json!("Void"))
        );
        assert_eq!(
            (&shown["removes_packages"], &shown["setup"]["turns_off"]),
            (&json!(["tailscale"]), &json!(["tailscaled"]))
        );
        assert_eq!(shown["trash_error"], Value::Null);
        assert_eq!(
            (&shown["next"]["label"], &void.next(&[])["done"]),
            (&json!("Sign in"), &json!(false))
        );
        void.refused(&["vendor-apps", "install", "tailscale"]);
        let with_system = void.json(&["vendor-apps", "update", "tailscale"]);
        assert_eq!(with_system["results"][0]["status"], "with_system");
        assert_eq!(asked(&told), [""; 0]);

        void.app("mesh", "packages = [\"mesh\", \"tailscale\"]\n");
        void.has("mesh");
        let needed = void.refused(&["vendor-apps", "remove", "tailscale"]);
        assert!(needed.contains("Tailscale can't be removed"), "{needed}");
        let removal = JobRequest::Remove {
            name: "tailscale".into(),
            trash: false,
        };
        assert!(start(&void.machine, &removal).wait().is_ok());
        assert_eq!(job(&void.machine).0.title, "Tailscale");
        void.json(&["vendor-apps", "remove", "mesh"]);
        asked(&told);

        let removed = void.json(&["vendor-apps", "remove", "tailscale"]);
        assert_eq!(
            asked(&told),
            ["services disable tailscaled", "software remove tailscale"]
        );
        assert_eq!(
            (&removed["stays"], &removed["removed_recipe"]),
            (&json!(STAYS), &Value::Null)
        );
        assert!(path.is_file());
        if let Some(now) = now {
            let listed = void.listed("tailscale");
            assert_eq!([&listed["kind"], &listed["installed"]], [&json!(now), &json!(false)]);
        }
    }
}

#[test]
fn the_person_s_own_recipe_in_the_place_of_an_installed_void_app_s_can_be_discarded() {
    let void = Void::new();
    void.tailscale();
    let _told = void.answers(Answer::Yes);
    void.json(&["vendor-apps", "install", "tailscale"]);
    void.machine.own_recipe("tailscale", "");
    void.json(&["vendor-apps", "discard", "tailscale"]);
    let shown = void.show("tailscale");
    assert_eq!(
        [&shown["source"], &shown["installed"]],
        [&json!("shipped"), &json!(true)]
    );
}

#[test]
fn a_download_whose_recipe_is_now_for_a_void_app_is_shown_and_removed_as_the_download_it_is() {
    let void = Void::new();
    void.recipe("tailscale", TAILSCALE);
    let app = void.machine.dir.0.join("home/.local/share/crowbaros/apps/tailscale");
    fs::create_dir_all(&app).unwrap();
    let record = json!({
        "recipe": "/gone/tailscale.toml",
        "origin": "github:example/tailscale",
        "removal": { "keeps": [".config/tailscale"] },
    });
    fs::write(app.join(".crowbar-install.json"), record.to_string()).unwrap();
    let kept = void.machine.dir.0.join("home/.config/tailscale");
    fs::create_dir_all(&kept).unwrap();
    fs::write(kept.join("data"), "kept").unwrap();

    let told = void.answers(Answer::Yes);
    for has_package in [false, true] {
        if has_package {
            void.has("tailscale");
        }
        let shown = void.show("tailscale");
        for told in [&void.listed("tailscale"), &shown] {
            assert_eq!(
                [&told["kind"], &told["source"]],
                [&json!("download"), &json!("refused")]
            );
            assert_eq!(told["origin"], "github:example/tailscale");
        }
        let why = shown["recipe_error"].as_str().unwrap();
        assert!(
            why.contains("installed as a download, but its recipe is for a Void app now"),
            "{why}"
        );
        assert_eq!((&shown["setup"], &shown["next"]), (&Value::Null, &Value::Null));
        assert_eq!(shown["keeps"], json!([{ "path": ".config/tailscale", "bytes": 4 }]));
        let said = void.refused(&["vendor-apps", "install", "tailscale"]);
        assert!(said.contains("Remove it before you install that"), "{said}");
    }
    let gone = void.json(&["vendor-apps", "remove", "tailscale", "--trash"]);
    assert_eq!(gone["trashed"], json!([kept]));
    assert!(!app.exists());
    assert_eq!(asked(&told), [""; 0]);
    let listed = void.listed("tailscale");
    assert_eq!([&listed["kind"], &listed["installed"]], [&json!("void"), &json!(true)]);
}

fn installed_at_home(void: &Void, folder: &str, record: &Value) -> PathBuf {
    let app = void.machine.dir.0.join("home/.local/share/crowbaros/apps").join(folder);
    fs::create_dir_all(&app).unwrap();
    fs::write(app.join(".crowbar-install.json"), record.to_string()).unwrap();
    app
}

fn a_download() -> Value {
    json!({ "recipe": "/gone/app.toml", "origin": "github:example/app" })
}

#[test]
fn what_an_app_uses_is_told_by_what_is_installed_and_not_by_a_recipe_of_another_kind() {
    let void = Void::new();
    void.app("one", "packages = [\"one\"]\nservices = [\"shared\"]\n");
    void.app("two", "packages = [\"two\", \"one\"]\nservices = [\"shared\"]\n");
    let _told = void.answers(Answer::Yes);
    void.json(&["vendor-apps", "install", "one"]);
    installed_at_home(&void, "two", &a_download());
    for has_its_package in [false, true] {
        if has_its_package {
            void.has("two");
        }
        let shown = void.show("one");
        assert_eq!(
            (&shown["removes_packages"], &shown["setup"]["turns_off"]),
            (&json!(["one"]), &json!(["shared"])),
            "two is a download: {has_its_package}"
        );
    }
}

#[test]
fn no_app_is_installed_over_one_of_another_kind_and_nothing_is_read_to_find_that_out() {
    const NOWHERE: &str = "http://127.0.0.1:9";
    let download = format!(
        "description = \"An app\"\nformat = \"tarball\"\nupdates_itself = false\nversion = [\"app\", \"--version\"]\n\n\
         [origin]\ngithub = \"example/app\"\napi = \"{NOWHERE}\"\n\n[assets]\nx86_64 = \"a\"\naarch64 = \"a\"\n\n\
         [checksum]\nsource = \"github-digest\"\n\n[links]\napp = \"bin/app\"\n"
    );
    let kinds = [
        ("a download", download.as_str()),
        ("a Void app", "description = \"An app\"\n[void]\npackages = [\"app\"]\n"),
        (
            "a website",
            "description = \"An app\"\n[web]\naddress = \"https://127.0.0.1:9/\"\n",
        ),
    ];
    let mut website = a_download();
    website["web"] = json!("https://127.0.0.1:9/");
    for (there, _) in kinds {
        for (now, recipe) in kinds.into_iter().filter(|(now, _)| *now != there) {
            let void = Void::new();
            let told = void.answers(Answer::Yes);
            match there {
                "a download" => drop(installed_at_home(&void, "app", &a_download())),
                "a website" => drop(installed_at_home(&void, "app", &website)),
                _ => {
                    void.app("app", "packages = [\"app\"]\n");
                    void.has("app");
                }
            }
            if there == "a Void app" {
                void.machine.own_recipe("app", "");
                let own = void.machine.dir.0.join("home/.config/crowbaros/recipes/app.toml");
                fs::write(own, recipe).unwrap();
            } else {
                void.recipe("app", recipe);
            }
            let said = void.refused(&["vendor-apps", "install", "app"]);
            let why = format!(
                "It is installed as {there}, but its recipe is for {now} now. Remove it before you install that."
            );
            assert!(said.contains(&why), "{there} to {now}: {said}");
            assert!(!said.contains("127.0.0.1"), "{said}");
            assert_eq!(asked(&told), [""; 0]);
        }
    }
}

fn wait_until_it_waits_for_the_lock(install: &mut Child) {
    let its = install.id().to_string();
    let until = Instant::now() + Duration::from_secs(20);
    let waits = || {
        let locks = fs::read_to_string("/proc/locks").unwrap();
        locks
            .lines()
            .any(|lock| lock.contains("->") && lock.split_whitespace().any(|word| word == its))
    };
    while !waits() {
        let ended = install.try_wait().unwrap();
        assert!(ended.is_none() && Instant::now() < until, "{ended:?}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn an_app_of_another_kind_that_arrives_while_an_install_waits_its_turn_is_not_installed_over() {
    const VOID: &str = "packages = [\"app\"]\n";
    const WEB: &str = "description = \"An app\"\n[web]\naddress = \"https://127.0.0.1:9/\"\n";
    for (there, now) in [
        ("a Void app", "a download"),
        ("a Void app", "a website"),
        ("a download", "a Void app"),
    ] {
        let void = Void::new();
        let told = void.answers(Answer::Yes);
        void.app("app", VOID);
        if now != "a Void app" {
            void.machine.own_recipe("app", "");
            void.machine.publish("app", "1.0");
        }
        if now == "a website" {
            let own = void.machine.dir.0.join("home/.config/crowbaros/recipes/app.toml");
            fs::write(own, WEB).unwrap();
        }
        let apps = void.machine.dir.0.join("home/.local/share/crowbaros/apps");
        fs::create_dir_all(&apps).unwrap();
        let lock = fs::File::create(apps.join(".lock")).unwrap();
        lock.lock().unwrap();
        let mut install = void
            .machine
            .command(&["vendor-apps", "install", "app"])
            .spawn()
            .unwrap();
        wait_until_it_waits_for_the_lock(&mut install);
        if there == "a download" {
            installed_at_home(&void, "app", &a_download());
        } else {
            void.has("app");
        }
        drop(lock);
        let out = install.wait_with_output().unwrap();
        let said = String::from_utf8(out.stderr).unwrap();
        let why = format!("It is installed as {there}, but its recipe is for {now} now.");
        assert!(!out.status.success() && said.contains(&why), "{there} to {now}: {said}");
        assert_eq!(apps.join("app").exists(), there == "a download");
        assert_eq!(asked(&told), [""; 0]);
    }
}

#[test]
fn a_download_is_not_put_over_a_void_app_that_arrives_while_it_is_fetched_and_the_yes_is_given() {
    let void = Void::new();
    void.app("app", "packages = [\"app\"]\n");
    void.machine.own_recipe("app", "\n[root]\npackages = [\"client\"]\n");
    void.machine.publish("app", "1.0");
    let dir = void.machine.dir.0.clone();
    let _told = void.machine.root_helper_told(move |request, framed| {
        says(framed, &[RootReply::Running]);
        for act in acts_of(request) {
            carry_out(&dir, &act);
        }
        carry_out(&dir, &RootAct::software_install(&["app".into()], None));
        says(framed, &[RootReply::Ok { result: json!({}) }]);
    });
    let said = void.refused(&["vendor-apps", "install", "app"]);
    let why = "It is installed as a Void app, but its recipe is for a download now.";
    assert!(said.contains(why), "{said}");
    let home = void.machine.dir.0.join("home/.local");
    assert!(!home.join("share/crowbaros/apps/app").exists() && !home.join("bin/app").exists());
}

#[test]
fn a_removal_takes_the_app_that_a_stopped_install_left_to_be_put_back_and_not_the_package_of_its_name() {
    let void = Void::new();
    void.recipe("tailscale", TAILSCALE);
    void.has("tailscale");
    let set_aside = installed_at_home(&void, ".backup-tailscale", &a_download());
    let told = void.answers(Answer::Yes);
    let removed = void.json(&["vendor-apps", "remove", "tailscale"]);
    assert_eq!(asked(&told), [""; 0], "the package is not what is removed");
    assert_eq!(removed["removed_packages"], json!([]));
    assert!(removed["removed_path"].as_str().unwrap().ends_with("apps/tailscale"));
    assert!(!set_aside.exists());
    assert_eq!(void.listed("tailscale")["installed"], true);
}

#[test]
fn files_of_root_s_and_a_void_app_of_the_same_name_are_each_removed_as_what_they_are() {
    let void = Void::new();
    void.tailscale();
    void.has("tailscale");
    void.turns_on("tailscaled");
    let of_root = void.system("opt/tailscale");
    let app = void.machine.dir.0.join("home/.local/share/crowbaros/apps/tailscale");
    fs::create_dir_all(&app).unwrap();
    let record = json!({ "recipe": "/gone/tailscale.toml", "origin": "a vendor", "system": of_root });
    fs::write(app.join(".crowbar-install.json"), record.to_string()).unwrap();
    let told = void.answers(Answer::Yes);
    let is_told_as = |kind: &str, installed: bool| {
        let shown = void.show("tailscale");
        for told in [&void.listed("tailscale"), &shown] {
            assert_eq!([&told["kind"], &told["installed"]], [&json!(kind), &json!(installed)]);
        }
        assert_eq!(shown["system"].is_null(), kind == "void");
        assert_eq!(shown["setup"].is_null(), kind == "download");
    };
    let remove = || void.json(&["vendor-apps", "remove", "tailscale"]);

    is_told_as("download", false);
    fs::create_dir_all(&of_root).unwrap();
    is_told_as("download", true);
    let said = void.refused(&["vendor-apps", "install", "tailscale"]);
    assert!(said.contains("Remove it before you install that"), "{said}");
    remove();
    assert_eq!(asked(&told), ["system-files remove tailscale"]);
    assert!(!app.exists() && void.is_on("tailscaled"));

    fs::create_dir_all(&of_root).unwrap();
    is_told_as("void", true);
    remove();
    assert_eq!(
        asked(&told),
        ["services disable tailscaled", "software remove tailscale"]
    );
    assert!(of_root.exists());
    remove();
    assert_eq!(asked(&told), ["system-files remove tailscale"]);
    assert!(!of_root.exists());
}

#[test]
fn a_setup_that_no_longer_holds_is_unfinished_once_the_next_step_is_refused_and_an_install_repeats_it() {
    let void = Void::new();
    void.tailscale();
    let told = void.answers(Answer::Yes);
    void.json(&["vendor-apps", "install", "tailscale"]);
    asked(&told);
    void.reported("tailscaled", "(pid 812) 3600s");
    fs::remove_file(void.system("operator")).unwrap();
    assert_eq!(void.next(&[])["done"], false);
    assert_eq!(void.show("tailscale")["setup"]["unfinished"], false);
    let refused = void.refused(&["vendor-apps", "next", "tailscale", "--begin"]);
    for said in [
        "Install it again to repeat its setup",
        "Access denied",
        "sudo tailscale up",
    ] {
        assert!(refused.contains(said), "{refused}");
    }
    assert_eq!(void.show("tailscale")["setup"]["unfinished"], true);
    fs::write(void.system("state"), "Running").unwrap();
    assert_eq!(void.next(&[])["done"], true);
    assert_eq!(
        void.show("tailscale")["setup"]["unfinished"],
        false,
        "someone signed in another way"
    );
    fs::remove_file(void.system("state")).unwrap();
    void.refused(&["vendor-apps", "next", "tailscale", "--begin"]);
    void.set_up_a_while_ago();
    let again = void.json(&["vendor-apps", "install", "tailscale"]);
    assert_eq!(asked(&told), ["/usr/bin/tailscale set --operator=alex"]);
    assert_eq!(again["next"]["label"], "Sign in");
    assert_eq!(void.show("tailscale")["setup"]["unfinished"], false);
    assert_eq!(void.next(&["--begin"])["link"], LINK);
}

#[test]
fn a_service_that_is_on_and_stopped_is_left_to_start_and_its_app_did_not_turn_it_on() {
    let void = Void::new();
    void.tailscale();
    let told = void.answers(Answer::Yes);
    void.json(&["vendor-apps", "install", "tailscale"]);
    asked(&told);
    let setup = || {
        let setup = void.show("tailscale")["setup"].clone();
        (setup["unfinished"].clone(), setup["services_off"].clone())
    };
    let is_finished = (json!(false), json!([]));
    fs::write(void.system("stopped"), "").unwrap();
    void.reported("tailscaled", "5s, normally up");
    assert_eq!(setup(), is_finished, "the report is from before the install ended");
    void.set_up_a_while_ago();
    assert_eq!(setup(), (json!(true), json!(["tailscaled"])));
    let first = void.refused(&["vendor-apps", "next", "tailscale", "--begin"]);
    assert!(first.contains("Tailscale's setup is unfinished"), "{first}");
    void.json(&["vendor-apps", "install", "tailscale"]);
    assert_eq!(asked(&told), ["services enable tailscaled"]);
    assert_eq!(setup(), is_finished);

    void.app("engine", "packages = [\"engine\"]\nservices = [\"theirs\"]\n");
    void.turns_on("theirs");
    void.reported("theirs", "5s, normally up");
    void.set_up_a_while_ago();
    void.json(&["vendor-apps", "install", "engine"]);
    assert_eq!(asked(&told), ["software install engine", "services enable theirs"]);
    assert_eq!(void.show("engine")["setup"]["turns_off"], json!([]));
}

#[test]
fn a_service_that_is_on_and_did_not_start_is_started_by_the_next_install() {
    let void = Void::new();
    void.app("engine", "packages = [\"engine\"]\nservices = [\"engined\"]\n");
    void.turns_on("engined");
    void.reported("engined", "5s, normally up");
    let _told = void.answers(Answer::FailsAt(1));
    void.refused(&["vendor-apps", "install", "engine"]);
    assert!(void.is_on("engined"));
    assert_eq!(void.show("engine")["setup"]["unfinished"], true);
    let told = void.answers(Answer::Yes);
    void.json(&["vendor-apps", "install", "engine"]);
    assert_eq!(asked(&told), ["services enable engined"]);
    assert_eq!(void.noted(".set-up.json"), Value::Null);
    assert_eq!(void.show("engine")["setup"]["unfinished"], false);
    void.set_up_a_while_ago();
    assert_eq!(void.show("engine")["setup"]["unfinished"], true, "it stopped since");
}

#[test]
fn a_sign_in_that_is_done_is_not_asked_for_while_tailscale_is_off_or_waits_for_an_approval() {
    let void = Void::new();
    void.tailscale();
    let _told = void.answers(Answer::Yes);
    void.json(&["vendor-apps", "install", "tailscale"]);
    for (state, done) in [
        ("Running", true),
        ("Tailscale is stopped.", true),
        ("Machine is not yet approved by tailnet admin.", true),
        ("Logged out.", false),
        ("unexpected state: NoState", false),
    ] {
        fs::write(void.system("state"), state).unwrap();
        assert_eq!(void.next(&[])["done"], done, "{state}");
        let _ = fs::remove_file(void.system("up"));
        assert_eq!(void.next(&["--begin"])["done"], done, "{state}");
        assert_eq!(void.system("up").exists(), !done, "{state}");
        let again = void.json(&["vendor-apps", "install", "tailscale"]);
        assert_eq!(again.get("next").is_none(), done, "{state}");
    }
}

#[test]
fn a_removal_says_what_stays_on_the_machine() {
    let void = Void::new();
    void.tailscale();
    let _told = void.answers(Answer::Yes);
    void.json(&["vendor-apps", "install", "tailscale"]);
    let out = void.machine.run(&["vendor-apps", "remove", "tailscale"]);
    let said = String::from_utf8([out.stdout, out.stderr].concat()).unwrap();
    assert!(said.contains(STAYS), "{said}");
    assert!(!said.contains("in your home"), "{said}");
    void.json(&["vendor-apps", "install", "tailscale"]);
    let removed = void.json(&["vendor-apps", "remove", "tailscale"]);
    assert_eq!(
        (&removed["stays"], &removed["turned_off"]),
        (&json!(STAYS), &json!(["tailscaled"]))
    );
    let said_to_be = descriptor_for(ActionId::VendorAppsRemove).output_schema;
    for key in removed.as_object().unwrap().keys() {
        assert!(said_to_be["properties"].get(key).is_some(), "{key}");
    }
}

#[test]
fn an_app_installed_by_hand_has_its_setup_left_and_its_own_service_goes_with_its_package() {
    let void = Void::new();
    void.tailscale();
    void.has("tailscale");
    let shown = void.show("tailscale");
    assert_eq!(
        (&shown["installed"], &shown["setup"]["unfinished"]),
        (&json!(true), &json!(true))
    );
    assert_eq!(shown["setup"]["services_off"], json!(["tailscaled"]));
    assert_eq!(shown["missing_packages"], json!([]));
    assert_eq!(void.listed("tailscale")["setup_unfinished"], true);
    let unfinished = void.refused(&["vendor-apps", "next", "tailscale", "--begin"]);
    assert!(unfinished.contains("Tailscale's setup is unfinished"), "{unfinished}");
    void.turns_on("tailscaled");
    let shown = void.show("tailscale");
    assert_eq!(
        (&shown["setup"]["unfinished"], &shown["setup"]["services_off"]),
        (&json!(true), &json!([]))
    );

    let told = void.answers(Answer::Yes);
    void.json(&["vendor-apps", "install", "tailscale"]);
    assert_eq!(asked(&told), ["/usr/bin/tailscale set --operator=alex"]);
    assert_eq!(void.show("tailscale")["setup"]["unfinished"], false);
    void.json(&["vendor-apps", "remove", "tailscale"]);
    assert_eq!(
        asked(&told),
        ["services disable tailscaled", "software remove tailscale"]
    );
}

#[test]
fn a_setup_with_only_its_commands_left_waits_for_the_restart_that_goes_back_to_a_snapshot() {
    let void = Void::new();
    void.tailscale();
    void.has("tailscale");
    void.turns_on("tailscaled");
    let told = void.answers(Answer::Yes);
    void.machine.goes_back_to("before-work");
    let refused = void.refused(&["vendor-apps", "install", "tailscale"]);
    assert!(refused.contains(RESTORE_WAITS), "{refused}");
    assert_eq!(asked(&told), [""; 0]);
    assert_eq!(void.noted(".set-up.json"), Value::Null);
    assert_eq!(void.show("tailscale")["setup"]["unfinished"], true);

    void.json(&["vendor-apps", "install", "tailscale"]);
    assert_eq!(asked(&told), ["/usr/bin/tailscale set --operator=alex"]);
    assert_eq!(void.noted(".set-up.json")["tailscale"]["commands_ran"], true);
}

#[test]
fn a_change_that_is_refused_before_any_ask_has_not_said_that_one_is_there() {
    let void = Void::new();
    void.tailscale();
    let refuses = |void: &Void| {
        void.machine.root_helper_told(|_, framed| {
            let message = RESTORE_WAITS.into();
            let code = RootErrorCode::Conflict;
            says(framed, &[RootReply::Error { code, message }]);
        })
    };
    let printed = |act: &str| {
        let out = void.machine.run(&["vendor-apps", act, "tailscale"]);
        assert_eq!(out.status.code(), Some(3), "{act}");
        String::from_utf8(out.stdout)
            .unwrap()
            .lines()
            .last()
            .unwrap()
            .to_owned()
    };
    let _told = refuses(&void);
    assert_eq!(printed("install"), "Asking for 3 root acts...");
    let _told = void.answers(Answer::Yes);
    void.json(&["vendor-apps", "install", "tailscale"]);
    let _told = refuses(&void);
    assert_eq!(printed("remove"), "Asking for 2 root removal acts...");
}

#[test]
fn a_setup_that_fails_leaves_the_app_installed_and_the_rest_of_it_to_finish() {
    for (fails, left) in [
        (
            0,
            &[
                "software install tailscale",
                "services enable tailscaled",
                "/usr/bin/tailscale set --operator=alex",
            ][..],
        ),
        (
            1,
            &["services enable tailscaled", "/usr/bin/tailscale set --operator=alex"],
        ),
        (
            2,
            &["services enable tailscaled", "/usr/bin/tailscale set --operator=alex"],
        ),
    ] {
        let void = Void::new();
        void.tailscale();
        let told = void.answers(Answer::FailsAt(fails));
        let said = void.refused(&["vendor-apps", "install", "tailscale"]);
        assert_eq!(asked(&told).len(), 3);
        let is_installed = fails > 0;
        assert!(
            said.contains(&format!("Batch failed at act {} of 3", fails + 1)),
            "{said}"
        );
        let how_to_finish = "It is installed, and its setup is unfinished. Install it again to finish that.";
        assert_eq!(said.contains(how_to_finish), is_installed, "{said}");
        let shown = void.show("tailscale");
        assert_eq!(
            (&shown["installed"], &shown["setup"]["unfinished"]),
            (&json!(is_installed), &json!(is_installed))
        );

        let told = void.answers(Answer::Yes);
        void.json(&["vendor-apps", "install", "tailscale"]);
        assert_eq!(asked(&told), left);
        void.json(&["vendor-apps", "remove", "tailscale"]);
        assert_eq!(
            asked(&told),
            ["services disable tailscaled", "software remove tailscale"]
        );
    }
}

#[test]
fn a_no_changes_nothing_and_a_removal_that_fails_leaves_the_app_to_be_removed_or_finished() {
    let void = Void::new();
    void.tailscale();
    let told = void.answers(Answer::No);
    void.refused(&["vendor-apps", "install", "tailscale"]);
    assert_eq!(asked(&told).len(), 3);
    assert_eq!(
        (void.noted(".set-up.json"), void.noted(".packages.json")),
        (Value::Null, Value::Null)
    );
    assert_eq!(void.show("tailscale")["installed"], false);

    let _told = void.answers(Answer::Yes);
    void.json(&["vendor-apps", "install", "tailscale"]);
    let noted = void.noted(".set-up.json");
    assert_eq!(
        noted,
        json!({"tailscale": {"services": ["tailscaled"], "commands_ran": true}})
    );
    let removal_says = |answer| {
        let _told = void.answers(answer);
        void.refused(&["vendor-apps", "remove", "tailscale"])
    };
    let said = removal_says(Answer::No);
    assert!(!said.contains("still installed"), "{said}");
    assert_eq!(void.noted(".set-up.json"), noted);
    let said = removal_says(Answer::FailsAt(0));
    let both = "Batch failed at act 1 of 2: no answer. Tailscale is still installed. Remove it again to finish.";
    assert!(said.contains(both), "{said}");
    let said = removal_says(Answer::FailsAt(1));
    let is_off = "Batch failed at act 2 of 2: no answer. Tailscale is still installed. The tailscaled service is off. Remove it again to finish, or install it again to turn that back on.";
    assert!(said.contains(is_off), "{said}");
    assert!(!void.is_on("tailscaled"));
    assert_eq!(void.show("tailscale")["setup"]["unfinished"], true);
    let told = void.answers(Answer::Yes);
    void.json(&["vendor-apps", "remove", "tailscale"]);
    assert_eq!(asked(&told), ["software remove tailscale"]);
}

#[test]
fn an_app_that_another_package_needs_or_that_is_part_of_the_system_is_not_removed_and_no_yes_is_asked() {
    let void = Void::new();
    void.tailscale();
    let told = void.answers(Answer::Yes);
    void.json(&["vendor-apps", "install", "tailscale"]);
    asked(&told);
    let needs = void.machine.dir.0.join("bin/needs-tailscale");
    fs::write(&needs, "netbird-1_1\n").unwrap();
    let base = void.machine.dir.0.join("base-packages");
    for (part_of_base, needed_by, why) in [
        (
            "mesa\n",
            json!(["netbird"]),
            "Tailscale can't be removed: netbird needs it.",
        ),
        (
            "tailscale\n",
            json!(["CrowbarOS"]),
            "Tailscale can't be removed: it is part of CrowbarOS.",
        ),
    ] {
        fs::write(&base, part_of_base).unwrap();
        let shown = void.show("tailscale");
        assert_eq!(shown["setup"]["needed_by"], needed_by);
        assert_eq!(
            (&shown["removes_packages"], &shown["setup"]["turns_off"]),
            (&json!([]), &json!([]))
        );
        let said = void.refused(&["vendor-apps", "remove", "tailscale"]);
        assert!(said.contains(why), "{said}");
    }
    assert_eq!(asked(&told), [""; 0]);
    assert!(void.is_on("tailscaled"));
}

#[test]
fn what_undoes_the_setup_runs_first_and_only_where_the_setup_ran() {
    let void = Void::new();
    let commands = "[[void.setup]]\nargv = [\"/usr/bin/tool\", \"on\"]\n[[void.undo]]\nargv = [\"/usr/bin/tool\", \"off\", \"{person}\"]\n";
    void.app(
        "tool",
        &format!("packages = [\"tool\"]\nservices = [\"toold\"]\n{commands}"),
    );
    void.has("tool");
    let told = void.answers(Answer::Yes);
    void.json(&["vendor-apps", "remove", "tool"]);
    assert_eq!(asked(&told), ["software remove tool"]);
    void.json(&["vendor-apps", "install", "tool"]);
    let _told = void.answers(Answer::FailsAt(1));
    void.refused(&["vendor-apps", "remove", "tool"]);
    let shown = void.show("tool");
    assert_eq!(
        (&shown["setup"]["unfinished"], &shown["setup"]["services_off"]),
        (&json!(true), &json!([]))
    );
    let told = void.answers(Answer::Yes);
    void.json(&["vendor-apps", "install", "tool"]);
    assert_eq!(asked(&told), ["/usr/bin/tool on"]);
    void.json(&["vendor-apps", "remove", "tool"]);
    assert_eq!(
        asked(&told),
        [
            "/usr/bin/tool off alex",
            "services disable toold",
            "software remove tool"
        ]
    );
}

#[test]
fn an_app_whose_package_holds_no_file_is_shown_and_removed_like_any_other() {
    let void = Void::new();
    void.app("tool", "packages = [\"metapackage\"]\nservices = [\"toold\"]\n");
    let told = void.answers(Answer::Yes);
    void.json(&["vendor-apps", "install", "tool"]);
    asked(&told);
    let shown = void.show("tool");
    assert_eq!(
        (&shown["removes_packages"], &shown["removes_packages_error"]),
        (&json!(["metapackage"]), &Value::Null)
    );
    void.json(&["vendor-apps", "remove", "tool"]);
    assert_eq!(asked(&told), ["services disable toold", "software remove metapackage"]);
}

#[test]
fn an_app_of_void_s_packages_updates_with_the_system_and_says_so_by_name() {
    let void = Void::new();
    void.tailscale();
    let not_there = void.refused(&["vendor-apps", "update", "tailscale"]);
    assert!(not_there.contains("tailscale is not installed"), "{not_there}");
    void.has("tailscale");
    let words = "tailscale comes from Void's packages, so it updates with the system.";
    for act in ["update", "check"] {
        let named = void.json(&["vendor-apps", act, "tailscale"]);
        assert_eq!(named["results"][0]["status"], "with_system", "{act}");
        assert_eq!(named["results"][0]["message"], words, "{act}");
        assert_eq!(void.json(&["vendor-apps", act])["results"], json!([]), "{act}");
    }
}

#[test]
fn what_an_app_of_void_s_packages_keeps_goes_to_the_trash_when_asked_and_not_while_it_runs() {
    let void = Void::new();
    void.app(
        "browser",
        "packages = [\"browser\"]\nentry = \"org.browser.desktop\"\n[remove]\nkeeps = [\".browser\"]\nholds = \"bookmarks\"\n",
    );
    let program = void.system("usr/bin/browser");
    fs::copy("/usr/bin/sleep", &program).unwrap();
    void.package_files("browser", &[program.to_str().unwrap()]);
    let told = void.answers(Answer::Yes);
    void.json(&["vendor-apps", "install", "browser"]);
    assert_eq!(asked(&told), ["software install browser"]);
    let kept = void.machine.dir.0.join("home/.browser");
    fs::create_dir_all(&kept).unwrap();
    fs::write(kept.join("bookmarks"), [0; 100]).unwrap();
    let shown = void.show("browser");
    assert_eq!(shown["entry"], "org.browser.desktop");
    assert_eq!(shown["keeps"], json!([{"path": ".browser", "bytes": 100}]));
    assert_eq!(
        (&shown["holds"], &shown["trash_error"]),
        (&json!("bookmarks"), &Value::Null)
    );

    let mut running = Command::new(&program).arg("300").spawn().unwrap();
    let said = void.refused(&["vendor-apps", "remove", "browser", "--trash"]);
    running.kill().unwrap();
    running.wait().unwrap();
    assert!(
        said.contains("Close Browser (browser) first") || said.contains("Close Browser first"),
        "{said}"
    );
    assert_eq!(asked(&told), [""; 0]);

    let left = void.json(&["vendor-apps", "remove", "browser"]);
    assert_eq!(left["kept"], json!([{"path": ".browser", "bytes": 100}]));
    void.json(&["vendor-apps", "install", "browser"]);
    let gone = void.json(&["vendor-apps", "remove", "browser", "--trash"]);
    assert_eq!(gone["trashed"], json!([kept]));
    assert!(!kept.exists());
}

#[test]
fn only_what_runs_of_a_package_that_goes_is_said_to_still_run_after_a_removal() {
    let void = Void::new();
    void.app("player", "packages = [\"player\", \"codecs\"]\n");
    for package in ["player", "codecs"] {
        let program = void.system("usr/bin").join(package);
        fs::copy("/usr/bin/sleep", &program).unwrap();
        void.package_files(package, &[program.to_str().unwrap()]);
    }
    void.has("codecs");
    let told = void.answers(Answer::Yes);
    void.json(&["vendor-apps", "install", "player"]);
    assert_eq!(asked(&told), ["software install player"]);
    let runs = |package: &str| {
        Command::new(void.system("usr/bin").join(package))
            .arg("300")
            .spawn()
            .unwrap()
    };
    let mut running = [runs("player"), runs("codecs")];
    let pids = |processes: &Value| -> Vec<u64> {
        let processes = processes.as_array().unwrap().iter();
        processes.map(|process| process["pid"].as_u64().unwrap()).collect()
    };
    let [player, codecs] = running.each_ref().map(|process| u64::from(process.id()));
    let shown = pids(&void.show("player")["running"]);
    let removed = void.json(&["vendor-apps", "remove", "player"]);
    void.json(&["vendor-apps", "install", "player"]);
    let refused = void.refused(&["vendor-apps", "remove", "player", "--trash"]);
    for process in &mut running {
        process.kill().unwrap();
        process.wait().unwrap();
    }
    assert!(shown.contains(&player) && shown.contains(&codecs), "{shown:?}");
    assert_eq!(removed["removed_packages"], json!(["player"]));
    assert_eq!(pids(&removed["still_running"]), [player]);
    assert!(refused.contains(&codecs.to_string()), "{refused}");
}

#[test]
fn an_install_as_a_job_says_which_part_runs_and_ends_with_the_step_left_to_the_person() {
    let void = Void::new();
    void.tailscale();
    let request = install(&void.machine, "tailscale");
    let told = void.answers(Answer::Yes);
    let result = finish(&void.machine, start(&void.machine, &request));
    assert_eq!((result.outcome, &result.error), (AppOutcome::Done, &None));
    let next = NextStep {
        label: "Sign in".into(),
        says: "One step left. Sign in to add this machine to your network.".into(),
    };
    assert_eq!(result.next, Some(next));
    asked(&told);
    let (done, _) = job(&void.machine);
    assert_eq!(done.title, "Tailscale");
    let steps: Vec<_> = done.steps.iter().map(|step| (step.step, step.state)).collect();
    let every = [
        StepName::Look,
        StepName::Ask,
        StepName::Download,
        StepName::Install,
        StepName::SetUp,
    ];
    assert_eq!(steps, every.map(|step| (step, StepState::Done)));
    let far = |name| done.step(name).map(|step| (step.done, step.total)).unwrap();
    assert_eq!(far(StepName::Download), (Some(1000), Some(1000)));
    assert_eq!(far(StepName::Install), (Some(1), Some(1)));

    let removal = JobRequest::Remove {
        name: "tailscale".into(),
        trash: false,
    };
    let result = finish(&void.machine, start(&void.machine, &removal));
    assert_eq!((result.outcome, result.next), (AppOutcome::Done, None));
    assert!(!void.is_on("tailscaled"));
}

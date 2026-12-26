//! `crowbar software check`, `update-everything`, and `progress` as a person
//! runs them, against a stand-in vendor, a stand-in XBPS, and a stand-in root
//! helper. Nothing of the machine is read or changed.

use super::software_jobs::{finish, start};
use super::vendor_apps_actions::{StandIn, TempDir, tarball};
use crowbar_actions::job::{AppOutcome, JobRequest, JobState, Jobs};
use crowbar_actions::software::updates::{self, ReadyUpdates, UpdateReport};
use crowbar_ipc::frames::FramedStream;
use crowbar_ipc::root_helper::{
    MAX_REQUEST_FRAME, OutputStream, PROTOCOL_VERSION, RestartReason, RootAct, RootErrorCode, RootReply, RootRequest,
    UpdateStep, UpdateStepState, update_snapshot_label,
};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const ARCH: &str = std::env::consts::ARCH;
const LABEL: &str = "update-20261225-150500";

pub(super) struct Machine {
    pub(super) dir: TempDir,
    pub(super) vendor: StandIn,
    socket: PathBuf,
    lists: Arc<Mutex<VecDeque<RootReply>>>,
}

impl Machine {
    pub(super) fn new() -> Self {
        let dir = TempDir::new("updates");
        for folder in ["home", "shipped", "bin"] {
            fs::create_dir_all(dir.0.join(folder)).unwrap();
        }
        let machine = Self {
            vendor: StandIn::new(),
            socket: dir.0.join("rh"),
            lists: Arc::default(),
            dir,
        };
        machine.program(
            "xbps-query",
            "at=$(dirname \"$0\")\ncase \"$1\" in\n  -l) cat \"$at/installed\" ;;\n  -O) cat \"$at/unneeded\" ;;\n  \
             -f) [ $2 = metapackage ] && exit 2; cat \"$at/files-$2\" 2> /dev/null || echo \"/usr/lib/$2.so.2\" ;;\n  -p) ;;\n  \
             -L) echo '9 https://repo.example.org (RSA signed)' ;;\n  \
             -X) cat \"$at/needs-$2\" 2> /dev/null; true ;;\n  *) exit 2 ;;\nesac",
        );
        fs::write(machine.dir.0.join("bin/unneeded"), "").unwrap();
        machine.program(
            "xbps-install",
            "[ \"$*\" = '-M -u -n' ] || [ \"$1\" != -M ] || shift\ncase \"$*\" in\n  '-n -- '*) shift 2; for name; do echo \"$name-1_1 install x86_64 https://repo.example.org 4000 1000\"; done; exit ;;\n  \
             '-M -u -n') ;;\n  *) exit 9 ;;\nesac\ngrep -q mesa-1_1 \"$(dirname \"$0\")/installed\" && echo 'mesa-2_1 update x86_64 https://repo.example.org 4000 1000'\ntrue",
        );
        machine.installed("ii mesa-1_1 Drawing\nii nano-9_1 Editor\n");
        fs::write(machine.dir.0.join("base-packages"), "mesa\n").unwrap();
        machine
    }

    pub(super) fn program(&self, name: &str, script: &str) {
        let path = self.dir.0.join("bin").join(name);
        fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        let until = Instant::now() + Duration::from_secs(20);
        while let Err(e) = Command::new(&path).stdout(Stdio::null()).status() {
            let is_held_by_a_fork = e.kind() == std::io::ErrorKind::ExecutableFileBusy;
            assert!(is_held_by_a_fork && Instant::now() < until, "{name}: {e}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    pub(super) fn installed(&self, rows: &str) {
        fs::write(self.dir.0.join("bin/installed"), rows).unwrap();
    }

    pub(super) fn recipe(&self, name: &str, more: &str) {
        self.recipe_in("shipped", name, more);
    }

    pub(super) fn own_recipe(&self, name: &str, more: &str) {
        let folder = "home/.config/crowbaros/recipes";
        fs::create_dir_all(self.dir.0.join(folder)).unwrap();
        self.recipe_in(folder, name, more);
    }

    fn recipe_in(&self, folder: &str, name: &str, more: &str) {
        let text = format!(
            "description = \"{name}\"\nformat = \"tarball\"\nupdates_itself = false\nversion = [\"{name}\", \"--version\"]\n\n\
             [origin]\ngithub = \"example/{name}\"\napi = \"{}\"\n\n[assets]\n{ARCH} = \"{name}.tar.gz\"\n\n\
             [checksum]\nsource = \"github-digest\"\n\n[links]\n{name} = \"bin/{name}\"\n{more}",
            self.vendor.base()
        );
        fs::write(self.dir.0.join(format!("{folder}/{name}.toml")), text).unwrap();
    }

    pub(super) fn publish(&self, name: &str, version: &str) {
        self.publish_using(name, version, "");
    }

    fn publish_using(&self, name: &str, version: &str, uses: &str) {
        let script = format!("#!/bin/sh\n: {uses}\necho '{name} {version}'\n");
        self.vendor.publish_github(
            &format!("example/{name}"),
            &format!("v{version}"),
            &format!("{name}.tar.gz"),
            tarball(name, script.as_bytes()),
        );
    }

    pub(super) fn install(&self, name: &str) {
        self.recipe(name, "");
        self.publish(name, "1.0");
        let out = self.run(&["vendor-apps", "install", name]);
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }

    pub(super) fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_crowbar"));
        command
            .args(args)
            .env_clear()
            .env("HOME", self.dir.0.join("home"))
            .env("PATH", format!("{}:/usr/bin:/bin", self.dir.0.join("bin").display()))
            .env("CROWBAR_INSTALL_SHIPPED_RECIPES", self.dir.0.join("shipped"))
            .env("CROWBAR_ROOT_HELPER_SOCKET", &self.socket)
            .env("CROWBAR_TEST_XBPS_INSTALL", self.dir.0.join("bin/xbps-install"))
            .env("CROWBAR_XBPS_QUERY", self.dir.0.join("bin/xbps-query"))
            .env("CROWBAR_TEST_BASE_PACKAGES", self.dir.0.join("base-packages"))
            .env("CROWBAR_TEST_SYSTEM", self.dir.0.join("system"))
            .env("CROWBAR_SERVICES_REPORT", self.dir.0.join("services"))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    pub(super) fn jobs(&self) -> Jobs {
        Jobs::at(self.dir.0.join("home/.local/state/crowbaros/software"))
    }

    pub(super) fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    pub(super) fn json(&self, args: &[&str]) -> Value {
        let out = self.run(args);
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        serde_json::from_slice(&out.stdout).unwrap()
    }

    pub(super) fn version(&self, name: &str) -> String {
        let out = Command::new(self.dir.0.join("home/.local/bin").join(name))
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }

    pub(super) fn goes_back_to(&self, label: &str) {
        let result = json!({"snapshots": [], "pending": label});
        self.lists.lock().unwrap().push_back(RootReply::Ok { result });
    }

    pub(super) fn root_helper(&self, answer: impl Fn(&mut FramedStream) + Send + 'static) -> Receiver<RootRequest> {
        self.root_helper_told(move |_, framed| answer(framed))
    }

    pub(super) fn root_helper_told(
        &self,
        answer: impl Fn(&RootRequest, &mut FramedStream) + Send + 'static,
    ) -> Receiver<RootRequest> {
        let _ = fs::remove_file(&self.socket);
        let listener = UnixListener::bind(&self.socket).unwrap();
        let (tell, told) = channel();
        let lists = Arc::clone(&self.lists);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let soon = Instant::now() + Duration::from_secs(20);
                let mut framed = FramedStream::from_stream(stream.unwrap(), MAX_REQUEST_FRAME);
                framed.handshake_before(PROTOCOL_VERSION, soon).unwrap();
                let request: RootRequest = framed.read_frame_before(soon).unwrap();
                let asks_for_snapshots = matches!(&request, RootRequest::Act { act: RootAct::Action { thing, .. }, .. } if thing == "snapshots");
                if tell.send(request.clone()).is_err() {
                    return;
                }
                if asks_for_snapshots {
                    let list = lists.lock().unwrap().pop_front();
                    says(&mut framed, &[list.unwrap_or_else(|| snapshots(&[]))]);
                } else {
                    answer(&request, &mut framed);
                }
            }
        });
        told
    }
}

pub(super) fn says(framed: &mut FramedStream, words: &[RootReply]) {
    for word in words {
        framed
            .write_frame_before(word, Instant::now() + Duration::from_secs(20))
            .unwrap();
    }
}

fn snapshots(labels: &[&str]) -> RootReply {
    let snapshots: Vec<_> = labels
        .iter()
        .map(|label| json!({"label": label, "created": "", "exclusive_bytes": null}))
        .collect();
    RootReply::Ok {
        result: json!({"snapshots": snapshots, "pending": null}),
    }
}

fn step(step: UpdateStep, state: UpdateStepState, label: Option<&str>) -> RootReply {
    RootReply::Step {
        step,
        state,
        app: None,
        label: label.map(str::to_string),
        message: None,
    }
}

fn made_a_snapshot() -> [RootReply; 4] {
    [
        RootReply::Running,
        step(UpdateStep::Snapshot, UpdateStepState::Begins, None),
        step(UpdateStep::Snapshot, UpdateStepState::Done, Some(LABEL)),
        step(UpdateStep::System, UpdateStepState::Begins, None),
    ]
}

#[test]
fn an_app_that_runs_through_its_update_is_named_to_be_opened_again() {
    let machine = Machine::new();
    machine.installed("ii mesa-2_1 Drawing\n");
    machine.recipe("open", "");
    let sleeper = fs::read("/usr/bin/sleep").unwrap();
    machine
        .vendor
        .publish_github("example/open", "v1.0", "open.tar.gz", tarball("open", &sleeper));
    let installed = machine.run(&["vendor-apps", "install", "open"]);
    assert!(
        installed.status.success(),
        "{}",
        String::from_utf8_lossy(&installed.stderr)
    );
    let mut running = Command::new(machine.dir.0.join("home/.local/bin/open"))
        .arg("60")
        .spawn()
        .unwrap();
    machine.publish("open", "2.0");
    let report = machine.json(&["software", "update-everything", "--json"]);
    running.kill().unwrap();
    running.wait().unwrap();
    assert_eq!(report["job"]["result"]["updated"][0]["name"], "open");
    assert_eq!(report["job"]["result"]["reopen"], json!(["Open"]));
    assert!(report["job"]["update"]["snapshot"].is_null());
}

#[test]
fn a_whole_update_names_the_apps_that_fail_and_brings_the_rest_up_to_date() {
    let machine = Machine::new();
    machine.own_recipe("mine", "");
    for name in ["altered", "good", "broken", "mine", "needy", "rooted"] {
        machine.install(name);
        machine.publish(name, "2.0");
    }
    machine.vendor.routes.lock().unwrap().insert(
        "/download/v2.0/broken.tar.gz".into(),
        b"not what was published".to_vec(),
    );
    machine.recipe("good", "\n[app]\nname = \"Fine Tool\"\n");
    machine.own_recipe("altered", "\n[app]\nname = \"Altered\"\n");
    machine.recipe("needy", "\n[root]\npackages = [\"nss\", \"nano\"]\n");
    machine.recipe(
        "rooted",
        "\n[[root.install]]\nargv = [\"/usr/bin/true\"]\ncwd = \"/\"\n",
    );

    let found = machine.json(&["software", "check", "--json"]);
    assert_eq!(found["packages"][0]["name"], "mesa");
    assert_eq!(found["packages"][0]["from"], "1_1");
    let labels = |list: &Value| -> Vec<String> {
        let labels = list
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|entry| entry["label"].as_str());
        labels.map(str::to_string).collect()
    };
    assert_eq!(
        labels(&found["apps"]),
        [
            "Altered (altered)",
            "Broken",
            "Fine Tool",
            "Mine (mine)",
            "Needy",
            "Rooted"
        ]
    );

    let after = machine.dir.0.join("bin/installed");
    let asked = machine.root_helper(move |framed| {
        says(framed, &made_a_snapshot());
        fs::write(&after, "ii mesa-2_1 Drawing\nii nano-9_1 Editor\nii nss-3_1 Keys\n").unwrap();
        says(
            framed,
            &[
                RootReply::Output {
                    stream: OutputStream::Stdout,
                    text: "mesa-2_1: configuring ...\n".into(),
                },
                step(UpdateStep::System, UpdateStepState::Done, None),
                RootReply::Ok {
                    result: json!({
                        "snapshot": LABEL, "removed_snapshots": [], "system": {"ok": true},
                        "apps": [{"name": "needy", "ok": true}], "restart": ["kernel", "graphics_driver", "core_library"]
                    }),
                },
            ],
        );
    });
    let report = machine.json(&["software", "update-everything", "--json"]);
    let asked: Vec<RootRequest> = asked.try_iter().collect();
    let [
        _,
        RootRequest::Act {
            act: RootAct::Action { args, .. },
            ..
        },
    ] = asked.as_slice()
    else {
        panic!("one look and one act: {asked:?}");
    };
    assert_eq!(
        *args,
        json!({
            "snapshot": true, "system": true, "clean_up": {"keep": []},
            "apps": [{"name": "needy", "packages": ["nss"]}]
        })
    );
    let result = &report["job"]["result"];
    let names = |list: &Value| -> Vec<String> {
        list.as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["name"].as_str().unwrap().to_string())
            .collect()
    };
    assert_eq!(names(&result["updated"]), ["good", "mine", "needy", "mesa", "nss"]);
    assert_eq!(names(&result["failed"]), ["altered", "broken"]);
    assert_eq!(names(&result["alone"]), ["rooted"]);
    assert_eq!(labels(&result["updated"]), ["Fine Tool", "Mine (mine)", "Needy"]);
    assert_eq!(labels(&result["failed"]), ["Altered (altered)", "Broken"]);
    assert_eq!(result["failed"][0]["kind"], "held");
    let held = ReadyUpdates::read(&machine.jobs()).held;
    let told: Vec<_> = held
        .iter()
        .map(|app| (app.name.as_str(), app.message.as_deref()))
        .collect();
    assert_eq!(told, [("altered", result["failed"][0]["message"].as_str())]);
    let alone = &result["alone"][0];
    let why = "Its recipe runs a command as root, so update it on its own.";
    assert_eq!((&alone["version"], &alone["release"]), (&json!("1.0"), &json!("v2.0")));
    assert_eq!(
        (&alone["status"], &alone["message"]),
        (&json!("available"), &json!(why))
    );
    let looked_up = found["apps"].as_array().unwrap();
    let told: Vec<_> = looked_up.iter().map(|app| app["message"] == why).collect();
    assert_eq!(told, [false, false, false, false, false, true]);
    let waits = ReadyUpdates::read(&machine.jobs());
    let waits: Vec<_> = waits
        .apps
        .iter()
        .map(|app| (app.name.as_str(), app.is_updated_alone()))
        .collect();
    assert_eq!(waits, [("broken", false), ("rooted", true)]);
    assert_eq!(result["failed"][1]["kind"], "app");
    assert!(
        result["failed"][1]["message"]
            .as_str()
            .unwrap()
            .contains("does not match its SHA-256")
    );
    assert_eq!(result["restart"], json!(["kernel", "graphics_driver", "core_library"]));
    assert_eq!(report["job"]["update"]["snapshot"], LABEL);
    assert_eq!(machine.version("good"), "good 2.0");
    assert_eq!(machine.version("mine"), "mine 2.0");
    assert_eq!(machine.version("needy"), "needy 2.0");
    assert_eq!(machine.version("altered"), "altered 1.0");
    assert_eq!(machine.version("broken"), "broken 1.0");
    assert_eq!(machine.version("rooted"), "rooted 1.0");

    assert_eq!(machine.json(&["software", "progress", "--json"]), report);
    let told = machine.run(&["software", "progress"]);
    let told = String::from_utf8(told.stdout).unwrap();
    assert!(told.contains("Updated 3 apps and 2 Void packages."), "{told}");
    assert!(told.contains("Not updated: Broken:"), "{told}");
    let left = "Not updated: Altered (altered): Its recipe has changed since you installed it";
    assert!(told.contains(left), "{told}");
    let alone = format!("Not in an update of everything: Rooted: {why} Run: crowbar vendor-apps update rooted");
    for told in [
        &told,
        &String::from_utf8(machine.run(&["software", "check"]).stdout).unwrap(),
    ] {
        assert!(told.lines().any(|line| line == alone), "{told}");
    }
    assert!(
        told.contains("Restart to use the new kernel, the new graphics driver and the new C library:"),
        "{told}"
    );
    assert!(told.contains("Mine (mine)  1.0 -> v2.0"), "{told}");
    assert!(
        told.contains("crowbar snapshots restore update-20261225-150500"),
        "{told}"
    );
    let left = fs::read_dir(machine.dir.0.join("home/.local/share/crowbaros/apps"))
        .unwrap()
        .filter(|entry| {
            let name = entry.as_ref().unwrap().file_name();
            name.to_string_lossy().starts_with(".download-")
        })
        .count();
    assert_eq!(left, 0);
}

fn vendor_that_answers_nobody_until_all_have_asked(askers: usize) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        let mut waiting = Vec::new();
        for stream in listener.incoming() {
            waiting.push(stream.unwrap());
            if waiting.len() == askers {
                for mut stream in waiting.drain(..) {
                    let _ = stream.write_all(b"HTTP/1.1 503 Busy\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                }
            }
        }
    });
    base
}

#[test]
fn vendors_that_are_slow_to_answer_are_waited_for_side_by_side() {
    let machine = Machine::new();
    for name in ["good", "slow", "slower"] {
        machine.install(name);
        machine.publish(name, "2.0");
    }
    machine.installed("ii mesa-2_1 Drawing\n");
    let slow = vendor_that_answers_nobody_until_all_have_asked(2);
    for name in ["slow", "slower"] {
        let recipe = machine.dir.0.join(format!("shipped/{name}.toml"));
        let text = fs::read_to_string(&recipe).unwrap();
        fs::write(&recipe, text.replace(&machine.vendor.base(), &slow)).unwrap();
    }
    let began = Instant::now();
    let found = machine.json(&["software", "check", "--json"]);
    let states: Vec<_> = found["apps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|app| (app["name"].as_str().unwrap(), app["status"].as_str().unwrap()))
        .collect();
    assert_eq!(
        states,
        [
            ("good", "available"),
            ("slow", "unreachable"),
            ("slower", "unreachable")
        ]
    );
    let report = machine.json(&["software", "update-everything", "--json"]);
    assert_eq!(report["job"]["result"]["updated"][0]["name"], "good");
    assert_eq!(report["job"]["result"]["failed"].as_array().unwrap().len(), 2);
    assert!(began.elapsed() < Duration::from_secs(30), "{:?}", began.elapsed());
}

#[test]
fn an_update_cleans_up_all_but_what_the_apps_use_before_and_after_it() {
    let machine = Machine::new();
    machine.recipe("good", "");
    machine.publish_using("good", "1.0", "libold.so.2");
    assert!(machine.run(&["vendor-apps", "install", "good"]).status.success());
    machine.publish_using("good", "2.0", "libnew.so.2");
    fs::write(
        machine.dir.0.join("bin/unneeded"),
        "libold-1_1\nlibnew-1_1\nlibgone-1_1\nmetapackage-1_1\n",
    )
    .unwrap();
    let (tell, turns) = channel();
    let tell = std::sync::Mutex::new(tell);
    let asked = machine.root_helper(move |framed| {
        says(framed, &made_a_snapshot());
        says(
            framed,
            &[
                step(UpdateStep::System, UpdateStepState::Done, None),
                RootReply::YourTurn {
                    restart: Vec::new(),
                    packages: vec!["libgone".into(), "libnew".into()],
                },
            ],
        );
        let turn: Value = framed
            .read_frame_before(Instant::now() + Duration::from_secs(20))
            .unwrap();
        tell.lock().unwrap().send(turn).unwrap();
        let clean_up = json!({
            "kernels": ["6.18.60_1"], "packages": ["libgone"], "downloads": 2, "bytes": 430_000_000,
            "problems": ["Kernel 6.18.61_1 was not removed."]
        });
        let result = json!({
            "snapshot": LABEL, "removed_snapshots": [], "system": {"ok": true}, "apps": [],
            "clean_up": clean_up, "restart": []
        });
        says(
            framed,
            &[
                step(UpdateStep::CleanUp, UpdateStepState::Begins, None),
                step(UpdateStep::CleanUp, UpdateStepState::Done, None),
                RootReply::Ok { result },
            ],
        );
    });
    let report = machine.json(&["software", "update-everything", "--json"]);
    let asked: Vec<RootRequest> = asked.try_iter().collect();
    let Some(RootRequest::Act {
        act: RootAct::Action { args, .. },
        ..
    }) = asked.last()
    else {
        panic!("the update is one act: {asked:?}");
    };
    assert_eq!(args["clean_up"], json!({ "keep": ["libold"] }));
    assert_eq!(turns.recv().unwrap(), json!({ "op": "go_on", "keep": ["libnew"] }));
    assert_eq!(machine.version("good"), "good 2.0");
    assert_eq!(report["job"]["result"]["cleaned"]["packages"], json!(["libgone"]));
    let told = String::from_utf8(machine.run(&["software", "progress"]).stdout).unwrap();
    assert!(
        told.contains("Cleaned up 430 MB: an old kernel, a package nothing used and old downloads."),
        "{told}"
    );
    assert!(
        told.contains("Not cleaned up: Kernel 6.18.61_1 was not removed."),
        "{told}"
    );
}

#[test]
fn an_app_with_no_usable_recipe_is_told_as_one_no_update_takes_and_holds_up_no_clean_up() {
    let machine = Machine::new();
    let installed = "ii mesa-1_1 Drawing\nii libnamed-1_1 a\nii libheld-1_1 b\nii libloose-1_1 c\n";
    machine.installed(installed);
    machine.own_recipe("gone", "\n[root]\npackages = [\"libnamed\"]\n");
    machine.own_recipe("refused", "");
    machine.publish("gone", "1.0");
    machine.publish_using("refused", "1.0", "libheld.so.2");
    for name in ["gone", "refused"] {
        let out = machine.run(&["vendor-apps", "install", name]);
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }
    let recipes = machine.dir.0.join("home/.config/crowbaros/recipes");
    fs::remove_file(recipes.join("gone.toml")).unwrap();
    fs::write(recipes.join("refused.toml"), "description = 1\n").unwrap();
    fs::write(
        machine.dir.0.join("bin/unneeded"),
        "libnamed-1_1\nlibheld-1_1\nlibloose-1_1\n",
    )
    .unwrap();

    let why = |told: &Value| {
        let told = told.as_array().unwrap().iter();
        let first_line = |app: &Value| app["message"].as_str().unwrap().lines().next().unwrap().to_owned();
        told.map(|app| (app["name"].as_str().unwrap().to_owned(), first_line(app)))
            .collect::<Vec<_>>()
    };
    let expected = [
        (
            "gone",
            "Its recipe is gone. It still works, and CrowbarOS doesn't update it.",
        ),
        (
            "refused",
            "Its recipe can't be used. It still works, and CrowbarOS doesn't update it.",
        ),
    ]
    .map(|(name, why)| (name.to_owned(), why.to_owned()));
    let checked = machine.json(&["vendor-apps", "check", "--json"]);
    assert_eq!(why(&checked["results"]), expected);
    let labels = || {
        let checked = machine.json(&["vendor-apps", "check", "--json"]);
        [0, 1].map(|at| checked["results"][at]["label"].as_str().unwrap().to_owned())
    };
    assert_eq!(labels(), ["Gone", "Refused"]);
    machine.own_recipe("namesake", "\n[app]\nname = \"gone\"\n");
    assert_eq!(labels(), ["Gone (gone)", "Refused"]);
    fs::remove_file(recipes.join("namesake.toml")).unwrap();
    let refused = checked["results"][1]["message"].as_str().unwrap();
    assert!(refused.contains("refused.toml is refused: "), "{refused}");
    let found = machine.json(&["software", "check", "--json"]);
    assert_eq!(why(&found["apps"]), expected);
    for app in found["apps"].as_array().unwrap() {
        assert_eq!(app["status"], "held", "{app}");
    }

    for _ in 0..2 {
        machine.installed(installed);
        let asked = machine.root_helper(|framed| {
            says(framed, &made_a_snapshot());
            says(
                framed,
                &[
                    step(UpdateStep::System, UpdateStepState::Done, None),
                    RootReply::Ok {
                        result: json!({
                            "snapshot": LABEL, "removed_snapshots": [], "system": {"ok": true}, "apps": [],
                            "clean_up": {"kernels": [], "packages": ["libloose"], "downloads": 0, "bytes": 1, "problems": []},
                            "restart": []
                        }),
                    },
                ],
            );
        });
        let report = machine.json(&["software", "update-everything", "--json"]);
        let result = &report["job"]["result"];
        assert_eq!(why(&result["failed"]), expected);
        for app in result["failed"].as_array().unwrap() {
            assert_eq!(app["kind"], "held", "{app}");
        }
        assert_eq!(result["cleaned"]["problems"], json!([]), "{result}");
        let asked: Vec<RootRequest> = asked.try_iter().collect();
        let Some(RootRequest::Act {
            act: RootAct::Action { args, .. },
            ..
        }) = asked.last()
        else {
            panic!("the update is one act: {asked:?}");
        };
        assert_eq!(args["clean_up"], json!({ "keep": ["libheld", "libnamed"] }));
        let ready = ReadyUpdates::read(&machine.jobs());
        let held: Vec<&str> = ready.held.iter().map(|app| app.name.as_str()).collect();
        assert_eq!((ready.apps.len(), held), (0, vec!["gone", "refused"]));
    }
}

struct JobOf {
    child: Child,
    lines: std::io::Lines<BufReader<std::process::ChildStdout>>,
}

impl JobOf {
    fn start(machine: &Machine) -> Self {
        let mut child = machine
            .command(&["software", "update-everything", "--json"])
            .env("CROWBAR_SOFTWARE_JOB", "1")
            .stdin(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let lines = BufReader::new(child.stdout.take().unwrap()).lines();
        Self { child, lines }
    }

    fn says(&mut self) -> Value {
        serde_json::from_str(&self.lines.next().unwrap().unwrap()).unwrap()
    }
}

fn wait_for_the_ask(asked: &Receiver<RootRequest>) {
    for _ in 0..2 {
        asked.recv_timeout(Duration::from_secs(20)).unwrap();
    }
}

fn wait_for_the_caller_to_go(framed: &mut FramedStream, gone: &Path) {
    let _ = framed.read_frame_bytes_before(Instant::now() + Duration::from_secs(20));
    fs::write(gone, "").unwrap();
}

#[test]
fn a_job_whose_starter_goes_before_the_yes_takes_its_ask_back() {
    let machine = Machine::new();
    let gone = machine.dir.0.join("gone");
    let seen = gone.clone();
    let asked = machine.root_helper(move |framed| wait_for_the_caller_to_go(framed, &seen));
    let mut job = JobOf::start(&machine);
    assert!(job.says()["begun"].is_string());
    wait_for_the_ask(&asked);
    assert_eq!(machine.json(&["software", "progress", "--json"])["state"], "asking");
    drop(job.child.stdin.take());
    assert!(!job.child.wait().unwrap().success());
    let until = Instant::now() + Duration::from_secs(20);
    while !gone.exists() {
        assert!(Instant::now() < until, "the ask still waits");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(machine.json(&["software", "progress", "--json"])["state"], "cancelled");
}

#[test]
fn a_job_let_go_keeps_its_ask_and_a_second_update_hears_that_it_runs() {
    let machine = Machine::new();
    let (yes, waits) = channel::<()>();
    let waits = std::sync::Mutex::new(waits);
    let asked = machine.root_helper(move |framed| {
        waits.lock().unwrap().recv().unwrap();
        says(framed, &made_a_snapshot());
        waits.lock().unwrap().recv().unwrap();
        let result =
            json!({"snapshot": LABEL, "removed_snapshots": [], "system": {"ok": true}, "apps": [], "restart": []});
        says(framed, &[RootReply::Ok { result }]);
    });
    let mut job = JobOf::start(&machine);
    assert!(job.says()["begun"].is_string());
    let mut input = job.child.stdin.take().unwrap();
    input.write_all(b"go\n").unwrap();
    drop(input);
    wait_for_the_ask(&asked);
    yes.send(()).unwrap();
    assert_eq!(job.says(), json!({"running": true}));
    assert_eq!(machine.json(&["software", "progress", "--json"])["state"], "running");

    let second = machine.run(&["software", "update-everything"]);
    assert_eq!(second.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&second.stderr).contains("Follow it with crowbar software progress"));

    yes.send(()).unwrap();
    assert!(job.child.wait().unwrap().success());
    assert_eq!(machine.json(&["software", "progress", "--json"])["state"], "finished");
}

#[test]
fn an_update_killed_after_its_snapshot_reads_as_interrupted_with_the_way_back() {
    let machine = Machine::new();
    let asked = machine.root_helper(|framed| {
        says(framed, &made_a_snapshot());
        let _ = framed.read_frame_bytes_before(Instant::now() + Duration::from_secs(20));
    });
    let mut job = JobOf::start(&machine);
    job.says();
    wait_for_the_ask(&asked);
    assert_eq!(job.says(), json!({"running": true}));
    let until = Instant::now() + Duration::from_secs(20);
    while machine.json(&["software", "progress", "--json"])["job"]["update"]["snapshot"] != LABEL {
        assert!(Instant::now() < until, "the label was never written");
    }
    job.child.kill().unwrap();
    job.child.wait().unwrap();
    let report = machine.json(&["software", "progress", "--json"]);
    assert_eq!(report["state"], "interrupted");
    let told = String::from_utf8(machine.run(&["software", "progress"]).stdout).unwrap();
    assert!(told.contains(&format!("crowbar snapshots restore {LABEL}")), "{told}");
    assert!(!told.contains("Restart to use"), "{told}");

    let file = machine.jobs().folder().join("update.json");
    let mut kept: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    kept["update"]["restart"] = json!(["kernel"]);
    fs::write(&file, kept.to_string()).unwrap();
    let told = String::from_utf8(machine.run(&["software", "progress"]).stdout).unwrap();
    assert!(
        told.ends_with("\nRestart to use the new kernel: crowbar power restart\n"),
        "{told}"
    );
}

#[test]
fn an_update_killed_in_its_clean_up_says_what_was_done_and_offers_its_restart() {
    let machine = Machine::new();
    let asked = machine.root_helper(|framed| {
        let soon = Instant::now() + Duration::from_secs(20);
        says(framed, &made_a_snapshot());
        let restart = vec![RestartReason::Kernel];
        let turn = [
            step(UpdateStep::System, UpdateStepState::Done, None),
            RootReply::YourTurn {
                restart,
                packages: Vec::new(),
            },
        ];
        says(framed, &turn);
        let _: Value = framed.read_frame_before(soon).unwrap();
        says(framed, &[step(UpdateStep::CleanUp, UpdateStepState::Begins, None)]);
        let _ = framed.read_frame_bytes_before(soon);
    });
    let mut job = JobOf::start(&machine);
    job.says();
    wait_for_the_ask(&asked);
    let clean_up = |report: &Value| {
        let steps = report["job"]["steps"].as_array().unwrap();
        steps.iter().find(|step| step["step"] == "clean_up").unwrap()["state"].clone()
    };
    let until = Instant::now() + Duration::from_secs(20);
    while clean_up(&machine.json(&["software", "progress", "--json"])) != "running" {
        assert!(Instant::now() < until, "the clean-up never began");
    }
    job.child.kill().unwrap();
    job.child.wait().unwrap();
    assert_eq!(
        machine.json(&["software", "progress", "--json"])["state"],
        "interrupted"
    );
    let told = String::from_utf8(machine.run(&["software", "progress"]).stdout).unwrap();
    assert_eq!(
        told,
        format!(
            "The last update stopped while it cleaned up. What could be updated is updated. The next update of Void packages cleans up the rest. Go back to before it with: crowbar snapshots restore {LABEL}\nRestart to use the new kernel: crowbar power restart\n"
        )
    );
}

#[test]
fn a_cancel_tells_of_a_yes_the_update_had_no_time_to_note() {
    let machine = Machine::new();
    let asked = machine.root_helper(|framed| {
        let _ = framed.read_frame_bytes_before(Instant::now() + Duration::from_secs(20));
    });
    let cancel = |after: &[RootReply]| {
        let mut job = JobOf::start(&machine);
        let id = job.says()["begun"].as_str().unwrap().to_string();
        wait_for_the_ask(&asked);
        machine.lists.lock().unwrap().extend(after.iter().cloned());
        let jobs = machine.jobs();
        let until = Instant::now() + Duration::from_secs(20);
        while UpdateReport::read(&jobs).unwrap().state != JobState::Asking {
            assert!(Instant::now() < until, "the ask is never in the file");
        }
        let answer = updates::cancel(&jobs, &machine.socket, &id);
        job.child.wait().unwrap();
        let _ = asked.try_iter().count();
        (answer, machine.json(&["software", "progress", "--json"]))
    };

    let earlier = "update-20261201-000000";
    let (answer, report) = cancel(&[snapshots(&[earlier, "before-work"])]);
    answer.unwrap();
    assert_eq!(report["state"], "cancelled");
    assert!(report["job"]["update"]["snapshot"].is_null());

    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    let made = update_snapshot_label(now + 60);
    let under_way = RootReply::Error {
        code: RootErrorCode::Conflict,
        message: "Another snapshot operation is in progress".into(),
    };
    let (answer, report) = cancel(&[under_way, snapshots(&[earlier, &made])]);
    let refused = answer.unwrap_err();
    assert!(refused.message.starts_with("It had already begun."), "{refused}");
    assert!(refused.message.contains(&made), "{refused}");
    assert_eq!(report["state"], "interrupted");
    assert_eq!(report["job"]["update"]["snapshot"], made);
}

#[test]
fn an_app_updated_from_the_terminal_leaves_the_last_result_whatever_becomes_of_the_others() {
    let machine = Machine::new();
    machine.installed("ii mesa-2_1 Drawing\n");
    let spoiled = |name: &str| {
        let release = format!("/download/v2.0/{name}.tar.gz");
        let mut routes = machine.vendor.routes.lock().unwrap();
        routes.insert(release, b"not what was published".to_vec());
    };
    for name in ["broken", "good", "late"] {
        machine.install(name);
        machine.publish(name, "2.0");
        spoiled(name);
    }
    let names = |list: &str| -> Vec<Value> {
        let report = machine.json(&["software", "progress", "--json"]);
        let entries = report["job"]["result"][list].as_array().unwrap().clone();
        entries.iter().map(|entry| entry["name"].clone()).collect()
    };
    machine.json(&["software", "update-everything", "--json"]);
    assert_eq!(names("failed"), ["broken", "good", "late"]);

    machine.publish("good", "2.0");
    let out = machine.run(&["vendor-apps", "update"]);
    assert!(!out.status.success());
    assert_eq!(names("failed"), ["broken", "late"]);
    let report = machine.json(&["software", "progress", "--json"]);
    let good = json!({"kind": "app", "name": "good", "label": "Good", "from": "1.0", "to": "v2.0"});
    assert_eq!(report["job"]["result"]["updated"], json!([good]));

    machine.publish("late", "2.0");
    let held = machine.jobs().hold().unwrap();
    let out = machine.run(&["vendor-apps", "update", "late"]);
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{said}");
    assert!(
        said.contains("The result of the last update may still name late as not updated."),
        "{said}"
    );
    assert_eq!(names("failed"), ["broken", "late"]);
    drop(held);
    machine.json(&["vendor-apps", "update", "late", "--json"]);
    assert_eq!(names("failed"), ["broken"]);
    assert_eq!(names("updated"), ["good"]);
}

#[test]
fn an_app_removed_in_a_terminal_or_in_software_is_named_neither_in_the_last_result_nor_among_what_waits() {
    let machine = Machine::new();
    machine.installed("ii mesa-2_1 Drawing\n");
    for name in ["left", "terminal", "window"] {
        machine.install(name);
        machine.publish(name, "2.0");
        let release = format!("/download/v2.0/{name}.tar.gz");
        let mut routes = machine.vendor.routes.lock().unwrap();
        routes.insert(release, b"not what was published".to_vec());
    }
    machine.json(&["software", "update-everything", "--json"]);
    let named = || {
        let report = UpdateReport::read(&machine.jobs()).unwrap();
        let failed = report.result().unwrap().failed.iter().map(|app| app.name.clone());
        let ready = ReadyUpdates::read(&machine.jobs());
        let waits = ready.apps.iter().map(|app| app.name.clone());
        (failed.collect::<Vec<_>>(), waits.collect::<Vec<_>>())
    };
    let both = |names: &[&str]| {
        let names: Vec<_> = names.iter().map(ToString::to_string).collect();
        (names.clone(), names)
    };
    assert_eq!(named(), both(&["left", "terminal", "window"]));

    machine.json(&["vendor-apps", "remove", "terminal", "--json"]);
    assert_eq!(named(), both(&["left", "window"]));

    let remove = JobRequest::Remove {
        name: "window".into(),
        trash: false,
    };
    assert_eq!(finish(&machine, start(&machine, &remove)).outcome, AppOutcome::Done);
    assert_eq!(named(), both(&["left"]));
}

#[test]
fn an_app_updated_in_a_terminal_waits_no_more_and_where_nothing_was_kept_nothing_is_written() {
    let machine = Machine::new();
    for name in ["good", "other"] {
        machine.install(name);
        machine.publish(name, "2.0");
    }
    machine.json(&["vendor-apps", "update", "other", "--json"]);
    machine.json(&["vendor-apps", "remove", "other", "--json"]);
    assert!(!machine.jobs().folder().exists());

    machine.json(&["software", "check", "--json"]);
    let list = ReadyUpdates::file(&machine.jobs());
    let kept = fs::read(&list).unwrap();
    let count = || ReadyUpdates::read(&machine.jobs()).apps.len();
    assert_eq!(count(), 1);
    machine.json(&["vendor-apps", "update", "good", "--json"]);
    assert_eq!(count(), 0);
    fs::write(&list, kept).unwrap();
    assert_eq!(count(), 1);
    let again = machine.json(&["vendor-apps", "update", "good", "--json"]);
    assert_eq!(again["results"][0]["status"], "up_to_date");
    assert_eq!(count(), 0);
}

#[test]
fn an_app_updated_by_itself_waits_no_more_while_void_is_out_of_reach() {
    let machine = Machine::new();
    for name in ["good", "away"] {
        machine.install(name);
        machine.publish(name, "2.0");
    }
    let waits = |list: &str| -> Vec<String> {
        let ready = fs::read(machine.jobs().folder().join("ready.json")).unwrap();
        let ready: Value = serde_json::from_slice(&ready).unwrap();
        let names = ready[list].as_array().unwrap().iter().map(|entry| &entry["name"]);
        names.map(|name| name.as_str().unwrap().to_string()).collect()
    };
    machine.json(&["software", "check", "--json"]);
    assert_eq!(
        (waits("apps"), waits("packages")),
        (vec!["away".into(), "good".into()], vec!["mesa".into()])
    );

    machine.json(&["vendor-apps", "update", "good", "--json"]);
    machine.program(
        "xbps-install",
        "echo 'ERROR: failed to open repository: https://repo.example.org: I/O error' >&2",
    );
    machine
        .vendor
        .routes
        .lock()
        .unwrap()
        .retain(|path, _| !path.contains("away"));
    let out = machine.run(&["software", "update-everything"]);
    assert_eq!(out.status.code(), Some(4));
    assert_eq!(
        (waits("apps"), waits("packages")),
        (vec!["away".into()], vec!["mesa".into()])
    );
}

#[test]
fn a_background_update_off_the_desktop_is_refused_with_no_look() {
    if crowbar_ipc::login::own_login_uid().is_none() {
        return;
    }
    let machine = Machine::new();
    let out = machine.run(&["software", "update-everything", "--background"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("Run it without --background"));
    assert_eq!(machine.json(&["software", "progress", "--json"])["state"], "none");
}

#[test]
fn the_commands_refuse_words_they_do_not_know() {
    let machine = Machine::new();
    for args in [
        &["software", "check", "mesa"][..],
        &["software", "update-everything", "mesa"],
        &["software", "progress", "--wait"],
        &["software", "progress", "--wait", "soon"],
        &["software", "progress", "--wait=151"],
    ] {
        assert_eq!(machine.run(args).status.code(), Some(2), "{args:?}");
    }
}

#[test]
fn every_program_of_the_person_meets_in_one_folder_whatever_its_environment_says() {
    let machine = Machine::new();
    machine.installed("ii mesa-1_1 Drawing\n");
    let elsewhere = machine.dir.0.join("elsewhere");
    let run = |args: &[&str]| {
        let mut command = machine.command(args);
        command.env("XDG_STATE_HOME", &elsewhere).output().unwrap()
    };
    let held = machine.jobs().hold().unwrap();
    let refused = run(&["software", "update-everything", "--json"]);
    assert_eq!(refused.status.code(), Some(3), "{refused:?}");
    drop(held);
    let found = run(&["software", "check", "--json"]);
    assert!(found.status.success(), "{found:?}");
    assert!(ReadyUpdates::read(&machine.jobs()).checked_at > 0);
    assert!(!elsewhere.exists());
}

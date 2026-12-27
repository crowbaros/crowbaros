use std::collections::BTreeMap;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crowbar_actions::vendor_apps::{A_PART_IS_OLD, RUNS_ITS_OLD_VERSION};
use crowbar_ipc::frames::{self, FramedStream};
use crowbar_ipc::root_helper::{
    ARG_NAME, AskRefusal, GroupProgram, ListedPackage, ListedRelease, MAX_REQUEST_FRAME, PROTOCOL_VERSION, RootAct,
    RootAction, RootErrorCode, RootReply, RootRequest, SystemFile, SystemFileMode, SystemFilesInPlace,
    SystemFilesInstalled, SystemFilesOf, SystemFilesRequest, SystemFilesRule, list_text,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::vendor_apps_deb::{Person, ar, architecture, hex, png, tar};
use super::vendor_apps_install::Daemon;

const FOLDER: &str = "/opt/crowbar-check-example";
const APP: &str = ".local/share/crowbaros/apps/example";
const RECIPE: &str = r#"description = "A stand-in with system files"
format = "deb"
updates_itself = false
version = ["example", "--version"]

[origin]
apt = "SITE"
suite = "stable"
component = "main"
packages = ["example", "example-cli"]

[assets]
MACHINE = "ARCHITECTURE"

[checksum]
source = "apt"

[links]
example = "example"
ex = "bin/ex"

[desktop]
entry = "example.desktop"

[remove]
keeps = [".config/Example"]
holds = "settings"

[system]
files = "example"
from = "opt/Example"
leave = ["after-install.sh", "resources/policy", "not-in-this-release"]

[system.also]
"bin/ex" = "usr/bin/ex"
"#;

struct Helper {
    socket: PathBuf,
    seen: Arc<Mutex<Vec<RootAct>>>,
    staged: Arc<Mutex<Vec<(String, u32, String)>>>,
    in_place: Arc<Mutex<Option<SystemFilesOf>>>,
    unread: Arc<Mutex<Option<&'static str>>>,
    says_no: Arc<Mutex<bool>>,
}

fn staged_files(request: &SystemFilesRequest) -> Vec<(String, u32, String)> {
    use std::os::unix::fs::PermissionsExt;
    let read = |file: &SystemFile| {
        let path = Path::new(&request.from).join(&file.path);
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(hex(&Sha256::digest(&bytes)), file.sha256, "{}", file.path);
        let mode = std::fs::symlink_metadata(&path).unwrap().permissions().mode();
        (
            file.path.clone(),
            mode & 0o7777,
            String::from_utf8_lossy(&bytes).into_owned(),
        )
    };
    request.files.iter().map(read).collect()
}

impl Helper {
    fn new(person: &Person) -> Self {
        let socket = person.root.join("root.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let helper = Self {
            socket,
            seen: Arc::default(),
            staged: Arc::default(),
            in_place: Arc::default(),
            unread: Arc::default(),
            says_no: Arc::default(),
        };
        let (seen, staged) = (Arc::clone(&helper.seen), Arc::clone(&helper.staged));
        let (in_place, says_no) = (Arc::clone(&helper.in_place), Arc::clone(&helper.says_no));
        let unread = Arc::clone(&helper.unread);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let deadline = Instant::now() + Duration::from_secs(20);
                let mut framed = FramedStream::from_stream(stream.unwrap(), MAX_REQUEST_FRAME);
                let hello = framed.read_frame_bytes_before(deadline).unwrap();
                assert!(frames::states_version(&hello, PROTOCOL_VERSION));
                framed.write_version_before(PROTOCOL_VERSION, deadline).unwrap();
                let acts = match framed.read_frame_before(deadline).unwrap() {
                    RootRequest::Act { act, .. } => vec![act],
                    RootRequest::Batch { acts, .. } => acts,
                    RootRequest::Status { .. } => unreachable!(),
                };
                let mut result = json!({ "exit_code": 0 });
                let mut is_unread = false;
                for act in &acts {
                    let RootAct::Action { thing, act: name, args } = act else {
                        continue;
                    };
                    match RootAction::named(thing, name) {
                        Some(RootAction::SystemFilesInstalled) => {
                            let name = args[ARG_NAME].as_str().unwrap();
                            is_unread = *unread.lock().unwrap() == Some(name);
                            let app = in_place.lock().unwrap().clone().filter(|app| app.name == name);
                            result = json!(SystemFilesInstalled { app });
                        }
                        Some(RootAction::SystemFilesInstall) => {
                            let request: SystemFilesRequest = serde_json::from_value(args.clone()).unwrap();
                            *staged.lock().unwrap() = staged_files(&request);
                        }
                        _ => {}
                    }
                }
                let is_query = result.get("app").is_some();
                if !is_query {
                    seen.lock().unwrap().extend(acts);
                }
                let reply = if is_unread {
                    RootReply::Error {
                        code: RootErrorCode::IoError,
                        message: "Its record cannot be read".into(),
                    }
                } else if *says_no.lock().unwrap() && !is_query {
                    RootReply::Error {
                        code: AskRefusal::CODE,
                        message: AskRefusal::Refused.message(),
                    }
                } else {
                    RootReply::Ok { result }
                };
                framed.write_frame_before(&reply, deadline).unwrap();
            }
        });
        helper
    }

    fn acts(&self) -> Vec<RootAct> {
        std::mem::take(&mut *self.seen.lock().unwrap())
    }

    fn has(&self, rule: Option<&SystemFilesRule>) {
        *self.in_place.lock().unwrap() = rule.map(|rule| SystemFilesOf {
            name: "example".into(),
            folder: FOLDER.into(),
            in_place: Some(SystemFilesInPlace {
                version: rule.release.version.clone(),
                list_sha256: rule.release.list_sha256.clone(),
            }),
            changing: false,
        });
    }
}

fn ship_recipe(person: &Person, more: &str) {
    let site = format!("http://127.0.0.1:{}/example", person.stand_in.port);
    let recipe = RECIPE
        .replace("SITE", &site)
        .replace("MACHINE", std::env::consts::ARCH)
        .replace("ARCHITECTURE", architecture());
    std::fs::write(person.root.join("shipped/example.toml"), recipe + more).unwrap();
}

fn publish(person: &Person, version: &str) -> SystemFilesRule {
    let program = format!("#!/bin/sh\necho 'example {version}'\n");
    let entry = b"[Desktop Entry]\nType=Application\nName=Example\nIcon=example\nExec=/opt/Example/example %U\n";
    let script = format!("#!/bin/sh\ntouch {}\n", person.root.join("a-script-ran").display());
    let icon = png(48);
    let main = ar(&[
        ("debian-binary", b"2.0\n"),
        ("control.tar", &tar(&[("./postinst", 0o755, script.as_bytes())])),
        (
            "data.tar",
            &tar(&[
                ("./opt/Example/example", 0o755, program.as_bytes()),
                ("./opt/Example/helper", 0o755, b"helps"),
                ("./opt/Example/chrome-sandbox", 0o4755, b"sandbox"),
                ("./opt/Example/after-install.sh", 0o755, script.as_bytes()),
                ("./opt/Example/resources/app.asar", 0o644, version.as_bytes()),
                ("./opt/Example/resources/policy", 0o644, b"policy"),
                ("./usr/share/applications/example.desktop", 0o644, entry),
                ("./usr/share/icons/hicolor/48x48/apps/example.png", 0o644, &icon),
            ]),
        ),
    ]);
    let cli = ar(&[
        ("debian-binary", b"2.0\n"),
        ("data.tar", &tar(&[("./usr/bin/ex", 0o755, b"#!/bin/sh\necho ex\n")])),
    ]);
    let mut packages = BTreeMap::new();
    for (name, package) in [("example", main), ("example-cli", cli)] {
        let path = format!("pool/{name}_{version}.deb");
        packages.insert(
            name.to_string(),
            ListedPackage {
                version: version.into(),
                path: path.clone(),
                sha256: hex(&Sha256::digest(&package)),
                bytes: package.len() as u64,
            },
        );
        let mut routes = person.stand_in.routes.lock().unwrap();
        routes.insert(format!("/example/{path}"), package);
    }
    let in_a_group = |group: &str| GroupProgram {
        mode: SystemFileMode::GroupProgram,
        group: group.into(),
    };
    let mut rule = SystemFilesRule {
        title: "Example".into(),
        folder: FOLDER.into(),
        special: [
            ("helper".to_string(), in_a_group("example")),
            ("bin/ex".to_string(), in_a_group("example-cli")),
        ]
        .into(),
        release: ListedRelease {
            version: version.into(),
            packages,
            files: 5,
            bytes: 0,
            list_sha256: "0".repeat(64),
        },
    };
    let sha256 = |bytes: &[u8]| hex(&Sha256::digest(bytes));
    let holds: [(&str, bool, &[u8]); 5] = [
        ("example", true, program.as_bytes()),
        ("helper", true, b"helps"),
        ("chrome-sandbox", true, b"sandbox"),
        ("resources/app.asar", false, version.as_bytes()),
        ("bin/ex", true, b"#!/bin/sh\necho ex\n"),
    ];
    rule.release.bytes = holds.iter().map(|(.., bytes)| bytes.len() as u64).sum();
    let file =
        |(path, is_program, bytes): (&str, bool, &[u8])| SystemFile::of_root(path.into(), is_program, sha256(bytes));
    let files = rule.arranged(holds.map(file).to_vec());
    rule.release.list_sha256 = sha256(list_text(&files).as_bytes());
    ship_rule(person, &rule);
    rule
}

fn ship_rule(person: &Person, rule: &SystemFilesRule) {
    let folder = person.root.join("system-files");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("example.json"), serde_json::to_string(rule).unwrap()).unwrap();
}

fn save_own_recipe_without_system_files(person: &Person, rule: &SystemFilesRule) {
    let shipped = std::fs::read_to_string(person.root.join("shipped/example.toml")).unwrap();
    let (own, _) = shipped.split_once("\n[system]").unwrap();
    let own = own
        .replace("packages = [\"example\", \"example-cli\"]", "package = \"example\"")
        .replace("= \"example\"\nex = \"bin/ex\"", "= \"opt/Example/example\"");
    std::fs::create_dir_all(person.at(".config/crowbaros/recipes")).unwrap();
    std::fs::write(person.at(".config/crowbaros/recipes/example.toml"), own).unwrap();
    let package = &rule.release.packages["example"];
    let index = format!(
        "Package: example\nVersion: 9\nArchitecture: {}\nFilename: {}\nSHA256: {}\n",
        architecture(),
        package.path,
        package.sha256
    );
    let address = format!("/example/dists/stable/main/binary-{}/Packages", architecture());
    person
        .stand_in
        .routes
        .lock()
        .unwrap()
        .insert(address, index.into_bytes());
}

fn ready() -> (Person, Helper, SystemFilesRule) {
    let person = Person::new();
    ship_recipe(&person, "");
    let rule = publish(&person, "1.0");
    let helper = Helper::new(&person);
    (person, helper, rule)
}

fn run(person: &Person, helper: &Helper, args: &[&str]) -> Result<String, String> {
    let out = person.run_with(args, &[("CROWBAR_ROOT_HELPER_SOCKET", &helper.socket)]);
    let said = Person::said(&out);
    if out.status.success() { Ok(said) } else { Err(said) }
}

fn json_of(person: &Person, helper: &Helper, args: &[&str]) -> Value {
    let out = person.run_with(args, &[("CROWBAR_ROOT_HELPER_SOCKET", &helper.socket)]);
    assert!(out.status.success(), "{}", Person::said(&out));
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn root_is_handed_exactly_the_listed_files_and_the_home_keeps_links_and_a_launcher_entry() {
    let (person, helper, _) = ready();
    let said = run(&person, &helper, &["vendor-apps", "install", "example"]).unwrap();
    assert!(said.contains("the SHA-256 CrowbarOS lists for the package"), "{said}");
    assert!(!person.root.join("a-script-ran").exists());

    let acts = helper.acts();
    let [RootAct::Action { thing, act, args }] = &acts[..] else {
        panic!("one act alone: {acts:?}");
    };
    assert_eq!((thing.as_str(), act.as_str()), ("system-files", "install"));
    assert_eq!((&args["name"], &args["version"]), (&json!("example"), &json!("1.0")));
    let staged = helper.staged.lock().unwrap().clone();
    let there: Vec<(&str, u32)> = staged.iter().map(|(path, mode, _)| (path.as_str(), *mode)).collect();
    assert_eq!(
        there,
        [
            ("bin/ex", 0o755),
            ("chrome-sandbox", 0o755),
            ("example", 0o755),
            ("helper", 0o755),
            ("resources/app.asar", 0o644),
        ]
    );

    for (link, target) in [("example", "example"), ("ex", "bin/ex")] {
        let kept = person.at(&format!("{APP}/{target}"));
        assert_eq!(
            std::fs::read_link(person.at(&format!(".local/bin/{link}"))).unwrap(),
            kept
        );
        assert_eq!(std::fs::read_link(kept).unwrap(), Path::new(FOLDER).join(target));
    }
    let entry = std::fs::read_to_string(person.at(".local/share/applications/example.desktop")).unwrap();
    assert!(
        entry.contains(&format!(
            "\nExec={} %U\n",
            person.at(&format!("{APP}/example")).display()
        )),
        "{entry}"
    );
    assert_eq!(
        person.files_in_local(),
        [
            ".local/bin/ex",
            ".local/bin/example",
            ".local/share/applications/example.desktop",
            ".local/share/crowbaros/apps/example/.crowbar-install.json",
            ".local/share/crowbaros/apps/example/bin/ex",
            ".local/share/crowbaros/apps/example/example",
            ".local/share/icons/hicolor/48x48/apps/example.png",
        ]
    );
}

#[test]
fn root_is_told_where_the_files_are_with_no_link_on_the_way() {
    let (person, helper, _) = ready();
    let linked = person.root.join("linked");
    std::os::unix::fs::symlink(person.at(""), &linked).unwrap();
    let out = person.run_with(
        &["vendor-apps", "install", "example"],
        &[("CROWBAR_ROOT_HELPER_SOCKET", &helper.socket), ("HOME", &linked)],
    );
    assert!(out.status.success(), "{}", Person::said(&out));
    let acts = helper.acts();
    let RootAct::Action { args, .. } = &acts[0] else {
        panic!("{acts:?}");
    };
    let from = args["from"].as_str().unwrap();
    let real = person.at("").canonicalize().unwrap();
    assert!(Path::new(from).starts_with(&real), "{from}");
}

#[test]
fn a_no_leaves_nothing_and_what_differs_from_the_list_is_never_asked_for() {
    let (person, helper, rule) = ready();
    *helper.says_no.lock().unwrap() = true;
    let said = run(&person, &helper, &["vendor-apps", "install", "example"]).unwrap_err();
    assert!(said.contains("Refused at Fulcrum's ask"), "{said}");
    assert_eq!(helper.acts().len(), 1);
    assert_eq!(person.files_in_local(), [""; 0]);
    *helper.says_no.lock().unwrap() = false;

    let refused = |change: &dyn Fn(&mut SystemFilesRule), why: &str| {
        let mut other = rule.clone();
        change(&mut other);
        ship_rule(&person, &other);
        let said = run(&person, &helper, &["vendor-apps", "install", "example"]).unwrap_err();
        assert!(said.contains(why), "{why}: {said}");
        assert_eq!(helper.acts(), []);
        assert_eq!(person.files_in_local(), [""; 0]);
    };
    refused(
        &|rule| rule.release.list_sha256 = "0".repeat(64),
        "other files than CrowbarOS lists",
    );
    refused(&|rule| rule.release.files = 6, "6 files are listed, not 5");
    refused(
        &|rule| rule.release.packages.get_mut("example-cli").unwrap().sha256 = "0".repeat(64),
        "does not match its SHA-256",
    );
    refused(
        &|rule| drop(rule.release.packages.remove("example-cli")),
        "has no package example-cli",
    );
    refused(&|rule| rule.folder = "/usr/bin".into(), "cannot be used");
    let nowhere = person.root.join("nowhere");
    std::fs::rename(person.root.join("system-files"), &nowhere).unwrap();
    let said = run(&person, &helper, &["vendor-apps", "install", "example"]).unwrap_err();
    assert!(said.contains("root puts none in place"), "{said}");
}

#[test]
fn an_app_s_void_packages_its_root_commands_and_its_files_are_one_list_of_acts_in_that_order() {
    let (person, helper, _) = ready();
    let root = "packages = [\"crowbar-check-library\"]\n[[root.install]]\nargv = [\"/usr/bin/true\"]\n";
    ship_recipe(&person, &format!("\n[root]\n{root}"));
    run(&person, &helper, &["vendor-apps", "install", "example"]).unwrap();
    let acts = helper.acts();
    assert_eq!(
        acts[0],
        RootAct::software_install(&["crowbar-check-library".into()], Some(true))
    );
    assert!(matches!(&acts[1], RootAct::Command { argv, .. } if argv == &["/usr/bin/true"]));
    assert!(matches!(&acts[2], RootAct::Action { thing, .. } if thing == "system-files"));
    assert_eq!(acts.len(), 3);
}

#[test]
fn show_names_what_root_adds_and_takes_no_answer_for_nothing_there() {
    let (person, helper, rule) = ready();
    let show = ["vendor-apps", "show", "example", "--json", "--release"];
    let shown = json_of(&person, &helper, &show);
    assert_eq!(shown["needs_root"], true);
    assert_eq!(shown["installed"], false);
    assert_eq!(
        shown["system"],
        json!({
            "folder": FOLDER, "release": "1.0", "files": 5,
            "programs": [
                {"path": "bin/ex", "mode": "2755", "group": "example-cli"},
                {"path": "helper", "mode": "2755", "group": "example"}
            ],
            "groups": ["example", "example-cli"], "in_place": null, "changing": false, "error": null
        })
    );
    let bytes: u64 = rule.release.packages.values().map(|package| package.bytes).sum();
    assert_eq!(shown["latest"]["bytes"], bytes);

    helper.has(Some(&rule));
    let shown = json_of(&person, &helper, &show);
    assert_eq!(shown["system"]["in_place"], "1.0");
    let text = run(&person, &helper, &["vendor-apps", "show", "example"]).unwrap();
    for line in [
        "system-folder: /opt/crowbar-check-example",
        "system-files: 5",
        "system-in-place: 1.0",
        "system-program: helper (2755, example)",
    ] {
        assert!(text.contains(line), "{line}\n{text}");
    }

    let away = person.root.join("no-helper.sock");
    let out = person.run_with(&show, &[("CROWBAR_ROOT_HELPER_SOCKET", &away)]);
    let shown: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(shown["system"]["in_place"], Value::Null);
    let error = shown["system"]["error"].as_str().unwrap();
    assert!(
        error.starts_with("Which files root has in place for example is not known"),
        "{error}"
    );
}

#[test]
fn an_app_whose_files_are_gone_from_root_s_folder_is_not_listed_as_installed() {
    let (person, helper, _) = ready();
    run(&person, &helper, &["vendor-apps", "install", "example"]).unwrap();
    assert!(!Path::new(FOLDER).exists());
    let listed = json_of(&person, &helper, &["vendor-apps", "list", "--json"]);
    let app = &listed["apps"][0];
    assert_eq!((&app["name"], &app["installed"]), (&json!("example"), &json!(false)));
    assert_eq!(app["needs_root"], true);
    assert_eq!(app["installed_path"], json!(person.at(APP)));

    let recipe = person.root.join("shipped/example.toml");
    for has_a_recipe in [false, true] {
        if has_a_recipe {
            std::fs::write(&recipe, "not a recipe").unwrap();
        } else {
            std::fs::remove_file(&recipe).unwrap();
        }
        let listed = json_of(&person, &helper, &["vendor-apps", "list", "--json"]);
        let shown = json_of(&person, &helper, &["vendor-apps", "show", "example", "--json"]);
        for app in [&listed["apps"][0], &shown] {
            assert_eq!((&app["name"], &app["installed"]), (&json!("example"), &json!(false)));
            assert_eq!(app["needs_root"], true);
            assert_eq!(app["installed_path"], json!(person.at(APP)));
        }
    }
    let listed = run(&person, &helper, &["vendor-apps", "list"]).unwrap();
    let row = listed.lines().find(|line| line.starts_with("example ")).unwrap();
    assert!(row.contains("files missing  refused, root"), "{listed}");
    let shown = run(&person, &helper, &["vendor-apps", "show", "example"]).unwrap();
    assert!(shown.contains("installed: no (its files are missing)"), "{shown}");
    helper.acts();
    run(&person, &helper, &["vendor-apps", "remove", "example"]).unwrap();
    assert_eq!(helper.acts(), [], "root has nothing to take away");
    assert_eq!(person.files_in_local(), [""; 0]);
}

#[test]
fn removing_the_app_takes_root_s_files_first_and_none_when_it_is_not_known_what_is_there() {
    let (person, helper, rule) = ready();
    run(&person, &helper, &["vendor-apps", "install", "example"]).unwrap();
    helper.acts();
    helper.has(Some(&rule));
    let all = person.files_in_local();
    let remove = ["vendor-apps", "remove", "example"];

    let away = person.root.join("no-helper.sock");
    let out = person.run_with(&remove, &[("CROWBAR_ROOT_HELPER_SOCKET", &away)]);
    assert!(!out.status.success());
    assert!(Person::said(&out).contains("is not known"), "{}", Person::said(&out));
    *helper.says_no.lock().unwrap() = true;
    run(&person, &helper, &remove).unwrap_err();
    assert_eq!(person.files_in_local(), all);

    *helper.says_no.lock().unwrap() = false;
    helper.acts();
    run(&person, &helper, &remove).unwrap();
    assert_eq!(helper.acts(), [RootAct::system_files_remove("example")]);
    assert_eq!(person.files_in_local(), [""; 0]);
}

fn record_another_app(person: &Person) {
    let record = std::fs::read(person.at(&format!("{APP}/.crowbar-install.json"))).unwrap();
    let mut record: Value = serde_json::from_slice(&record).unwrap();
    record["links"] = json!({});
    record["desktop"] = json!([]);
    record["system"] = json!("/opt/crowbar-check-another");
    let another = person.at(".local/share/crowbaros/apps/another");
    std::fs::create_dir_all(&another).unwrap();
    std::fs::write(another.join(".crowbar-install.json"), record.to_string()).unwrap();
}

#[test]
fn an_app_whose_record_root_cannot_read_stops_neither_an_update_nor_a_removal_of_another() {
    let (person, helper, first) = ready();
    run(&person, &helper, &["vendor-apps", "install", "example"]).unwrap();
    record_another_app(&person);
    helper.acts();
    helper.has(Some(&first));
    *helper.unread.lock().unwrap() = Some("another");
    let second = publish(&person, "1.1");

    let checked = json_of(&person, &helper, &["vendor-apps", "check", "--json"]);
    let status = |number: usize| {
        (
            &checked["results"][number]["name"],
            &checked["results"][number]["status"],
        )
    };
    assert_eq!(status(0), (&json!("another"), &json!("failed")));
    assert_eq!(status(1), (&json!("example"), &json!("available")));
    run(&person, &helper, &["vendor-apps", "update", "example"]).unwrap();
    assert_eq!(helper.acts().len(), 1);
    helper.has(Some(&second));
    run(&person, &helper, &["vendor-apps", "remove", "example"]).unwrap();
    assert_eq!(helper.acts(), [RootAct::system_files_remove("example")]);
    assert!(!person.at(APP).exists());

    let said = run(&person, &helper, &["vendor-apps", "remove", "another"]).unwrap_err();
    assert!(
        said.contains("Which files root has in place for another is not known"),
        "{said}"
    );
    assert_eq!(helper.acts(), []);
}

#[test]
fn files_of_root_s_that_the_home_has_no_record_of_can_be_taken_away() {
    let (person, helper, rule) = ready();
    let remove = ["vendor-apps", "remove", "example"];
    assert!(
        run(&person, &helper, &remove)
            .unwrap_err()
            .contains("example is not installed")
    );
    helper.has(Some(&rule));
    let said = run(&person, &helper, &remove).unwrap();
    assert!(
        said.contains("Its files in /opt/crowbar-check-example are still there"),
        "{said}"
    );
    assert_eq!(helper.acts(), [RootAct::system_files_remove("example")]);
}

#[test]
fn removing_files_the_home_has_no_record_of_says_what_stays_and_takes_the_data_when_asked() {
    let (person, helper, rule) = ready();
    helper.has(Some(&rule));
    std::fs::create_dir_all(person.at(".config/Example")).unwrap();
    std::fs::write(person.at(".config/Example/settings"), "mine").unwrap();
    let removed = json_of(&person, &helper, &["vendor-apps", "remove", "example", "--json"]);
    assert_eq!(removed["kept"][0]["path"], ".config/Example");
    assert_eq!(removed["holds"], "settings");
    assert_eq!(removed["trashed"], json!([]));

    let remove = ["vendor-apps", "remove", "example", "--trash", "--json"];
    *helper.says_no.lock().unwrap() = true;
    run(&person, &helper, &remove).unwrap_err();
    assert!(person.at(".config/Example/settings").exists());
    *helper.says_no.lock().unwrap() = false;
    let removed = json_of(&person, &helper, &remove);
    assert_eq!(removed["trashed"], json!([person.at(".config/Example")]));
    assert_eq!(removed["kept"], json!([]));
    assert!(!person.at(".config/Example").exists());
}

#[test]
fn root_s_files_go_whatever_the_recipe_or_the_home_s_record_says_of_them() {
    let (person, helper, rule) = ready();
    let remove = ["vendor-apps", "remove", "example"];
    let own = person.at(".config/crowbaros/recipes/example.toml");
    std::fs::create_dir_all(own.parent().unwrap()).unwrap();
    std::fs::copy(person.root.join("shipped/example.toml"), &own).unwrap();
    helper.has(Some(&rule));
    run(&person, &helper, &remove).unwrap();
    assert_eq!(helper.acts(), [RootAct::system_files_remove("example")]);

    save_own_recipe_without_system_files(&person, &rule);
    helper.has(None);
    run(&person, &helper, &["vendor-apps", "install", "example"]).unwrap();
    helper.has(Some(&rule));
    run(&person, &helper, &remove).unwrap();
    assert_eq!(helper.acts(), [RootAct::system_files_remove("example")]);
    assert_eq!(person.files_in_local(), [""; 0]);

    std::fs::remove_file(&own).unwrap();
    std::fs::remove_file(person.root.join("shipped/example.toml")).unwrap();
    std::fs::remove_file(person.root.join("system-files/example.json")).unwrap();
    run(&person, &helper, &remove).unwrap();
    assert_eq!(helper.acts(), [RootAct::system_files_remove("example")]);
}

#[test]
fn an_app_whose_files_are_gone_is_updated_only_by_name_and_then_told_to_install_it_again() {
    let (person, helper, _) = ready();
    run(&person, &helper, &["vendor-apps", "install", "example"]).unwrap();
    helper.acts();
    publish(&person, "1.1");
    let checked = json_of(&person, &helper, &["vendor-apps", "check", "--json"]);
    assert_eq!(checked["results"], json!([]));
    run(&person, &helper, &["vendor-apps", "update"]).unwrap();
    assert_eq!(helper.acts(), []);

    let why = "Root has none of its files in place, as after a snapshot is restored. Install it again, or remove it.";
    let checked = json_of(&person, &helper, &["vendor-apps", "check", "example", "--json"]);
    let app = &checked["results"][0];
    assert_eq!((&app["status"], &app["message"]), (&json!("failed"), &json!(why)));
    let said = run(&person, &helper, &["vendor-apps", "update", "example"]).unwrap_err();
    assert!(said.contains(why), "{said}");
    assert_eq!(helper.acts(), []);
    run(&person, &helper, &["vendor-apps", "install", "example"]).unwrap();
    assert_eq!(helper.acts().len(), 1);
}

#[test]
fn an_update_comes_when_crowbaros_lists_another_release_or_root_holds_another_one() {
    let (person, helper, first) = ready();
    run(&person, &helper, &["vendor-apps", "install", "example"]).unwrap();
    helper.acts();
    let check = || {
        let checked = json_of(&person, &helper, &["vendor-apps", "check", "--json"]);
        checked["results"][0]["status"].as_str().unwrap().to_string()
    };
    helper.has(Some(&first));
    assert_eq!(check(), "up_to_date");
    let second = publish(&person, "1.1");
    let checked = json_of(&person, &helper, &["vendor-apps", "check", "--json"]);
    let bytes: u64 = second.release.packages.values().map(|package| package.bytes).sum();
    assert_eq!(checked["results"][0]["download"], bytes);
    assert_eq!(check(), "available");
    run(&person, &helper, &["vendor-apps", "update"]).unwrap();
    assert_eq!(helper.acts().len(), 1);
    helper.has(Some(&second));
    assert_eq!(check(), "up_to_date");
    helper.has(Some(&first));
    assert_eq!(check(), "available", "a restored snapshot brought the first back");
}

#[test]
fn an_update_of_everything_leaves_an_app_with_system_files_to_an_update_of_its_own() {
    let (person, helper, first) = ready();
    run(&person, &helper, &["vendor-apps", "install", "example"]).unwrap();
    helper.acts();
    helper.has(Some(&first));
    let second = publish(&person, "1.1");
    let programs = person.root.join("programs");
    std::fs::create_dir(&programs).unwrap();
    std::os::unix::fs::symlink("/usr/bin/true", programs.join("xbps-query")).unwrap();
    let path = PathBuf::from(format!("{}:/usr/bin:/bin", programs.display()));
    let software = |args: &[&str]| {
        let env = [("CROWBAR_ROOT_HELPER_SOCKET", helper.socket.as_path()), ("PATH", &path)];
        let out = person.run_with(args, &env);
        assert!(out.status.success(), "{}", Person::said(&out));
        String::from_utf8(out.stdout).unwrap()
    };
    let report: Value = serde_json::from_str(&software(&["software", "update-everything", "--json"])).unwrap();
    let result = &report["job"]["result"];
    assert_eq!(
        (&result["outcome"], &result["failed"]),
        (&json!("nothing_to_do"), &json!([]))
    );
    let why = "Only root can change its files, so update it on its own.";
    let bytes: u64 = second.release.packages.values().map(|package| package.bytes).sum();
    let alone = json!([{
        "name": "example", "label": "Example", "status": "available", "release": "1.1",
        "message": why, "download": bytes,
    }]);
    assert_eq!(result["alone"], alone);
    assert_eq!(helper.acts(), []);
    let told = software(&["software", "progress"]);
    let line = format!("Not in an update of everything: Example: {why} Run: crowbar vendor-apps update example");
    assert_eq!(told.trim(), format!("Everything else is up to date.\n{line}"));
    run(&person, &helper, &["vendor-apps", "update", "example"]).unwrap();
    assert_eq!(helper.acts().len(), 1);
    let report: Value = serde_json::from_str(&software(&["software", "progress", "--json"])).unwrap();
    let result = &report["job"]["result"];
    let updated = json!([{"kind": "app", "name": "example", "label": "Example", "to": "1.1"}]);
    assert_eq!((&result["alone"], &result["updated"]), (&Value::Null, &updated));
    let told = software(&["software", "progress"]);
    assert!(!told.contains("vendor-apps update"), "{told}");
}

#[test]
fn an_update_says_that_what_an_app_with_system_files_left_running_ends_with_a_restart() {
    let (person, helper, first) = ready();
    run(&person, &helper, &["vendor-apps", "install", "example"]).unwrap();
    helper.has(Some(&first));
    let update = || run(&person, &helper, &["vendor-apps", "update", "example"]).unwrap();
    publish(&person, "1.1");
    let said = update();
    assert!(!said.contains(A_PART_IS_OLD), "{said}");

    publish(&person, "1.2");
    let _left = Daemon::start_under(&person.at(".config/Example"));
    let said = update();
    assert!(
        said.lines()
            .any(|line| line.strip_suffix(A_PART_IS_OLD) == Some("example")),
        "{said}"
    );
    assert!(!said.contains(RUNS_ITS_OLD_VERSION), "{said}");
}

#[test]
fn an_install_that_stops_after_the_yes_says_that_root_s_files_are_there() {
    let (person, helper, _) = ready();
    std::fs::create_dir_all(person.at(".local/share/applications")).unwrap();
    std::fs::write(person.at(".local/share/applications/example.desktop"), "mine").unwrap();
    let said = run(&person, &helper, &["vendor-apps", "install", "example"]).unwrap_err();
    let where_they_are = "Its files are in /opt/crowbar-check-example. Install it again, or remove it";
    assert!(said.contains(where_they_are), "{said}");
    assert_eq!(helper.acts().len(), 1);
    assert_eq!(person.files_in_local(), [".local/share/applications/example.desktop"]);
}

#[test]
fn a_recipe_that_would_leave_root_s_files_behind_is_not_installed_over_them() {
    let (person, helper, rule) = ready();
    run(&person, &helper, &["vendor-apps", "install", "example"]).unwrap();
    helper.acts();
    helper.has(Some(&rule));
    save_own_recipe_without_system_files(&person, &rule);
    let said = run(&person, &helper, &["vendor-apps", "install", "example"]).unwrap_err();
    assert!(said.contains("has its files in /opt/crowbar-check-example"), "{said}");
    let shown = json_of(&person, &helper, &["vendor-apps", "show", "example", "--json"]);
    assert_eq!(shown["system"]["in_place"], "1.0");
    run(&person, &helper, &["vendor-apps", "remove", "example"]).unwrap();
    assert_eq!(helper.acts(), [RootAct::system_files_remove("example")]);
    run(&person, &helper, &["vendor-apps", "install", "example"]).unwrap();
}

#[test]
fn a_recipe_of_the_person_s_own_with_system_files_is_refused_everywhere() {
    let (person, helper, rule) = ready();
    let recipe = std::fs::read_to_string(person.root.join("shipped/example.toml")).unwrap();
    let input = json!({"name": "example", "toml": recipe}).to_string();
    let why = "only a recipe that comes with CrowbarOS can add files as root";
    let save = ["vendor-apps", "save", "--input", &input];
    let said = run(&person, &helper, &save).unwrap_err();
    assert!(said.contains(why), "{said}");
    assert!(!person.at(".config/crowbaros/recipes").exists());

    let own = person.at(".config/crowbaros/recipes/example.toml");
    std::fs::create_dir_all(own.parent().unwrap()).unwrap();
    std::fs::write(&own, &recipe).unwrap();
    for act in ["show", "install"] {
        let said = run(&person, &helper, &["vendor-apps", act, "example"]).unwrap_err();
        assert!(said.contains(why), "{act}: {said}");
    }
    assert_eq!(helper.acts(), []);

    std::fs::remove_file(&own).unwrap();
    run(&person, &helper, &["vendor-apps", "install", "example"]).unwrap();
    helper.acts();
    helper.has(Some(&rule));
    std::fs::write(&own, recipe).unwrap();
    for act in ["install", "update"] {
        let said = run(&person, &helper, &["vendor-apps", act, "example"]).unwrap_err();
        assert!(said.contains(why), "{act}: {said}");
    }
    let shown = json_of(&person, &helper, &["vendor-apps", "show", "example", "--json"]);
    let listed = json_of(&person, &helper, &["vendor-apps", "list", "--json"]);
    for told in [&shown["source"], &listed["apps"][0]["source"]] {
        assert_eq!(*told, "refused");
    }
    assert!(shown["recipe_error"].as_str().unwrap().contains(why), "{shown}");
    assert_eq!(helper.acts(), []);
}

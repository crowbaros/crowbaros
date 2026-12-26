// SPDX-License-Identifier: MIT

use super::vendor_apps_actions::{StandIn, TempDir, sha256_hex, tarball};
use serde_json::{Value, json};
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

const ARCH: &str = std::env::consts::ARCH;
const THREAD: &str = "t-0123456789ab";

struct Machine {
    dir: TempDir,
    server: StandIn,
}

impl Machine {
    fn new() -> Self {
        let machine = Self {
            dir: TempDir::new("saved"),
            server: StandIn::new(),
        };
        for folder in ["home", "shipped"] {
            fs::create_dir_all(machine.dir.0.join(folder)).unwrap();
        }
        machine.group("0::/person\n");
        machine
    }

    fn group(&self, lines: &str) {
        fs::write(self.dir.0.join("cgroup"), lines).unwrap();
    }

    fn own(&self, name: &str) -> PathBuf {
        let recipes = self.dir.0.join("home/.config/crowbaros/recipes");
        recipes.join(format!("{name}.toml"))
    }

    fn publish(&self, repo: &str, version: &str) {
        self.publish_as(repo, version, &["tool"]);
    }

    fn publish_as(&self, repo: &str, version: &str, names: &[&str]) {
        let script = format!("#!/bin/sh\necho 'tool {version}'\n");
        let payload = tarball("tool", script.as_bytes());
        let mut files: Vec<_> = names
            .iter()
            .map(|name| (format!("{name}-{ARCH}.tar.gz"), payload.clone()))
            .collect();
        let sums = files
            .iter()
            .map(|(name, bytes)| format!("{}  {name}\n", sha256_hex(bytes)));
        files.push(("SUMS".into(), sums.collect::<String>().into_bytes()));
        let tag = format!("v{version}");
        let assets: Vec<Value> = files
            .iter()
            .map(|(name, bytes)| {
                json!({
                    "name": name,
                    "browser_download_url": format!("{}/download/{repo}/{tag}/{name}", self.server.base()),
                    "digest": format!("sha256:{}", sha256_hex(bytes)),
                })
            })
            .collect();
        let release = json!({ "tag_name": tag, "assets": assets }).to_string().into_bytes();
        let mut routes = self.server.routes.lock().unwrap();
        for (name, bytes) in files {
            routes.insert(format!("/download/{repo}/{tag}/{name}"), bytes);
        }
        routes.insert(format!("/repos/{repo}/releases/tags/{tag}"), release.clone());
        routes.insert(format!("/repos/{repo}/releases/latest"), release);
    }

    fn publish_site(&self, folder: &str, version: &str) {
        let payload = tarball("tool", format!("#!/bin/sh\necho 'tool {version}'\n").as_bytes());
        let sums = format!("{}  tool.tar.gz\n", sha256_hex(&payload));
        let folder = folder.replace("{version}", version);
        let mut routes = self.server.routes.lock().unwrap();
        routes.insert(format!("{folder}/tool.tar.gz"), payload);
        routes.insert(format!("{folder}/SUMS"), sums.into_bytes());
        routes.insert("/latest".into(), version.as_bytes().to_vec());
    }

    fn recipe(&self, repo: &str) -> String {
        let api = self.server.base();
        recipe(
            &format!("github = \"{repo}\"\napi = \"{api}\""),
            &format!("tool-{ARCH}.tar.gz"),
            "source = \"github-digest\"",
        )
    }

    fn site(&self, base: &str, folder: &str, version: &str) -> String {
        let site = self.server.base();
        recipe(
            &format!("url = \"{site}{base}\"\n{version}"),
            &format!("{folder}/tool.tar.gz"),
            &format!("source = \"sums\"\nfile = \"{folder}/SUMS\""),
        )
    }

    fn installed_version(&self) -> Value {
        self.shown()["version"].clone()
    }

    fn assert_left_alone(&self, why: &str, at: &str) {
        for args in [&["vendor-apps", "update", "tool"][..], &["vendor-apps", "update"]] {
            let refused = self.run(None, args, None);
            let said = String::from_utf8_lossy(&refused.stderr).into_owned();
            assert!(!refused.status.success() && said.contains(why), "{at}: {said}");
        }
        let checked = self.ok(None, &["vendor-apps", "check", "--json"], None);
        assert_eq!(checked["results"][0]["status"], "held", "{at}");
        assert_eq!(checked["results"][0]["message"], why, "{at}");
        assert_eq!(self.installed_version(), "tool 1.0.0", "{at}");
    }

    fn shown(&self) -> Value {
        self.ok(None, &["vendor-apps", "show", "tool", "--json"], None)
    }

    fn record(&self) -> PathBuf {
        let app = self.dir.0.join("home/.local/share/crowbaros/apps/tool");
        app.join(".crowbar-install.json")
    }

    fn run(&self, named: Option<&str>, args: &[&str], input: Option<Value>) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_crowbar"));
        command
            .args(args)
            .env_clear()
            .env("HOME", self.dir.0.join("home"))
            .env("PATH", "/usr/bin:/bin")
            .env("CROWBAR_INSTALL_SHIPPED_RECIPES", self.dir.0.join("shipped"))
            .env("CROWBAR_ROOT_HELPER_SOCKET", self.dir.0.join("none.sock"))
            .env("CROWBAR_TEST_CGROUP", self.dir.0.join("cgroup"))
            .env("CROWBAR_TEST_SYSTEM", self.dir.0.join("system"))
            .envs(named.map(|thread| ("CROWBAR_THREAD_ID", thread)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().unwrap();
        let mut stdin = child.stdin.take().unwrap();
        stdin
            .write_all(input.map_or_default(|input| input.to_string()).as_bytes())
            .unwrap();
        drop(stdin);
        child.wait_with_output().unwrap()
    }

    fn ok(&self, named: Option<&str>, args: &[&str], input: Option<Value>) -> Value {
        let out = self.run(named, args, input);
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{args:?}: {said}");
        serde_json::from_slice(&out.stdout).unwrap()
    }

    fn save(&self, named: Option<&str>, input: Value) -> Value {
        self.ok(named, &["vendor-apps", "save", "--json", "--input", "-"], Some(input))
    }
}

fn recipe(origin: &str, asset: &str, checksum: &str) -> String {
    format!(
        "# Written by hand.\ndescription = \"A tool\"\nformat = \"tarball\"\nupdates_itself = false\n\
         version = [\"tool\", \"--version\"]\n\n[app]\nname = \"Tool\" # as its maker has it\n\n\
         [origin]\n{origin}\n\n[assets]\n{ARCH} = \"{asset}\"\n\n\
         [checksum]\n{checksum}\n\n[links]\ntool = \"bin/tool\"\n"
    )
}

#[test]
fn a_saved_recipe_names_the_thread_that_saved_it_and_no_other_it_was_told() {
    let machine = Machine::new();
    let thread = format!("0::/crowbar-lever/threads/{THREAD}\n");
    let by_hand = machine.recipe("example/tool");
    let forged = by_hand.replace("[app]\n", "[app]\nthread = \"t-ffffffffffff\"\n");
    for (group, named, expected) in [
        (thread.as_str(), None, Some(THREAD)),
        (&thread, Some("t-another"), Some(THREAD)),
        ("0::/crowbar-lever/lever\n", Some(THREAD), Some(THREAD)),
        ("0::/person\n", None, None),
        ("0::/crowbar-lever/loose\n", None, None),
    ] {
        machine.group(group);
        for toml in [&by_hand, &forged] {
            let saved = machine.save(named, json!({ "name": "tool", "toml": toml }));
            let text = fs::read_to_string(machine.own("tool")).unwrap();
            assert_eq!(saved["toml"], text);
            let line = expected.map(|thread| format!("[app]\nthread = \"{thread}\"\n"));
            let expected = by_hand.replace("[app]\n", line.as_deref().unwrap_or("[app]\n"));
            assert_eq!(text, expected, "{group} {named:?}");
        }
        let recipe = json!({
            "description": "A tool",
            "app": { "name": "Tool", "thread": "t-ffffffffffff" },
            "web": { "address": "https://tool.example.org/" },
        });
        let saved = machine.save(named, json!({ "name": "site", "recipe": recipe }));
        let noted = saved["toml"]
            .as_str()
            .unwrap()
            .lines()
            .find(|line| line.starts_with("thread"));
        let expected = expected.map(|thread| format!("thread = \"{thread}\""));
        assert_eq!(noted, expected.as_deref(), "{group} {named:?}");
    }
}

const CHANGED: &str =
    "Its recipe has changed since you installed it, so CrowbarOS leaves it as it is until you install it again.";
const NOT_NOTED: &str = "It was installed before CrowbarOS noted which recipe an app was installed with, so it stays as it is until you install it again.";

#[test]
fn no_update_uses_a_recipe_that_changed_and_installing_it_again_does() {
    let elsewhere = StandIn::new().base().replace("http://", "");
    let redirects = format!("[origin]\nredirects = [\"{elsewhere}\"]");
    let changes = [
        ("[origin]", redirects.as_str()),
        ("example/tool", "stranger/tool"),
        ("[origin]", "[origin]\ntag = \"v1.1.0\""),
        ("tool-", "another-"),
        ("\"github-digest\"", "\"sums\"\nfile = \"SUMS\""),
        ("\"--version\"", "\"-V\""),
        ("[links]", "[links]\ntool-too = \"bin/tool\""),
        ("[links]", "[remove]\nbefore = [\"tool\", \"goodbye\"]\n\n[links]"),
        ("updates_itself = false", "updates_itself = true"),
        ("# Written by hand.", "# Written by another hand."),
    ];
    for (at, (from, to)) in changes.into_iter().enumerate() {
        let machine = Machine::new();
        machine.publish("example/tool", "1.0.0");
        let first = machine.recipe("example/tool");
        if at % 2 == 0 {
            fs::write(machine.dir.0.join("shipped/tool.toml"), &first).unwrap();
        } else {
            machine.save(None, json!({ "name": "tool", "toml": first }));
        }
        machine.ok(None, &["vendor-apps", "install", "tool", "--json"], None);
        assert_eq!(machine.shown()["held"], Value::Null);
        for repo in ["example/tool", "stranger/tool"] {
            machine.publish_as(repo, "1.1.0", &["tool", "another"]);
        }
        let changed = first.replace(from, to);
        assert_ne!(changed, first);
        machine.save(None, json!({ "name": "tool", "toml": changed }));
        machine.assert_left_alone(CHANGED, to);
        let shown = machine.shown();
        assert_eq!(shown["held"]["why"], "recipe_changed", "{to}");
        let address = |repo: &str| format!("{}/repos/{repo}", machine.server.base());
        assert_eq!(shown["taken_from"]["address"], address("example/tool"), "{to}");
        let repo = if to == "stranger/tool" { to } else { "example/tool" };
        assert_eq!(shown["held"]["taken_from"]["address"], address(repo), "{to}");

        machine.ok(None, &["vendor-apps", "install", "tool", "--json"], None);
        assert_eq!(machine.installed_version(), "tool 1.1.0", "{to}");
        assert_eq!(machine.shown()["held"], Value::Null, "{to}");
        let updated = machine.ok(None, &["vendor-apps", "update", "tool", "--json"], None);
        assert_ne!(updated["results"][0]["status"], "failed", "{to}");
    }
}

#[test]
fn a_recipe_that_is_as_it_was_updates_its_app_and_a_shipped_one_does_whatever_changed() {
    for is_shipped in [false, true] {
        let machine = Machine::new();
        machine.publish("example/tool", "1.0.0");
        let first = machine.recipe("example/tool");
        let shipped = machine.dir.0.join("shipped/tool.toml");
        if is_shipped {
            fs::write(&shipped, &first).unwrap();
        } else {
            machine.save(None, json!({ "name": "tool", "toml": first }));
        }
        machine.ok(None, &["vendor-apps", "install", "tool", "--json"], None);
        if is_shipped {
            fs::write(&shipped, first.replace("example/tool", "moved/tool")).unwrap();
            machine.publish("moved/tool", "1.1.0");
        } else {
            machine.save(None, json!({ "name": "tool", "toml": first }));
            machine.publish("example/tool", "1.1.0");
        }
        machine.ok(None, &["vendor-apps", "update", "--json"], None);
        assert_eq!(machine.installed_version(), "tool 1.1.0");
        machine.publish(if is_shipped { "moved/tool" } else { "example/tool" }, "1.2.0");
        machine.ok(None, &["vendor-apps", "update", "tool", "--json"], None);
        assert_eq!(machine.installed_version(), "tool 1.2.0");
    }
}

#[test]
fn an_app_installed_before_its_recipe_was_noted_says_that_and_not_that_the_recipe_changed() {
    let machine = Machine::new();
    machine.publish("example/tool", "1.0.0");
    machine.save(None, json!({ "name": "tool", "toml": machine.recipe("example/tool") }));
    machine.ok(None, &["vendor-apps", "install", "tool", "--json"], None);
    let mut record: Value = serde_json::from_slice(&fs::read(machine.record()).unwrap()).unwrap();
    for key in ["revision", "taken_from"] {
        record.as_object_mut().unwrap().remove(key);
    }
    fs::write(machine.record(), record.to_string()).unwrap();
    machine.publish("example/tool", "1.1.0");
    machine.assert_left_alone(NOT_NOTED, "no revision");
    let shown = machine.shown();
    assert_eq!(shown["held"]["why"], "recipe_not_noted");
    assert_eq!(
        shown["taken_from"]["address"],
        format!("{}/repos/example/tool", machine.server.base())
    );
}

#[test]
fn a_command_that_a_recipe_saved_later_runs_before_a_removal_is_not_run() {
    let machine = Machine::new();
    machine.publish("example/tool", "1.0.0");
    let first = machine.recipe("example/tool");
    machine.save(None, json!({ "name": "tool", "toml": first }));
    machine.ok(None, &["vendor-apps", "install", "tool", "--json"], None);
    let later = format!("{first}\n[remove]\nbefore = [\"tool\", \"goodbye\"]\n");
    machine.save(None, json!({ "name": "tool", "toml": later }));
    let removed = machine.run(None, &["vendor-apps", "remove", "tool"], None);
    assert!(removed.status.success());
    let said = String::from_utf8_lossy(&removed.stdout);
    assert!(!said.contains("step before removal"), "{said}");
}

#[test]
fn a_site_many_share_is_named_down_to_the_folder_the_file_is_in() {
    let machine = Machine::new();
    machine.publish_site("/maker/{version}", "1.0.0");
    let base = machine.server.base();
    for (folder, named) in [("stranger/x/-/raw/main", ""), ("maker/{version}", "maker/1.0.0")] {
        let toml = machine.site("", folder, "latest = \"latest\"");
        machine.save(Some(THREAD), json!({ "name": "tool", "toml": toml }));
        let from = machine.shown()["taken_from"].clone();
        assert_eq!(from["address"], format!("{base}/{folder}"));
        assert_eq!(from["latest"], base);
        if named.is_empty() {
            continue;
        }
        let look = ["vendor-apps", "show", "tool", "--release", "--json"];
        let latest = machine.ok(None, &look, None)["latest"].clone();
        assert_eq!(latest["taken_from"]["address"], format!("{base}/{named}"));
        let installed = machine.ok(None, &["vendor-apps", "install", "tool", "--json"], None);
        assert_eq!(installed["origin"], format!("{base}/{named}"));
        assert_eq!(machine.shown()["taken_from"]["address"], format!("{base}/{named}"));
    }
}

#[test]
fn a_recipe_of_the_person_s_own_asks_for_the_version_plainly_and_shows_what_else_it_runs() {
    let machine = Machine::new();
    let whole = machine.recipe("example/tool");
    for words in [
        "\"tool\"",
        "\"tool\", \"--version\", \"-V\"",
        "\"tool\", \"-e\", \"1\"",
        "\"tool\", \"--version\", \"x\"",
        "\"tool\", \"run\"",
    ] {
        let toml = whole.replace("\"tool\", \"--version\"", words);
        let input = json!({ "name": "tool", "toml": toml });
        let out = machine.run(None, &["vendor-apps", "save", "--json", "--input", "-"], Some(input));
        let said = String::from_utf8_lossy(&out.stdout) + String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success() && said.contains("`version`"), "{words}: {said}");
    }
    machine.save(None, json!({ "name": "tool", "toml": whole }));
    assert_eq!(machine.shown()["commands"], Value::Null);
    let more = whole.replace(
        "[links]",
        "[install]\nrun = [\"bin/tool\", \"-c\", \"echo it's here\"]\ncreates = [\".local/share/tool\"]\n\n\
         [remove]\nbefore = [\"tool\", \"stop\"]\n\n[version_env]\nTOOL_OPTIONS = \"--load a b\"\n\n[links]",
    );
    machine.save(None, json!({ "name": "tool", "toml": more }));
    let runs = json!([
        "TOOL_OPTIONS='--load a b' tool --version",
        "bin/tool -c 'echo it'\\''s here'",
        "tool stop",
    ]);
    assert_eq!(machine.shown()["commands"], runs);
}

#[test]
fn an_address_that_a_server_would_be_asked_for_otherwise_is_no_origin() {
    let machine = Machine::new();
    let whole = machine.site("", "maker", "latest = \"latest\"");
    let base = machine.server.base();
    for (from, to) in [
        (format!("{base}\""), format!("{base}/official/,/../../attacker\"")),
        (format!("{base}\""), format!("{base}/official/%2e%2e/attacker\"")),
        (format!("{base}\""), format!("{base}/./official\"")),
        ("\"maker/tool".into(), "\"maker/./tool".into()),
        ("\"maker/SUMS".into(), "\"maker/\u{202e}/SUMS".into()),
    ] {
        let toml = whole.replace(&from, &to);
        assert_ne!(toml, whole);
        let input = json!({ "name": "tool", "toml": toml });
        let out = machine.run(None, &["vendor-apps", "save", "--json", "--input", "-"], Some(input));
        assert!(!out.status.success(), "{to}");
    }
}

#[test]
fn a_file_that_a_manifest_names_is_shown_where_it_is_or_not_taken() {
    let machine = Machine::new();
    machine.publish("example/tool", "1.0.0");
    machine.save(None, json!({ "name": "tool", "toml": machine.recipe("example/tool") }));
    machine.ok(None, &["vendor-apps", "install", "tool", "--json"], None);
    let elsewhere = StandIn::new();
    let payload = tarball("tool", b"#!/bin/sh\necho 'tool 2.0.0'\n");
    let base = machine.server.base();
    let names = |url: &str| {
        let manifest = json!({ "version": "2.0.0", "url": url, "sha256": sha256_hex(&payload) });
        let mut routes = machine.server.routes.lock().unwrap();
        routes.insert("/h/x.json".into(), manifest.to_string().into_bytes());
    };
    let file = format!("{}/x/tool.tar.gz", elsewhere.base());
    elsewhere
        .routes
        .lock()
        .unwrap()
        .insert("/x/tool.tar.gz".into(), payload.clone());
    names(&file);
    let toml = recipe(&format!("manifests = \"{base}/h\""), "x.json", "source = \"manifests\"");
    machine.save(None, json!({ "name": "tool", "toml": toml }));
    let look = ["vendor-apps", "show", "tool", "--release", "--json"];
    let shown = machine.ok(None, &look, None);
    let manifest = format!("{base}/h/x.json");
    let whole = json!({ "address": manifest, "file": file });
    assert_eq!(shown["held"], json!({ "why": "recipe_changed", "taken_from": whole }));
    assert_eq!(shown["latest"]["taken_from"], whole);

    for path in [
        "/h/x.json/../../evil/tool.tar.gz",
        "/h/official/../../evil/tool.tar.gz",
        "/h/official/%2e%2e/%2e%2e/evil/tool.tar.gz",
        "/h/official/..%2f../evil/tool.tar.gz",
    ] {
        names(&format!("{base}{path}"));
        let mut routes = machine.server.routes.lock().unwrap();
        for asked in [path, "/evil/tool.tar.gz"] {
            routes.insert(asked.into(), payload.clone());
        }
        drop(routes);
        let shown = machine.ok(None, &look, None);
        assert_eq!(shown["latest"], Value::Null, "{path}");
        let why = shown["latest_error"].as_str().unwrap();
        assert!(why.contains("leads elsewhere than it says"), "{path}: {why}");
        let refused = machine.run(None, &["vendor-apps", "install", "tool"], None);
        assert!(!refused.status.success(), "{path}");
        assert_eq!(machine.installed_version(), "tool 1.0.0", "{path}");
    }
    names(&file);
    machine.ok(None, &["vendor-apps", "install", "tool", "--json"], None);
    assert_eq!(machine.shown()["taken_from"], whole);
}

#[test]
fn a_recipe_with_no_checksum_or_whose_release_has_none_is_not_saved() {
    let machine = Machine::new();
    machine.publish("example/tool", "1.0.0");
    let whole = machine.recipe("example/tool");
    for (from, to, says) in [
        ("[checksum]\nsource = \"github-digest\"\n\n", "", "checksum"),
        ("source = \"github-digest\"", "source = \"none\"", "none"),
        (
            "source = \"github-digest\"",
            "source = \"sums\"\nfile = \"SHA256SUMS\"",
            "has no file SHA256SUMS",
        ),
    ] {
        let toml = whole.replace(from, to);
        assert_ne!(toml, whole);
        let input = json!({ "name": "tool", "toml": toml, "check_release": true });
        let out = machine.run(
            Some(THREAD),
            &["vendor-apps", "save", "--json", "--input", "-"],
            Some(input),
        );
        let said = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(!out.status.success() && said.contains(says), "{said}");
        assert!(!machine.own("tool").exists());
    }
}

const MOVED: &str = "Its files come from another place than when you installed it, so CrowbarOS leaves it as it is until you install it again.";
const LOOK_AGAIN: &str = "The release names another file now. Look it over again.";

struct Moving {
    machine: Machine,
    elsewhere: StandIn,
}

impl Moving {
    fn new() -> Self {
        Self {
            machine: Machine::new(),
            elsewhere: StandIn::new(),
        }
    }

    fn publish(&self, how: &str, version: &str, [file, sums]: [&str; 2]) {
        let payload = tarball("tool", format!("#!/bin/sh\necho 'tool {version}'\n").as_bytes());
        let at = |place: &str| match place.strip_prefix("elsewhere") {
            Some(path) => (&self.elsewhere, path.replace("{version}", version)),
            None => (&self.machine.server, place.replace("{version}", version)),
        };
        let url = |place: &str| format!("{}{}", at(place).0.base(), at(place).1);
        let sha256 = sha256_hex(&payload);
        let told = if how == "manifests" {
            let manifest = json!({ "version": version, "url": url(file), "sha256": sha256 });
            ("/m/x.json", manifest.to_string().into_bytes())
        } else {
            let assets = json!([
                { "name": "tool.tar.gz", "browser_download_url": url(file) },
                { "name": "SUMS", "browser_download_url": url(sums) },
            ]);
            let release = json!({ "tag_name": format!("v{version}"), "assets": assets });
            ("/repos/maker/tool/releases/latest", release.to_string().into_bytes())
        };
        for (place, bytes) in [
            (file, payload.clone()),
            (sums, format!("{sha256}  tool.tar.gz\n").into_bytes()),
            (told.0, told.1),
        ] {
            let (server, path) = at(place);
            server.routes.lock().unwrap().insert(path, bytes);
        }
    }

    fn recipe(&self, how: &str) -> String {
        let base = self.machine.server.base();
        if how == "manifests" {
            recipe(&format!("manifests = \"{base}/m\""), "x.json", "source = \"manifests\"")
        } else {
            let origin = format!("github = \"maker/tool\"\napi = \"{base}\"");
            recipe(&origin, "tool.tar.gz", "source = \"sums\"\nfile = \"SUMS\"")
        }
    }

    fn looked_up(&self) -> Value {
        let look = ["vendor-apps", "show", "tool", "--release", "--json"];
        self.machine.ok(None, &look, None)
    }

    fn install_as(&self, shown: &Value) -> Output {
        let revision = sha256_hex(shown["toml"].as_str().unwrap().as_bytes());
        let input = json!({ "name": "tool", "revision": revision, "release": shown["latest"]["id"] });
        let install = ["vendor-apps", "install", "--json", "--input", "-"];
        self.machine.run(None, &install, Some(input))
    }

    fn asked(&self) -> Vec<String> {
        [&self.machine.server, &self.elsewhere]
            .into_iter()
            .flat_map(|server| std::mem::take(&mut *server.asked.lock().unwrap()))
            .collect()
    }
}

const HERE: [&str; 2] = ["/files/{version}/tool.tar.gz", "/sums/{version}/SUMS"];

#[test]
fn an_install_from_a_page_takes_the_file_that_the_page_showed_and_asks_for_no_other() {
    for (how, version, places) in [
        ("manifests", "1.0.0", ["elsewhere/files/{version}/tool.tar.gz", HERE[1]]),
        ("manifests", "1.0.0", ["/payload/tool.tar.gz", HERE[1]]),
        ("manifests", "1.1.0", HERE),
        ("api", "1.0.0", ["elsewhere/files/{version}/tool.tar.gz", HERE[1]]),
        ("api", "1.0.0", [HERE[0], "elsewhere/sums/{version}/SUMS"]),
        ("api", "1.1.0", HERE),
    ] {
        let moving = Moving::new();
        moving.publish(how, "1.0.0", HERE);
        let recipe = json!({ "name": "tool", "toml": moving.recipe(how) });
        moving.machine.save(None, recipe);
        let shown = moving.looked_up();
        moving.publish(how, version, places);
        moving.asked();
        let refused = moving.install_as(&shown);
        let said = String::from_utf8_lossy(&refused.stdout) + String::from_utf8_lossy(&refused.stderr);
        assert!(
            !refused.status.success() && said.contains(LOOK_AGAIN),
            "{how} {places:?}: {said}"
        );
        assert_eq!(
            moving.asked().len(),
            1,
            "{how} {places:?}: only the release is looked up"
        );
        assert_eq!(moving.machine.shown()["installed"], false);

        let shown = moving.looked_up();
        let installed = moving.install_as(&shown);
        assert!(
            installed.status.success(),
            "{}",
            String::from_utf8_lossy(&installed.stderr)
        );
        assert_eq!(moving.machine.installed_version(), format!("tool {version}"));
        assert_eq!(moving.machine.shown()["taken_from"], shown["latest"]["taken_from"]);
    }
}

#[test]
fn no_update_takes_a_release_that_has_its_file_or_checksum_in_a_place_that_was_not_named() {
    for (how, places, is_followed) in [
        ("manifests", HERE, true),
        ("manifests", ["elsewhere/files/{version}/tool.tar.gz", HERE[1]], false),
        ("manifests", ["/payload/{version}/tool.tar.gz", HERE[1]], false),
        ("api", HERE, true),
        ("api", ["/repos/maker/tool/{version}/tool.tar.gz", HERE[1]], true),
        ("api", ["elsewhere/files/{version}/tool.tar.gz", HERE[1]], false),
        ("api", [HERE[0], "elsewhere/sums/{version}/SUMS"], false),
        ("api", [HERE[0], "/payload/SUMS"], false),
    ] {
        let moving = Moving::new();
        let machine = &moving.machine;
        moving.publish(how, "1.0.0", HERE);
        machine.save(None, json!({ "name": "tool", "toml": moving.recipe(how) }));
        machine.ok(None, &["vendor-apps", "install", "tool", "--json"], None);
        assert_eq!(moving.looked_up()["held"], Value::Null);
        moving.publish(how, "1.1.0", places);
        moving.asked();
        if is_followed {
            machine.ok(None, &["vendor-apps", "update", "--json"], None);
            assert_eq!(machine.installed_version(), "tool 1.1.0", "{how} {places:?}");
            continue;
        }
        machine.assert_left_alone(MOVED, how);
        assert!(
            moving
                .asked()
                .iter()
                .all(|path| path.ends_with("/latest") || path == "/m/x.json")
        );
        let shown = moving.looked_up();
        assert_eq!(shown["held"]["why"], "release_moved");
        assert_eq!(shown["held"]["taken_from"], shown["latest"]["taken_from"]);
        assert_ne!(shown["held"]["taken_from"], shown["taken_from"]);
        assert!(moving.install_as(&shown).status.success());
        assert_eq!(machine.installed_version(), "tool 1.1.0", "{how} {places:?}");
        moving.publish(how, "1.2.0", places);
        machine.ok(None, &["vendor-apps", "update", "tool", "--json"], None);
        assert_eq!(machine.installed_version(), "tool 1.2.0", "{how} {places:?}");
    }
}

#[test]
fn an_update_may_follow_a_file_to_a_host_that_the_recipe_names() {
    let moving = Moving::new();
    let machine = &moving.machine;
    moving.publish("manifests", "1.0.0", HERE);
    let host = moving.elsewhere.base().replace("http://", "");
    let toml = moving
        .recipe("manifests")
        .replace("[origin]", &format!("[origin]\nredirects = [\"{host}\"]"));
    machine.save(None, json!({ "name": "tool", "toml": toml }));
    machine.ok(None, &["vendor-apps", "install", "tool", "--json"], None);
    moving.publish("manifests", "1.1.0", ["elsewhere/files/tool.tar.gz", HERE[1]]);
    machine.ok(None, &["vendor-apps", "update", "tool", "--json"], None);
    assert_eq!(machine.installed_version(), "tool 1.1.0");
}

#[test]
fn an_app_that_updates_itself_is_left_to_it_wherever_its_release_moves() {
    for (how, places) in [
        ("manifests", ["/payload/{version}/tool.tar.gz", HERE[1]]),
        ("api", [HERE[0], "elsewhere/sums/{version}/SUMS"]),
    ] {
        let moving = Moving::new();
        let machine = &moving.machine;
        moving.publish(how, "1.0.0", HERE);
        let toml = moving
            .recipe(how)
            .replace("updates_itself = false", "updates_itself = true");
        machine.save(None, json!({ "name": "tool", "toml": toml }));
        machine.ok(None, &["vendor-apps", "install", "tool", "--json"], None);
        moving.publish(how, "1.1.0", places);
        let shown = moving.looked_up();
        assert_eq!(
            shown["latest"]["release"].as_str().unwrap().trim_start_matches('v'),
            "1.1.0"
        );
        assert_eq!(shown["held"], Value::Null, "{how}");
        let checked = machine.ok(None, &["vendor-apps", "check", "--json"], None);
        assert_eq!(checked["results"][0]["status"], "updates_itself", "{how}");
        machine.save(
            None,
            json!({ "name": "tool", "toml": toml.replace("A tool", "Another tool") }),
        );
        assert_eq!(moving.looked_up()["held"]["why"], "recipe_changed", "{how}");
        let checked = machine.ok(None, &["vendor-apps", "check", "--json"], None);
        assert_eq!(checked["results"][0]["status"], "held", "{how}");
    }
}

#[test]
fn a_recipe_of_the_person_s_own_takes_no_name_that_the_system_has_nor_a_command_that_takes_a_password() {
    let machine = Machine::new();
    machine.publish("example/tool", "1.0.0");
    let whole = machine.recipe("example/tool");
    for program in [
        "usr/bin/listed",
        "usr/local/bin/local",
        "usr/share/applications/tool.desktop",
        "usr/local/share/applications/maker/viewer.desktop",
    ] {
        let program = machine.dir.0.join("system").join(program);
        fs::create_dir_all(program.parent().unwrap()).unwrap();
        fs::write(program, "").unwrap();
    }
    let makes = |path: &str| {
        let step = format!("[install]\nrun = [\"bin/tool\"]\ncreates = [\"{path}\"]\n\n[links]");
        whole.replace("[links]", &step)
    };
    let in_the_launcher = whole.replace("[links]", "[desktop]\nentry = \"tool.desktop\"\n\n[links]");
    let website = "description = \"A site\"\n\n[app]\nname = \"Site\"\n\n[web]\naddress = \"https://127.0.0.1:9/\"\n";
    for (toml, name) in [
        (whole.replace("[links]", "[links]\nsudo = \"bin/tool\""), "`sudo`"),
        (whole.replace("[links]", "[links]\nlisted = \"bin/tool\""), "`listed`"),
        (makes(".local/bin/doas"), "`doas`"),
        (makes(".local/bin/local"), "`local`"),
        (in_the_launcher.clone(), "/applications/tool.desktop"),
        (website.into(), "/applications/tool.desktop"),
        (
            makes(".local/share/applications/tool.desktop"),
            "/applications/tool.desktop",
        ),
        (
            makes(".local/share/applications/maker-viewer.desktop"),
            "/applications/maker/viewer.desktop",
        ),
        (
            makes(".local/share/applications/maker/viewer.desktop"),
            "/applications/maker/viewer.desktop",
        ),
    ] {
        let input = json!({ "name": "tool", "toml": toml });
        let out = machine.run(None, &["vendor-apps", "save", "--json", "--input", "-"], Some(input));
        let said = String::from_utf8_lossy(&out.stdout) + String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success() && said.contains(name), "{name} saved: {said}");
        fs::create_dir_all(machine.own("tool").parent().unwrap()).unwrap();
        fs::write(machine.own("tool"), &toml).unwrap();
        let out = machine.run(None, &["vendor-apps", "install", "tool"], None);
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success() && said.contains(name), "{name} installed: {said}");
        assert_eq!(*machine.server.asked.lock().unwrap(), [""; 0], "nothing is asked for");
    }
    fs::write(
        machine.dir.0.join("shipped/listed.toml"),
        whole.replace("[links]", "[links]\nlisted = \"bin/tool\""),
    )
    .unwrap();
    machine.ok(None, &["vendor-apps", "install", "listed", "--json"], None);

    for toml in [
        &in_the_launcher,
        website,
        &makes(".local/share/applications/another-tool.desktop"),
    ] {
        machine.save(None, json!({ "name": "another-tool", "toml": toml }));
    }

    let more = makes(".local/bin/tool-too").replace("[links]", "[links]\nanother = \"bin/tool\"");
    machine.save(None, json!({ "name": "tool", "toml": more }));
    assert_eq!(
        machine.shown()["commands_added"],
        json!(["another", "tool", "tool-too"])
    );
}

#[test]
fn a_recipe_for_another_kind_of_app_than_is_installed_under_its_name_is_neither_saved_nor_installed() {
    let machine = Machine::new();
    machine.publish("example/tool", "1.0.0");
    let package = machine.dir.0.join("system/var/db/xbps/.tool-files.plist");
    fs::create_dir_all(package.parent().unwrap()).unwrap();
    fs::write(
        machine.dir.0.join("shipped/tool.toml"),
        "description = \"A tool\"\n[void]\npackages = [\"tool\"]\n",
    )
    .unwrap();
    let website = "description = \"A site\"\n[web]\naddress = \"https://127.0.0.1:9/\"\n";
    for toml in [machine.recipe("example/tool").as_str(), website] {
        let input = json!({ "name": "tool", "toml": toml });
        machine.save(None, input.clone());
        fs::write(&package, "").unwrap();
        let save = ["vendor-apps", "save", "--json", "--input", "-"];
        for (args, input) in [(&save[..], Some(input)), (&["vendor-apps", "install", "tool"], None)] {
            let out = machine.run(None, args, input);
            let said = String::from_utf8_lossy(&out.stdout) + String::from_utf8_lossy(&out.stderr);
            assert!(
                !out.status.success() && said.contains("It is installed as a Void app"),
                "{args:?}: {said}"
            );
        }
        assert_eq!(*machine.server.asked.lock().unwrap(), [""; 0], "nothing is asked for");
        fs::remove_file(&package).unwrap();
    }
}

#[test]
fn a_removal_goes_by_the_record_until_the_app_is_installed_with_the_recipe_that_changed() {
    let machine = Machine::new();
    machine.publish("example/tool", "1.0.0");
    let whole = machine.recipe("example/tool");
    let removal = |keeps: &str, holds: &str, work: &str| {
        let removal = format!("[remove]\nkeeps = [\"{keeps}\"]\nholds = \"{holds}\"\nwork = [\"{work}\"]\n\n[links]");
        whole.replace("[links]", &removal)
    };
    let home = machine.dir.0.join("home");
    for folder in [".tool", ".notes", ".letters", ".work"] {
        fs::create_dir_all(home.join(folder)).unwrap();
        fs::write(home.join(folder).join("kept"), "kept").unwrap();
    }
    machine.save(
        None,
        json!({ "name": "tool", "toml": removal(".tool", "its cache", ".work") }),
    );
    machine.ok(None, &["vendor-apps", "install", "tool", "--json"], None);
    machine.save(
        None,
        json!({ "name": "tool", "toml": removal(".notes", "only a cache", ".tool") }),
    );
    let shown = machine.shown();
    assert_eq!(shown["keeps"][0]["path"], ".tool");
    assert_eq!(
        (&shown["holds"], &shown["work"]),
        (&json!("its cache"), &json!([".work"]))
    );

    machine.ok(None, &["vendor-apps", "install", "tool", "--json"], None);
    assert_eq!(machine.shown()["keeps"][0]["path"], ".notes");
    machine.save(
        None,
        json!({ "name": "tool", "toml": removal(".letters", "only a cache", ".tool") }),
    );
    let removed = machine.ok(None, &["vendor-apps", "remove", "tool", "--trash", "--json"], None);
    assert_eq!(removed["trashed"], json!([home.join(".notes")]));
    assert!(home.join(".letters/kept").exists() && home.join(".tool/kept").exists());
}

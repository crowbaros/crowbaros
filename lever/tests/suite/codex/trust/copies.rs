//! Codex trusts folders one by one, so a delegate's copy is a folder it was
//! never told of. Lever gives it the trust of the project the copy came from.

use super::*;
use std::fs;

const RULES: &str = r#"prefix_rule(pattern=["mkdir"], decision="forbidden")
prefix_rule(pattern=["touch"], decision="allow")
"#;

const HOOKS: &str = r#"{"hooks":{"PreToolUse":[{"matcher":".*","hooks":[
{"type":"command","command":"if grep -q guarded; then echo no >&2; exit 2; fi"}]}]}}"#;
const REVIEWED: &str = "sha256:3805f8a488416c221889725b5d313a26683e4bce931fe92c8223ade5bb790c12";

struct Source {
    name: &'static str,
    folder: PathBuf,
    followed: bool,
}

fn list(home: &Path, folder: &Path, level: &str) {
    let folder = folder.to_str().unwrap();
    for (file, line) in [
        (level, folder.to_owned()),
        (
            "config.toml",
            format!("[projects.\"{folder}\"]\ntrust_level = \"{level}\""),
        ),
    ] {
        let file = home.join(file);
        let before = fs::read_to_string(&file).unwrap_or_default();
        fs::write(file, format!("{before}{line}\n")).unwrap();
    }
}

fn person_settings(home: &Path) -> Vec<Option<String>> {
    ["config.toml", "trusted", "untrusted"]
        .map(|file| fs::read_to_string(home.join(file)).ok())
        .into()
}

fn with_settings(folder: &Path) {
    fs::create_dir_all(folder.join(".codex/rules")).unwrap();
    fs::write(folder.join(".codex/config.toml"), "web_search = \"disabled\"\n").unwrap();
    fs::write(folder.join(".codex/rules/default.rules"), RULES).unwrap();
    fs::write(folder.join(".codex/hooks.json"), HOOKS).unwrap();
}

fn review(home: &Path, folder: &Path) {
    let hook = folder.join(".codex/hooks.json:pre_tool_use:0:0");
    let hook = hook.to_str().unwrap();
    fs::write(
        home.join("reviewed-hooks"),
        json!({hook:{"trusted_hash":REVIEWED}}).to_string(),
    )
    .unwrap();
    let settings = home.join("config.toml");
    let before = fs::read_to_string(&settings).unwrap_or_default();
    let state = format!("[hooks.state.\"{hook}\"]\ntrusted_hash = \"{REVIEWED}\"\n");
    fs::write(settings, before + &state).unwrap();
}

fn sources(dir: &Path, home: &Path) -> Vec<Source> {
    let mut sources = Vec::new();
    for (name, level) in [
        ("trusted", Some("trusted")),
        ("untrusted", Some("untrusted")),
        ("unlisted", None),
    ] {
        let folder = fresh_repository(dir, name);
        with_settings(&folder);
        if let Some(level) = level {
            list(home, &folder, level);
        }
        sources.push(Source {
            name,
            folder,
            followed: level == Some("trusted"),
        });
    }
    for (name, main, followed) in [
        ("beside-trusted", "trusted", true),
        ("beside-untrusted", "untrusted", false),
    ] {
        let main = dir.join(main);
        let folder = dir.join(name);
        git(&main, &["commit", "--allow-empty", "-m", "first"]);
        git(&main, &["worktree", "add", folder.to_str().unwrap()]);
        with_settings(&folder);
        sources.push(Source { name, folder, followed });
    }
    sources
}

fn person(lever: &RunningLever) -> UnixStream {
    let peer = handshake(&lever.person);
    peer.set_read_timeout(Some(real_client::PATIENCE)).unwrap();
    peer
}

fn copy_of(peer: &mut UnixStream, folder: &Path) -> PathBuf {
    let project = call(peer, json!({"op":"open-project","path":folder}))["project"].clone();
    let copy = call(peer, json!({"op":"create-project-copy","project":project,"key":"work"}));
    assert_eq!(copy["reply"], "project-copy", "{copy}");
    let path = PathBuf::from(copy["copy"]["working"]["path"].as_str().unwrap());
    assert_eq!(
        fs::read_to_string(path.join(".codex/rules/default.rules")).unwrap(),
        RULES
    );
    path
}

fn given_to_delegates(lever: &RunningLever) {
    let db = rusqlite::Connection::open(lever.database()).unwrap();
    db.execute(
        "UPDATE project_copies SET details=json_set(details,'$.from',json_array(json_extract(details,'$.source')))",
        [],
    )
    .unwrap();
}

fn sent(peer: &mut UnixStream, request: Value) -> String {
    let sent = call(peer, request);
    assert_eq!(sent["reply"], "sent", "{sent}");
    let thread = sent["thread"].as_str().unwrap().to_owned();
    ends_well(peer, &thread, sent["turn"].as_u64().unwrap(), "workspace-write");
    thread
}

fn tries_the_rules(peer: &mut UnixStream, mut request: Value, copy: &Path, source: &Source, step: &str) -> String {
    request["text"] = json!(format!(
        "Run {}",
        json!([format!("mkdir {step}"), format!("touch .git/{step}")])
    ));
    let thread = sent(peer, request);
    let record = resume(peer, &thread);
    let allowed = copy.join(".git").join(step).exists();
    assert_eq!(allowed, source.followed, "{} {step} {record}", source.name);
    if source.followed {
        assert!(!copy.join(step).exists(), "{} {step} {record}", source.name);
    }
    thread
}

fn first_turn_ended(peer: &mut UnixStream, thread: &str) -> Value {
    crate::common::wait_within(real_client::PATIENCE, "the turn to end", || {
        resume(peer, thread)["turns"][0]["state"] != "working"
    });
    let record = resume(peer, thread);
    assert_eq!(record["turns"][0]["state"], "done", "{record}");
    record
}

fn reads_by_the_same_rules(peer: &mut UnixStream, tried: &Tried<'_>, parent: &str, copy: &Path, source: &Source) {
    let query = json!({"op":"delegate-targets","thread":parent,"instance":tried.id});
    let targets = call(peer, query);
    let offered = targets["targets"][0]["models"].as_array().unwrap();
    let effort = &offered.iter().find(|offer| offer["id"] == tried.model).unwrap()["efforts"][0];
    let receipt = call(
        peer,
        json!({"op":"delegate","thread":parent,"turn":1,"key":"read","assignments":[
            {"instance":tried.id,"model":tried.model,"effort":effort,"access":"commands",
             "brief":"Run [\"touch .git/read\"]"}]}),
    );
    assert_eq!(receipt["reply"], "delegated", "{receipt}");
    let child = receipt["tasks"][0]["child"].as_str().unwrap();
    let record = first_turn_ended(peer, child);
    let allowed = copy.join(".git/read").exists();
    assert_eq!(allowed, source.followed, "{} {record}", source.name);
}

fn a_delegates_copy_has_the_trust_of_its_project(dir: &Path, tried: &Tried<'_>, instance: Value) {
    let home = PathBuf::from(instance["config_dir"].as_str().unwrap());
    let sources = sources(dir, &home);
    let settings = person_settings(&home);
    let start = || start_with_instances(dir, vec![instance.clone()]);
    let mut lever = start();
    let mut peer = person(&lever);
    let copies: Vec<PathBuf> = sources
        .iter()
        .map(|source| copy_of(&mut peer, &source.folder))
        .collect();
    lever.kill_and_wait();
    given_to_delegates(&lever);

    let mut lever = start();
    let mut peer = person(&lever);
    let mut threads = Vec::new();
    for (copy, source) in copies.iter().zip(&sources) {
        let modes = [&source.folder, copy].map(|folder| {
            let models = call(&mut peer, json!({"op":"models","instance":tried.id,"cwd":folder}));
            assert_eq!(models["reply"], "models", "{models}");
            models["modes"].clone()
        });
        assert!(modes[0].is_array() && modes[0] == modes[1], "{} {modes:?}", source.name);
        let fresh = json!({"op":"send","instance":tried.id,"model":tried.model,"cwd":copy,
            "mode":"workspace-write","text":"Look"});
        let forked = sent(&mut peer, fresh.clone());
        let resumed = tries_the_rules(&mut peer, fresh, copy, source, "started");
        reads_by_the_same_rules(&mut peer, tried, &resumed, copy, source);
        threads.push((forked, resumed));
    }
    lever.kill_and_wait();
    for (_, resumed) in &threads {
        crate::common::wait_within(real_client::PATIENCE, "Codex to let go of its session", || {
            real_client::processes_of(resumed).is_empty()
        });
    }

    let lever = start();
    let mut peer = person(&lever);
    for ((copy, source), (forked, resumed)) in copies.iter().zip(&sources).zip(&threads) {
        tries_the_rules(
            &mut peer,
            json!({"op":"send","thread":resumed}),
            copy,
            source,
            "resumed",
        );
        let fork = call(
            &mut peer,
            json!({"op":"fork-thread","thread":forked,"key":source.name,"point":{"turn":1,"message":"reply"}}),
        );
        assert_eq!(fork["reply"], "forked", "{fork}");
        let request = json!({"op":"send","thread":fork["thread"]});
        let fork = tries_the_rules(&mut peer, request, copy, source, "forked");
        assert_eq!(resume(&mut peer, &fork)["fork"]["native"], true);
    }
    assert_eq!(person_settings(&home), settings);
}

fn a_reviewed_hook_guards_the_copy(dir: &Path, tried: &Tried<'_>, instance: Value) {
    let home = PathBuf::from(instance["config_dir"].as_str().unwrap());
    let sources = sources(dir, &home);
    let start = || start_with_instances(dir, vec![instance.clone()]);
    let mut lever = start();
    let mut peer = person(&lever);
    let copies = sources
        .iter()
        .filter(|source| source.followed)
        .map(|source| copy_of(&mut peer, &source.folder));
    let copies: Vec<PathBuf> = copies.collect();
    assert_eq!(copies.len(), 2);
    lever.kill_and_wait();
    given_to_delegates(&lever);
    for reviewed in [false, true] {
        if reviewed {
            review(&home, &dir.join("trusted"));
        }
        let settings = person_settings(&home);
        let mut lever = start();
        let mut peer = person(&lever);
        for copy in &copies {
            let (guarded, other) = (format!("guarded-{reviewed}"), format!("open-{reviewed}"));
            let commands = json!([format!("touch .git/{guarded}"), format!("touch .git/{other}")]);
            let request = json!({"op":"send","instance":tried.id,"model":tried.model,"cwd":copy,
                "mode":"workspace-write","text":format!("Run {commands}")});
            let thread = sent(&mut peer, request);
            let record = resume(&mut peer, &thread);
            assert!(copy.join(".git").join(other).exists(), "{record}");
            assert_eq!(copy.join(".git").join(guarded).exists(), !reviewed, "{record}");
        }
        assert_eq!(person_settings(&home), settings);
        lever.kill_and_wait();
    }
}

fn a_launch_there_takes_the_projects_own_access(dir: &Path, tried: &Tried<'_>, instance: Value) {
    let home = PathBuf::from(instance["config_dir"].as_str().unwrap());
    let folder = fresh_repository(dir, "trusted");
    with_settings(&folder);
    list(&home, &folder, "trusted");
    let start = || start_with_instances(dir, vec![instance.clone()]);
    let mut lever = start();
    let mut peer = person(&lever);
    let copy = copy_of(&mut peer, &folder);
    lever.kill_and_wait();
    given_to_delegates(&lever);
    let lever = start();
    let mut peer = person(&lever);
    let models = call(&mut peer, json!({"op":"models","instance":tried.id,"cwd":folder}));
    let project = call(&mut peer, json!({"op":"open-project","path":folder}))["project"].clone();
    let launched = call(
        &mut peer,
        json!({"op":"launch-thread","project":project,"request_id":"there","instance":tried.id,
            "model":tried.model,"workspace":{"type":"existing_copy","path":copy},"message":"Look"}),
    );
    assert_eq!(launched["reply"], "thread-launched", "{launched}");
    assert_eq!(models["modes"][0]["id"], "workspace-write", "{models}");
    let record = first_turn_ended(&mut peer, launched["thread_id"].as_str().unwrap());
    assert_eq!(record["mode"], "workspace-write", "{record}");
}

fn a_persons_copy_is_a_folder_of_its_own(dir: &Path, tried: &Tried<'_>, instance: Value) {
    let home = PathBuf::from(instance["config_dir"].as_str().unwrap());
    let folder = fresh_repository(dir, "project");
    with_settings(&folder);
    list(&home, &folder, "untrusted");
    let lever = start_with_instances(dir, vec![instance]);
    let mut peer = person(&lever);
    let copy = copy_of(&mut peer, &folder);
    let source = Source {
        name: "a person's copy",
        folder,
        followed: true,
    };
    let fresh = json!({"op":"send","instance":tried.id,"model":tried.model,"cwd":copy,"mode":"workspace-write"});
    tries_the_rules(&mut peer, fresh, &copy, &source, "started");
    let settings = person_settings(&home);
    assert!(
        settings
            .iter()
            .flatten()
            .any(|text| text.contains(copy.to_str().unwrap())),
        "{settings:?}"
    );
}

#[test]
fn a_delegates_copy_follows_the_trust_of_the_project_and_leaves_the_persons_settings_alone() {
    on_a_script(a_delegates_copy_has_the_trust_of_its_project);
}

#[test]
fn a_hook_the_person_reviewed_for_the_project_guards_a_delegates_copy_too() {
    on_a_script(a_reviewed_hook_guards_the_copy);
}

#[test]
fn a_launch_in_a_former_delegates_copy_takes_the_access_codex_has_in_the_project() {
    on_a_script(a_launch_there_takes_the_projects_own_access);
}

#[test]
fn codex_decides_itself_about_a_copy_the_person_made() {
    on_a_script(a_persons_copy_is_a_folder_of_its_own);
}

fn on_a_script(check: Check) {
    let dir = TempDir::new();
    let home = dir.0.join("tried");
    fs::create_dir(&home).unwrap();
    for flag in ["workspace", "with-forks"] {
        fs::write(home.join(flag), "example").unwrap();
    }
    let tried = Tried {
        id: "tried",
        model: "fixture",
    };
    check(&dir.0, &tried, codex_instance("tried", "Tried", &home));
}

fn on_the_real_one(check: Check) {
    let dir = TempDir::new();
    let (_model, instance) = real_client::real_codex(&dir.0, real_client::PLAIN_CALLS, &json!([]));
    let tried = Tried {
        id: "real",
        model: real_client::PLAIN_CALLS,
    };
    check(&dir.0, &tried, instance);
}

#[test]
#[ignore = "needs CROWBAR_CODEX, a Codex release Lever accepts"]
fn real_codex_in_a_delegates_copy_follows_the_trust_of_the_project() {
    on_the_real_one(a_delegates_copy_has_the_trust_of_its_project);
}

#[test]
#[ignore = "needs CROWBAR_CODEX, a Codex release Lever accepts"]
fn real_codex_in_a_delegates_copy_runs_the_hooks_the_person_reviewed_for_the_project() {
    on_the_real_one(a_reviewed_hook_guards_the_copy);
}

#[test]
#[ignore = "needs CROWBAR_CODEX, a Codex release Lever accepts"]
fn real_codex_in_a_former_delegates_copy_has_the_access_it_has_in_the_project() {
    on_the_real_one(a_launch_there_takes_the_projects_own_access);
}

#[test]
#[ignore = "needs CROWBAR_CODEX, a Codex release Lever accepts"]
fn real_codex_decides_itself_about_a_copy_the_person_made() {
    on_the_real_one(a_persons_copy_is_a_folder_of_its_own);
}

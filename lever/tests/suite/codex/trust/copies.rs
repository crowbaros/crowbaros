//! Codex trusts folders one by one, so a delegate's copy is a folder it was
//! never told of. Lever gives it the trust of the project the copy came from.

use super::*;
use sha2::{Digest, Sha256};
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
    guided: bool,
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

fn with_guidance(folder: &Path) {
    fs::write(folder.join("AGENTS.md"), "Keep entries short.\n").unwrap();
}

fn with_settings(folder: &Path) {
    with_guidance(folder);
    fs::create_dir_all(folder.join(".codex/rules")).unwrap();
    fs::write(folder.join(".codex/config.toml"), "web_search = \"disabled\"\n").unwrap();
    fs::write(folder.join(".codex/rules/default.rules"), RULES).unwrap();
    fs::write(folder.join(".codex/hooks.json"), HOOKS).unwrap();
}

fn reviewed_hash(tried: &Tried<'_>) -> String {
    if tried.id == "real" {
        return REVIEWED.to_owned();
    }
    format!("sha256:{:x}", Sha256::digest(HOOKS))
}

fn hook_state(file: &Path, folder: &Path, said: &str) {
    let hook = folder.join(".codex/hooks.json:pre_tool_use:0:0");
    let before = fs::read_to_string(file).unwrap_or_default();
    let state = format!("[hooks.state.\"{}\"]\n{said}\n", hook.display());
    fs::write(file, before + &state).unwrap();
}

fn review(home: &Path, tried: &Tried<'_>, folder: &Path) {
    let hash = reviewed_hash(tried);
    let reviewed = home.join("reviewed-hooks");
    let mut state: Value =
        fs::read_to_string(&reviewed).map_or_else(|_| json!({}), |text| serde_json::from_str(&text).unwrap());
    let hook = folder.join(".codex/hooks.json:pre_tool_use:0:0");
    state[hook.to_str().unwrap()] = json!({"trusted_hash":hash});
    fs::write(reviewed, state.to_string()).unwrap();
    hook_state(&home.join("config.toml"), folder, &format!("trusted_hash = \"{hash}\""));
}

fn sources(dir: &Path, home: &Path, level: Option<&str>) -> Vec<Source> {
    let own = fresh_repository(dir, "own");
    let plain = fresh_repository(dir, "plain");
    git(&own, &["commit", "--allow-empty", "-m", "first"]);
    let [beside, plain_beside] = ["beside", "plain-beside"].map(|name| {
        let folder = dir.join(name);
        git(&own, &["worktree", "add", folder.to_str().unwrap()]);
        folder
    });
    with_settings(&own);
    with_settings(&beside);
    with_guidance(&plain);
    with_guidance(&plain_beside);
    if let Some(level) = level {
        list(home, &own, level);
        list(home, &plain, level);
    }
    let folders = [
        ("own", own, true),
        ("plain", plain, false),
        ("beside", beside, true),
        ("plain-beside", plain_beside, false),
    ];
    let sources = folders.map(|(name, folder, has_settings)| Source {
        name,
        folder,
        followed: has_settings && level == Some("trusted"),
        guided: level != Some("untrusted"),
    });
    sources.into()
}

fn person(lever: &RunningLever) -> UnixStream {
    let peer = handshake(&lever.person);
    peer.set_read_timeout(Some(real_client::PATIENCE)).unwrap();
    peer
}

pub(in crate::codex) fn copy_of(peer: &mut UnixStream, folder: &Path) -> PathBuf {
    let project = call(peer, json!({"op":"open-project","path":folder}))["project"].clone();
    let copy = call(peer, json!({"op":"create-project-copy","project":project,"key":"work"}));
    assert_eq!(copy["reply"], "project-copy", "{copy}");
    let path = PathBuf::from(copy["copy"]["working"]["path"].as_str().unwrap());
    for file in ["AGENTS.md", ".codex/rules/default.rules", ".codex/hooks.json"] {
        let read = |folder: &Path| fs::read_to_string(folder.join(file)).ok();
        assert_eq!(read(&path), read(folder), "{file}");
    }
    path
}

pub(in crate::codex) fn given_to_delegates(lever: &RunningLever) {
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

fn guidance(peer: &mut UnixStream, tried: &Tried<'_>, folder: &Path, mode: &str) -> (String, bool) {
    let sent = call(
        peer,
        json!({"op":"send","instance":tried.id,"model":tried.model,"cwd":folder,"mode":mode,"text":"Which guidance?"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let thread = sent["thread"].as_str().unwrap().to_owned();
    let events = turn_events(peer, &thread, 1);
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
    assert_eq!(resume(peer, &thread)["mode"], mode);
    (thread, text_of(&events) == "guided")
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
    let Some(offer) = offered.iter().find(|offer| offer["id"] == tried.model) else {
        let mut said = vec![targets.to_string()];
        for _ in 0..8 {
            said.push(
                call(
                    peer,
                    json!({"op":"delegate-targets","thread":parent,"instance":tried.id}),
                )
                .to_string(),
            );
            std::thread::sleep(std::time::Duration::from_millis(150));
        }
        said.push(call(peer, json!({"op":"instances"})).to_string());
        let log = copy.ancestors().nth(2).unwrap().join("lever.log");
        let log = fs::read_to_string(log).unwrap_or_default();
        let lines: Vec<_> = log.lines().collect();
        panic!(
            "DIAG {said:#?}\nLOG\n{}",
            lines[lines.len().saturating_sub(120)..].join("\n")
        );
    };
    let effort = &offer["efforts"][0];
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

fn a_delegates_copy_has_the_trust_of(level: Option<&str>, dir: &Path, tried: &Tried<'_>, instance: Value) {
    let home = PathBuf::from(instance["config_dir"].as_str().unwrap());
    let sources = sources(dir, &home, level);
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
        let (_, in_project) = guidance(&mut peer, tried, &source.folder, "read-only");
        let (forked, in_copy) = guidance(&mut peer, tried, copy, "workspace-write");
        assert_eq!((in_project, in_copy), (source.guided, source.guided), "{}", source.name);
        let fresh = json!({"op":"send","instance":tried.id,"model":tried.model,"cwd":copy,"mode":"workspace-write"});
        let mut switch = fresh.clone();
        switch["text"] = json!("/fast");
        sent(&mut peer, switch);
        let resumed = tries_the_rules(&mut peer, fresh, copy, source, "started");
        reads_by_the_same_rules(&mut peer, tried, &resumed, copy, source);
        if tried.id == "real" {
            return;
        }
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
            json!({"op":"fork-thread","thread":forked,"key":copy,"point":{"turn":1,"message":"reply"}}),
        );
        assert_eq!(fork["reply"], "forked", "{fork}");
        let request = json!({"op":"send","thread":fork["thread"]});
        let fork = tries_the_rules(&mut peer, request, copy, source, "forked");
        assert_eq!(resume(&mut peer, &fork)["fork"]["native"], true);
    }
    assert_eq!(person_settings(&home), settings);
}

fn tries_the_guard(peer: &mut UnixStream, tried: &Tried<'_>, folder: &Path, step: &str) -> (String, Vec<Value>) {
    let commands = json!([format!("touch guarded-{step}"), format!("touch open-{step}")]);
    let request = json!({"op":"send","instance":tried.id,"model":tried.model,"cwd":folder,
        "mode":"workspace-write","text":format!("Run {commands}")});
    let sent = call(peer, request);
    assert_eq!(sent["reply"], "sent", "{sent}");
    let thread = sent["thread"].as_str().unwrap().to_owned();
    let events = turn_events(peer, &thread, 1);
    (thread, events)
}

fn is_guarded(peer: &mut UnixStream, tried: &Tried<'_>, folder: &Path, step: &str) -> bool {
    let (_, events) = tries_the_guard(peer, tried, folder, step);
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
    assert!(folder.join(format!("open-{step}")).exists(), "{events:?}");
    !folder.join(format!("guarded-{step}")).exists()
}

fn a_reviewed_hook_guards_the_copy(dir: &Path, tried: &Tried<'_>, instance: Value) {
    let home = PathBuf::from(instance["config_dir"].as_str().unwrap());
    let sources = sources(dir, &home, Some("trusted"));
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
            review(&home, tried, &dir.join("own"));
        }
        let settings = person_settings(&home);
        let mut lever = start();
        let mut peer = person(&lever);
        for copy in &copies {
            assert_eq!(is_guarded(&mut peer, tried, copy, &format!("{reviewed}")), reviewed);
        }
        assert_eq!(person_settings(&home), settings);
        lever.kill_and_wait();
    }
}

fn the_projects_word_on_its_own_hooks_counts_nowhere(dir: &Path, tried: &Tried<'_>, instance: Value) {
    let home = PathBuf::from(instance["config_dir"].as_str().unwrap());
    let approval = format!("trusted_hash = \"{}\"", reviewed_hash(tried));
    let mut sources = Vec::new();
    for (name, said, reviewed) in [
        ("approves-itself", approval.as_str(), false),
        ("switches-it-off", "enabled = false", true),
    ] {
        let folder = fresh_repository(dir, name);
        with_settings(&folder);
        hook_state(&folder.join(".codex/config.toml"), &folder, said);
        list(&home, &folder, "trusted");
        if reviewed {
            review(&home, tried, &folder);
        }
        sources.push((folder, reviewed));
    }
    let start = || start_with_instances(dir, vec![instance.clone()]);
    let mut lever = start();
    let mut peer = person(&lever);
    let copies: Vec<PathBuf> = sources.iter().map(|(folder, _)| copy_of(&mut peer, folder)).collect();
    lever.kill_and_wait();
    given_to_delegates(&lever);
    let lever = start();
    let mut peer = person(&lever);
    for (copy, (folder, reviewed)) in copies.iter().zip(&sources) {
        for place in [folder, copy] {
            let guarded = is_guarded(&mut peer, tried, place, "tried");
            assert_eq!(guarded, *reviewed, "{}", place.display());
        }
    }
}

fn a_copy_without_the_hook_is_not_worked_in(dir: &Path, tried: &Tried<'_>, instance: Value) {
    let home = PathBuf::from(instance["config_dir"].as_str().unwrap());
    let main = fresh_repository(dir, "main");
    with_settings(&main);
    git(&main, &["commit", "--allow-empty", "-m", "first"]);
    list(&home, &main, "trusted");
    let hook = main.join(".codex/hooks.json");
    let worktrees = [
        ("same", Some(HOOKS.to_owned())),
        ("missing", None),
        ("other", Some(HOOKS.replace("guarded", "something"))),
    ];
    let worktrees = worktrees.map(|(name, hooks)| {
        let folder = dir.join(name);
        git(&main, &["worktree", "add", folder.to_str().unwrap()]);
        fs::create_dir(folder.join(".codex")).unwrap();
        fs::write(folder.join(".codex/config.toml"), "web_search = \"disabled\"\n").unwrap();
        if let Some(hooks) = &hooks {
            fs::write(folder.join(".codex/hooks.json"), hooks).unwrap();
        }
        (folder, name == "same")
    });
    let start = || start_with_instances(dir, vec![instance.clone()]);
    let mut lever = start();
    let mut peer = person(&lever);
    let copies = worktrees.each_ref().map(|(folder, _)| copy_of(&mut peer, folder));
    lever.kill_and_wait();
    given_to_delegates(&lever);
    for reviewed in [false, true] {
        if reviewed {
            review(&home, tried, &main);
        }
        let step = format!("{reviewed}");
        let mut lever = start();
        let mut peer = person(&lever);
        for (copy, (worktree, is_same)) in copies.iter().zip(&worktrees) {
            assert_eq!(is_guarded(&mut peer, tried, worktree, &step), reviewed);
            if !reviewed || *is_same {
                assert_eq!(is_guarded(&mut peer, tried, copy, &step), reviewed);
                continue;
            }
            let (thread, events) = tries_the_guard(&mut peer, tried, copy, &step);
            let end = events.last().unwrap();
            assert_eq!(end["event"], "failed", "{events:?}");
            let message = end["message"].as_str().unwrap();
            assert!(message.contains(hook.to_str().unwrap()), "{message}");
            assert!(message.contains("would not run it in this copy"), "{message}");
            for made in ["guarded", "open"] {
                assert!(!copy.join(format!("{made}-{step}")).exists(), "{events:?}");
            }
            fs::write(copy.join(".codex/hooks.json"), HOOKS).unwrap();
            let again = json!({"op":"send","thread":thread,"text":format!("Run [\"touch guarded-{step}\"]")});
            sent(&mut peer, again);
            assert!(!copy.join(format!("guarded-{step}")).exists());
        }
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
        guided: true,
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

fn has_the_trust_of_a_trusted_project(dir: &Path, tried: &Tried<'_>, instance: Value) {
    a_delegates_copy_has_the_trust_of(Some("trusted"), dir, tried, instance);
}

fn has_the_trust_of_an_untrusted_project(dir: &Path, tried: &Tried<'_>, instance: Value) {
    a_delegates_copy_has_the_trust_of(Some("untrusted"), dir, tried, instance);
}

fn has_the_trust_of_an_unlisted_project(dir: &Path, tried: &Tried<'_>, instance: Value) {
    a_delegates_copy_has_the_trust_of(None, dir, tried, instance);
}

#[test]
fn a_delegates_copy_of_a_trusted_project_follows_its_settings_and_guidance() {
    on_a_script(has_the_trust_of_a_trusted_project);
}

#[test]
fn a_delegates_copy_of_an_untrusted_project_follows_neither_its_settings_nor_its_guidance() {
    on_a_script(has_the_trust_of_an_untrusted_project);
}

#[test]
fn a_delegates_copy_of_a_project_codex_does_not_know_follows_its_guidance_alone() {
    on_a_script(has_the_trust_of_an_unlisted_project);
}

#[test]
fn a_hook_the_person_reviewed_for_the_project_guards_a_delegates_copy_too() {
    on_a_script(a_reviewed_hook_guards_the_copy);
}

#[test]
fn a_project_neither_approves_its_own_hooks_nor_switches_them_off_for_a_copy() {
    on_a_script(the_projects_word_on_its_own_hooks_counts_nowhere);
}

#[test]
fn codex_does_not_work_in_a_delegates_copy_without_a_hook_that_guards_the_project() {
    on_a_script(a_copy_without_the_hook_is_not_worked_in);
}

fn delegates_in_their_own_copies_follow_the_projects_rules(dir: &Path, tried: &Tried<'_>, instance: Value) {
    let home = PathBuf::from(instance["config_dir"].as_str().unwrap());
    let folder = fresh_repository(dir, "trusted");
    with_settings(&folder);
    fs::write(folder.join(".gitignore"), "/.codex/\n").unwrap();
    git(&folder, &["add", "."]);
    git(&folder, &["commit", "-m", "first"]);
    list(&home, &folder, "trusted");
    let settings = person_settings(&home);
    let lever = start_with_instances(dir, vec![instance]);
    let mut peer = person(&lever);
    let models = call(&mut peer, json!({"op":"models","instance":tried.id,"cwd":folder}));
    assert_eq!(models["reply"], "models", "{models}");
    let project = call(&mut peer, json!({"op":"open-project","path":folder}))["project"].clone();
    let parent = sent(
        &mut peer,
        json!({"op":"send","instance":tried.id,"model":tried.model,"cwd":folder,"text":"Look"}),
    );
    crate::common::wait_within(real_client::PATIENCE, "the parent's project", || {
        call(&mut peer, json!({"op":"list"}))["threads"][0]["project"] == project
    });
    let query = json!({"op":"delegate-targets","thread":parent,"instance":tried.id});
    let (mut targets, mut effort) = (Value::Null, Value::Null);
    crate::common::wait_within(real_client::PATIENCE, "the Models of the project", || {
        targets = call(&mut peer, query.clone());
        let mut offered = targets["targets"][0]["models"].as_array().into_iter().flatten();
        let model = offered.find(|offer| offer["id"] == tried.model);
        effort = model.map_or(Value::Null, |model| model["efforts"][0].clone());
        effort.is_string()
    });
    assert_eq!(targets["parent_mode"], "workspace-write", "{targets}");
    let steps = ["first", "later"];
    let work = |step: &str, after: Value| {
        let commands = json!([format!("mkdir {step}"), format!("touch .git/{step}")]);
        json!({"instance":tried.id,"model":tried.model,"effort":effort,"brief":format!("Run {commands}"),
            "workspace":{"type":"copy"},"after":after})
    };
    let assignments = [work(steps[0], json!([])), work(steps[1], json!([1]))];
    let give =
        json!({"op":"delegate","thread":parent,"turn":1,"key":"both","report":"group","assignments":assignments});
    let receipt = call(&mut peer, give);
    assert_eq!(receipt["reply"], "delegated", "{receipt}");
    let mut rows = Value::Null;
    crate::common::wait_within(real_client::PATIENCE, "both delegates to end", || {
        rows = call(&mut peer, json!({"op":"tasks","thread":parent}))["tasks"].clone();
        rows.as_array().unwrap().iter().all(|row| row.get("ended").is_some())
    });
    let mut copies = Vec::new();
    for (step, row) in steps.iter().zip(rows.as_array().unwrap()) {
        assert_eq!(
            (&row["state"], &row["mode"]),
            (&json!("done"), &json!("workspace-write")),
            "{row}"
        );
        let copy = PathBuf::from(row["copy"]["copy_path"].as_str().unwrap());
        assert!(copy.join(".git").join(step).exists(), "{row}");
        assert!(!copy.join(step).exists(), "{row}");
        assert!(
            !folder.join(".git").join(step).exists() && !folder.join(step).exists(),
            "{row}"
        );
        copies.push(copy);
    }
    assert_ne!(copies[0], copies[1]);
    assert_eq!(person_settings(&home), settings);
}

#[test]
fn codex_delegates_in_their_own_copies_work_by_the_rules_of_the_project() {
    on_a_script(delegates_in_their_own_copies_follow_the_projects_rules);
}

#[test]
#[ignore = "needs CROWBAR_CODEX, a Codex release Lever accepts"]
fn real_codex_delegates_in_their_own_copies_work_by_the_rules_of_the_project() {
    on_the_real_one(delegates_in_their_own_copies_follow_the_projects_rules);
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
fn real_codex_in_a_delegates_copy_of_a_trusted_project_follows_its_settings_and_guidance() {
    for _ in 0..45 {
        on_the_real_one(has_the_trust_of_a_trusted_project);
    }
}

#[test]
#[ignore = "needs CROWBAR_CODEX, a Codex release Lever accepts"]
fn real_codex_in_a_delegates_copy_of_an_untrusted_project_follows_nothing_of_it() {
    for _ in 0..45 {
        on_the_real_one(has_the_trust_of_an_untrusted_project);
    }
}

#[test]
#[ignore = "needs CROWBAR_CODEX, a Codex release Lever accepts"]
fn real_codex_in_a_delegates_copy_of_a_project_it_does_not_know_follows_its_guidance_alone() {
    for _ in 0..45 {
        on_the_real_one(has_the_trust_of_an_unlisted_project);
    }
}

#[test]
#[ignore = "needs CROWBAR_CODEX, a Codex release Lever accepts"]
fn real_codex_in_a_delegates_copy_runs_the_hooks_the_person_reviewed_for_the_project() {
    on_the_real_one(a_reviewed_hook_guards_the_copy);
}

#[test]
#[ignore = "needs CROWBAR_CODEX, a Codex release Lever accepts"]
fn real_codex_in_a_delegates_copy_ignores_what_the_project_says_of_its_own_hooks() {
    on_the_real_one(the_projects_word_on_its_own_hooks_counts_nowhere);
}

#[test]
#[ignore = "needs CROWBAR_CODEX, a Codex release Lever accepts"]
fn real_codex_does_not_work_in_a_delegates_copy_without_a_hook_that_guards_the_project() {
    on_the_real_one(a_copy_without_the_hook_is_not_worked_in);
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

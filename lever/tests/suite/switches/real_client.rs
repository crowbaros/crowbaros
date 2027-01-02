use super::{next, offered, say, switch};
use crate::common::{RunningLever, TempDir, ask_lever, handshake, my_uid, read_until, resume, text_of, wait_within};
use crowbar_lever::settings::SETTINGS_VERSION;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

const PATIENCE: Duration = Duration::from_secs(60);

const PLAIN: &str = "claude-haiku-4-5";

pub(crate) struct Model(Child);

impl Drop for Model {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub(crate) fn real_claude(dir: &Path) -> (Model, Value) {
    let program = std::env::var("CROWBAR_CLAUDE").expect("set CROWBAR_CLAUDE to the program");
    let stub = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/suite/switches/messages_stub.py");
    let mut server = Model(
        Command::new("/usr/bin/python3")
            .arg(stub)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut port = String::new();
    BufReader::new(server.0.stdout.take().unwrap())
        .read_line(&mut port)
        .unwrap();
    let account = dir.join("account");
    std::fs::create_dir_all(&account).unwrap();
    let mut env = json!({
        "ANTHROPIC_BASE_URL":format!("http://127.0.0.1:{}", port.trim()),
        "ANTHROPIC_API_KEY":"sk-ant-example",
        "DISABLE_AUTOUPDATER":"1",
        "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC":"1",
        "NO_PROXY":"127.0.0.1",
        "no_proxy":"127.0.0.1"
    });
    for name in ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY"] {
        env[name] = json!("http://127.0.0.1:9");
        env[name.to_lowercase()] = env[name].clone();
    }
    let instance = json!({"id":"real","kind":"claude-code","name":"Real","enabled":true,
        "program":program,"config_dir":account,"env":env,
        "models":{"added":[{"id":PLAIN,"name":"Plain"}]}});
    (server, instance)
}

pub(crate) fn start(dir: &Path, instance: &Value) -> (RunningLever, UnixStream) {
    let settings = dir.join("lever-settings.json");
    std::fs::write(
        &settings,
        json!({"version":SETTINGS_VERSION,"instances":[instance],"new_thread":{}}).to_string(),
    )
    .unwrap();
    let args = ["--settings".into(), settings.display().to_string()];
    let lever = RunningLever::start_raw(dir, my_uid(), my_uid(), &args, &[]);
    let mut peer = handshake(&lever.person);
    peer.set_read_timeout(Some(PATIENCE)).unwrap();
    wait_within(PATIENCE, "the real Claude Code to be ready", || {
        ask_lever(&mut peer, json!({"op":"instances"}))["instances"]
            .as_array()
            .unwrap()
            .iter()
            .any(|instance| instance["id"] == "real" && instance["state"] == "signed-in")
    });
    (lever, peer)
}

fn asked(peer: &mut UnixStream, thread: &str) -> Value {
    let said = next(peer, thread, "What is set?");
    serde_json::from_str(&said).unwrap_or_else(|_| panic!("{said}"))
}

#[test]
#[ignore = "needs CROWBAR_CLAUDE, an installed Claude Code"]
fn real_claude_keeps_its_switches_through_effort_restart_and_model_changes() {
    let dir = TempDir::new();
    let (_model, instance) = real_claude(&dir.0);
    let (lever, mut peer) = start(&dir.0, &instance);
    let models = offered(&mut peer, "real");
    let having = |count: usize| models.iter().find(|(_, ids)| ids.len() == count);
    let (both, _) = having(2).unwrap_or_else(|| panic!("no Model has both switches: {models:?}"));
    let (other, _) = having(1).unwrap_or_else(|| panic!("every Model has fast mode: {models:?}"));
    let state = |effort: &str, fast: bool, ultracode: bool| {
        let speed = if fast { "fast" } else { "standard" };
        json!({"effort":effort,"speed":speed,"ultracode":ultracode})
    };
    let (thread, events) = say(
        &mut peer,
        &json!({"op":"send","instance":"real","model":both,"effort":"high","mode":"full-access","cwd":dir.0,"text":"What is set?"}),
    );
    assert_eq!(text_of(&events).parse::<Value>().unwrap(), state("high", false, false));
    for id in ["fast", "ultracode"] {
        assert_eq!(switch(&mut peer, &thread, id, true)["switches"][id], true);
    }
    assert_eq!(asked(&mut peer, &thread), state("high", true, true));
    ask_lever(&mut peer, json!({"op":"set-effort","thread":thread,"effort":"low"}));
    assert_eq!(asked(&mut peer, &thread), state("low", true, true));
    let (plain, _) = say(
        &mut peer,
        &json!({"op":"send","instance":"real","model":PLAIN,"mode":"full-access","cwd":dir.0,"text":"What is set?"}),
    );
    assert_eq!(switch(&mut peer, &plain, "ultracode", true)["code"], "invalid-switch");
    let models = offered(&mut peer, "real");
    drop(peer);
    drop(lever);

    let (_lever, mut peer) = start(&dir.0, &instance);
    asked(&mut peer, &plain);
    assert_eq!(offered(&mut peer, "real"), models);
    assert_eq!(asked(&mut peer, &thread), state("low", true, true));
    assert_eq!(offered(&mut peer, "real"), models);
    for (command, fast, ultracode) in [
        ("/fast off", false, true),
        ("/FAST", true, true),
        ("/EFFORT ultracode off", true, false),
        ("/effort Ultracode on", true, true),
    ] {
        next(&mut peer, &thread, command);
        wait_within(PATIENCE, command, || {
            resume(&mut peer, &thread)["switches"] == json!({"fast":fast,"ultracode":ultracode})
        });
        assert_eq!(asked(&mut peer, &thread), state("low", fast, ultracode), "{command}");
    }
    for model in [other, both] {
        let set = ask_lever(&mut peer, json!({"op":"set-model","thread":thread,"model":model}));
        assert_eq!(set["reply"], "model-set", "{set}");
        let now = asked(&mut peer, &thread);
        assert_eq!(now["speed"], "standard", "{model} {now}");
        assert_eq!(now["ultracode"], false, "{model} {now}");
    }
}

#[test]
#[ignore = "needs CROWBAR_CLAUDE, an installed Claude Code"]
fn real_claude_shows_the_subagents_ultracode_starts_and_stop_ends_them() {
    let dir = TempDir::new();
    let (_model, instance) = real_claude(&dir.0);
    let (_lever, mut peer) = start(&dir.0, &instance);
    offered(&mut peer, "real");
    let sent = ask_lever(
        &mut peer,
        json!({"op":"send","instance":"real","mode":"full-access","model":"default","switches":{"ultracode":true},
            "cwd":dir.0,"text":"Start a helper"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let working = read_until(&mut peer, |v| {
        v["event"] == "subagent" && v["title"].as_str().is_some_and(|title| title.contains("waiter"))
    });
    assert_eq!(working["state"], "working", "{working}");
    let stopped = ask_lever(&mut peer, json!({"op":"stop","thread":sent["thread"]}));
    assert_eq!(stopped["reply"], "ok", "{stopped}");
    let ended = read_until(&mut peer, |v| {
        v["event"] == "subagent" && v["subagent"] == working["subagent"] && v["state"] != "working"
    });
    assert_eq!(ended["state"], "stopped", "{ended}");
}

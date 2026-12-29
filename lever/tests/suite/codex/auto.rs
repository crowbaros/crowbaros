use super::real_client::{PLAIN_CALLS, instance_ready, ready_when, real_codex};
use super::*;
use std::fs;
use std::io::ErrorKind;
use std::net::{Ipv4Addr, TcpListener};

#[test]
fn a_live_policy_refusal_holds_a_codex_auto_message_until_the_person_chooses() {
    for existing in [false, true] {
        let dir = TempDir::new();
        let lever = start(&dir.0);
        let mut peer = handshake(&lever.person);
        let models = call(&mut peer, json!({"op":"models","instance":"fixture","cwd":"/tmp"}));
        let auto = "workspace-write+automatic";
        assert!(
            models["modes"]
                .as_array()
                .unwrap()
                .iter()
                .any(|mode| mode["id"] == auto)
        );
        let send_auto = |peer: &mut UnixStream, thread: Option<&str>| {
            let sent = call(
                peer,
                json!({"op":"send","thread":thread,"instance":"fixture","model":"fixture","cwd":"/tmp","mode":auto,"text":"check this"}),
            );
            assert_eq!(sent["reply"], "sent", "{sent}");
            sent
        };
        let thread = existing.then(|| {
            let sent = send_auto(&mut peer, None);
            let thread = sent["thread"].as_str().unwrap();
            assert_eq!(text_of(&turn_events(&mut peer, thread, 1)), "answered");
            thread.to_owned()
        });
        fs::write(dir.0.join("record-prompts"), "").unwrap();
        fs::write(
            dir.0.join("requirements"),
            json!({"allowedApprovalsReviewers":["user"]}).to_string(),
        )
        .unwrap();
        let held = send_auto(&mut peer, thread.as_deref());
        let thread = held["thread"].as_str().unwrap();
        let choice = read_until(&mut peer, |v| {
            matches!(v["event"].as_str(), Some("request" | "failed" | "done"))
        });
        assert_eq!(choice["kind"], "choose-access", "{choice}");
        assert!(!dir.0.join("prompts").exists());
        let answer = json!({"op":"answer","thread":thread,"request":choice["request"],"answer":"read-only"});
        assert_eq!(call(&mut peer, answer.clone())["reply"], "ok");
        assert_eq!(
            text_of(&turn_events(&mut peer, thread, held["turn"].as_u64().unwrap())),
            "answered"
        );
        assert_eq!(call(&mut peer, answer)["reply"], "error");
        let prompts = fs::read_to_string(dir.0.join("prompts")).unwrap();
        assert_eq!(prompts.lines().count(), 1, "{prompts}");
        assert_eq!(resume(&mut peer, thread)["mode"], "read-only");
    }
}

#[test]
#[ignore = "needs CROWBAR_CODEX, a Codex release Lever accepts"]
fn real_codex_offers_auto_and_identifies_where_the_starting_mode_came_from() {
    for (source, mode) in [
        (None, "read-only"),
        (Some("user"), "unrestricted"),
        (Some("project"), "workspace-write"),
    ] {
        let dir = TempDir::new();
        let work = dir.0.join("work");
        crate::projects::copies::repo(&work);
        let (_model, instance) = real_codex(&dir.0, PLAIN_CALLS, &json!([]));
        let file = dir.0.join("real/config.toml");
        let written = fs::read_to_string(&file).unwrap();
        let workspace = "sandbox_mode = \"workspace-write\"";
        match source {
            Some("user") => {
                let settings = "sandbox_mode = \"danger-full-access\"\napproval_policy = \"never\"";
                fs::write(file, format!("{settings}\n{written}")).unwrap();
            }
            Some("project") => {
                fs::create_dir(work.join(".codex")).unwrap();
                fs::write(work.join(".codex/config.toml"), workspace).unwrap();
                fs::write(
                    file,
                    format!("{written}\n[projects.'{}']\ntrust_level = 'trusted'\n", work.display()),
                )
                .unwrap();
            }
            _ => {}
        }
        let lever = start_with_instances(&dir.0, vec![instance]);
        let mut peer = handshake(&lever.person);
        let catalog = instance_ready(&mut peer, &work, "real", "signed-in");
        let modes = &catalog["modes"];
        assert_eq!(modes[0]["id"], mode, "{modes}");
        assert_eq!(catalog["access_source"], json!(source), "{mode}");
        let auto = json!({"id":"workspace-write+automatic","name":"Auto"});
        assert!(modes.as_array().unwrap().contains(&auto), "{modes}");
    }
}

#[test]
#[ignore = "needs CROWBAR_CODEX, a Codex release Lever accepts"]
fn real_codex_in_auto_reviews_requests_outside_the_sandbox() {
    for (review, result) in [
        ("allow", "Process exited with code 0"),
        ("deny", "unacceptable risk"),
        ("timeout", "did not finish before its deadline"),
    ] {
        let dir = TempDir::new();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let command = format!(r#"python3 -c 'import socket; socket.create_connection(("127.0.0.1", {port}))'"#);
        let calls = json!([{"native":true,"name":"exec_command","review":review,"arguments":{
            "cmd":command,"login":false,"sandbox_permissions":"require_escalated",
            "justification":"Connect to the local test listener."}}]);
        let (_model, instance) = real_codex(&dir.0, PLAIN_CALLS, &calls);
        if review == "timeout" {
            let config = dir.0.join("real/config.toml");
            let settings = fs::read_to_string(&config).unwrap();
            fs::write(config, format!("{settings}\n[auto_review]\ntimeout_ms = 1000\n")).unwrap();
        }
        let lever = start_with_instances(&dir.0, vec![instance]);
        let mut peer = handshake(&lever.person);
        ready_when(&mut peer, &dir.0, "signed-in");
        let sent = call(
            &mut peer,
            json!({"op":"send","cwd":dir.0,"instance":"real","mode":"workspace-write+automatic",
                "model":PLAIN_CALLS,"text":"Connect to the local test listener."}),
        );
        assert_eq!(sent["reply"], "sent", "{sent}");
        let thread = sent["thread"].as_str().unwrap();
        let events = turn_events(&mut peer, thread, 1);
        assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
        let record = resume(&mut peer, thread);
        assert_eq!(record["mode"], "workspace-write+automatic");
        let turn = &record["turns"][0];
        assert_eq!(turn["state"], "done");
        assert_eq!(turn["requests"], json!([]));
        assert_eq!(turn["acts"].as_array().unwrap().len(), 1);
        let act = &turn["acts"][0];
        assert_eq!(act["kind"], "command");
        let heard = real_client::heard(&mut peer, thread);
        assert!(heard[0].as_str().unwrap().contains(result), "{review}: {}", heard[0]);
        if review == "allow" {
            assert_eq!(act["state"], "done");
            listener.accept().unwrap();
        } else {
            assert_eq!(act["state"], "failed");
            assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
        }
    }
}

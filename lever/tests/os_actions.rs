// SPDX-License-Identifier: MIT
//! Integration tests verifying that Lever discovers OS actions from `crowbar describe`,
//! exposes them on its `crowbar` MCP server, enforces OpenCode `ask-first` vs `build`
//! mode rules, and reloads when the `crowbar` command changes on disk.

mod common;

use common::{RunningLever, STUB_BIN, TempDir, handshake, read_frame, read_until, write_frame, write_script};
use serde_json::{Value, json};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::{Duration, Instant};

fn write_fake_crowbar(path: &Path, describe_json: &str, state_file: &Path) {
    let tmp = path.with_extension("tmp");
    let script = format!(
        r#"#!/bin/sh
set -eu
STATE="{state}"
if [ "$1" = "describe" ]; then
  cat <<'EOF'
{describe}
EOF
  exit 0
fi
THING="$1"
ACT="$2"
shift 2
INPUT=""
while [ "$#" -gt 0 ]; do
  case "$1" in
    --input)
      shift
      if [ "$1" = "-" ]; then
        INPUT=$(cat)
      else
        INPUT="$1"
      fi
      ;;
  esac
  shift || true
done
if [ "$THING" = "appearance" ] && [ "$ACT" = "get" ]; then
  if [ -f "$STATE" ]; then
    cat "$STATE"
  else
    printf '{{"theme":"dark","wallpaper":"signal-feather","studio":false,"reduced_motion":true,"custom_wallpaper":false}}\n'
  fi
  exit 0
fi
if [ "$THING" = "appearance" ] && [ "$ACT" = "set" ]; then
  printf '%s\n' "$INPUT" > "$STATE"
  printf '%s\n' "$INPUT"
  exit 0
fi
if [ "$THING" = "sample" ] && [ "$ACT" = "ping" ]; then
  printf '{{"pong":true}}\n'
  exit 0
fi
printf '{{"error":{{"kind":"invalid-input","message":"unknown action"}}}}\n' >&2
exit 2
"#,
        state = state_file.display(),
        describe = describe_json
    );
    fs::write(&tmp, script).unwrap();
    fs::set_permissions(&tmp, fs::Permissions::from_mode(0o755)).unwrap();
    fs::rename(&tmp, path).unwrap();
}

const APPEARANCE_DESCRIBE: &str = r#"{
  "schema_version": 1,
  "actions": [
    {
      "thing": "appearance",
      "act": "get",
      "summary": "Read appearance.",
      "description": "Read the person's desktop appearance.",
      "mutates": false,
      "needs_root": false,
      "input_schema": { "type": "object", "properties": {}, "additionalProperties": false },
      "output_schema": { "type": "object", "properties": {} }
    },
    {
      "thing": "appearance",
      "act": "set",
      "summary": "Change appearance.",
      "description": "Change the person's desktop appearance.",
      "mutates": true,
      "needs_root": false,
      "input_schema": {
        "type": "object",
        "properties": {
          "theme": { "type": "string", "enum": ["dark", "light", "warm-paper"] }
        },
        "additionalProperties": false
      },
      "output_schema": { "type": "object", "properties": {} }
    }
  ]
}"#;

const APPEARANCE_PLUS_PING_DESCRIBE: &str = r#"{
  "schema_version": 1,
  "actions": [
    {
      "thing": "appearance",
      "act": "get",
      "summary": "Read appearance.",
      "description": "Read the person's desktop appearance.",
      "mutates": false,
      "needs_root": false,
      "input_schema": { "type": "object", "properties": {}, "additionalProperties": false },
      "output_schema": { "type": "object", "properties": {} }
    },
    {
      "thing": "appearance",
      "act": "set",
      "summary": "Change appearance.",
      "description": "Change the person's desktop appearance.",
      "mutates": true,
      "needs_root": false,
      "input_schema": {
        "type": "object",
        "properties": {
          "theme": { "type": "string", "enum": ["dark", "light", "warm-paper"] }
        },
        "additionalProperties": false
      },
      "output_schema": { "type": "object", "properties": {} }
    },
    {
      "thing": "sample",
      "act": "ping",
      "summary": "Ping.",
      "description": "Ping test action.",
      "mutates": false,
      "needs_root": false,
      "input_schema": { "type": "object", "properties": {}, "additionalProperties": false },
      "output_schema": { "type": "object", "properties": {} }
    }
  ]
}"#;

#[test]
fn lever_makes_os_action_tools_from_description_and_enforces_mode_rules() {
    let dir = TempDir::new();
    let crowbar_bin = dir.0.join("crowbar");
    let state_file = dir.0.join("appearance-state.json");
    write_fake_crowbar(&crowbar_bin, APPEARANCE_DESCRIBE, &state_file);

    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [
                {
                    "match": "read appearance",
                    "steps": [
                        {
                            "kind": "mcp_call",
                            "id": "call_get",
                            "tool": "appearance_get",
                            "arguments": {},
                            "reply": "GOT={mcp_result}"
                        }
                    ]
                },
                {
                    "match": "set light",
                    "steps": [
                        {
                            "kind": "mcp_call",
                            "id": "call_set",
                            "tool": "appearance_set",
                            "arguments": { "theme": "light" },
                            "reply": "SET={mcp_result}"
                        }
                    ]
                },
                {
                    "match": "set warm",
                    "steps": [
                        {
                            "kind": "mcp_call",
                            "id": "call_set_warm",
                            "tool": "appearance_set",
                            "arguments": { "theme": "warm-paper" },
                            "reply": "SET={mcp_result}"
                        }
                    ]
                }
            ]
        }),
    );

    let uid = unsafe { libc::geteuid() };
    let extra = vec![
        "--harness".into(),
        STUB_BIN.into(),
        "--harness-name".into(),
        "Stub".into(),
        "--harness-arg".into(),
        "--script".into(),
        "--harness-arg".into(),
        script.to_str().unwrap().into(),
    ];
    let mut lever = RunningLever::start_with_env(
        &dir.0,
        uid,
        uid,
        &extra,
        &[("CROWBAR_BIN", crowbar_bin.to_str().unwrap())],
    );
    let mut client = handshake(&lever.person);
    client.set_read_timeout(Some(Duration::from_secs(10))).unwrap();

    // 1. In Ask first mode, read-only appearance_get runs with NO permission request.
    write_frame(&mut client, &json!({ "op": "send", "text": "read appearance" })).unwrap();
    let sent = read_frame(&mut client).unwrap();
    assert_eq!(sent["reply"], "sent");
    let tid = sent["thread"].as_str().unwrap().to_string();

    let mut saw_request = false;
    let mut got_text = String::new();
    loop {
        let frame = read_frame(&mut client).unwrap();
        if frame["event"] == "request" {
            saw_request = true;
        }
        if frame["event"] == "text" {
            got_text.push_str(frame["text"].as_str().unwrap_or(""));
        }
        if frame["event"] == "done" {
            break;
        }
    }
    assert!(
        !saw_request,
        "read-only appearance_get must be allowed by default in Ask first mode"
    );
    assert!(got_text.contains(r#""theme":"dark""#), "unexpected reply: {got_text}");

    // 2. In Ask first mode, mutating appearance_set asks before running; rejecting leaves state untouched.
    write_frame(
        &mut client,
        &json!({ "op": "send", "thread": tid, "text": "set light" }),
    )
    .unwrap();
    assert_eq!(read_frame(&mut client).unwrap()["reply"], "sent");
    let req = read_until(&mut client, |f| f["event"] == "request" && f["state"] == "waiting");
    let req_id = req["request"].as_str().unwrap().to_string();
    write_frame(
        &mut client,
        &json!({ "op": "answer", "thread": tid, "request": req_id, "answer": "no" }),
    )
    .unwrap();
    let _ = read_until(&mut client, |f| f["event"] == "stopped" || f["event"] == "done");
    assert!(!state_file.exists(), "rejected appearance_set must not invoke crowbar");

    // 3. Approving appearance_set runs crowbar and writes the new state.
    write_frame(
        &mut client,
        &json!({ "op": "send", "thread": tid, "text": "set light" }),
    )
    .unwrap();
    assert_eq!(read_frame(&mut client).unwrap()["reply"], "sent");
    let req2 = read_until(&mut client, |f| f["event"] == "request" && f["state"] == "waiting");
    let req2_id = req2["request"].as_str().unwrap().to_string();
    write_frame(
        &mut client,
        &json!({ "op": "answer", "thread": tid, "request": req2_id, "answer": "once" }),
    )
    .unwrap();
    let mut set_text = String::new();
    loop {
        let frame = read_frame(&mut client).unwrap();
        if frame["event"] == "text" {
            set_text.push_str(frame["text"].as_str().unwrap_or(""));
        }
        if frame["event"] == "done" {
            break;
        }
    }
    assert!(set_text.contains(r#""theme":"light""#), "unexpected reply: {set_text}");
    let saved: Value = serde_json::from_str(&fs::read_to_string(&state_file).unwrap()).unwrap();
    assert_eq!(saved["theme"], "light");

    // 4. Switching the thread to full-access (`build`) allows mutating appearance_set with no request.
    write_frame(
        &mut client,
        &json!({ "op": "set-mode", "thread": tid, "mode": "full-access" }),
    )
    .unwrap();
    let mode_reply = read_until(&mut client, |f| f["reply"] == "mode-set");
    assert_eq!(mode_reply["mode"], "full-access");

    write_frame(&mut client, &json!({ "op": "send", "thread": tid, "text": "set warm" })).unwrap();
    let _ = read_until(&mut client, |f| f["reply"] == "sent");
    let mut saw_request_in_full = false;
    let mut warm_text = String::new();
    loop {
        let frame = read_frame(&mut client).unwrap();
        if frame["event"] == "request" {
            saw_request_in_full = true;
        }
        if frame["event"] == "text" {
            warm_text.push_str(frame["text"].as_str().unwrap_or(""));
        }
        if frame["event"] == "done" {
            break;
        }
    }
    assert!(
        !saw_request_in_full,
        "full-access mode must allow appearance_set without asking"
    );
    assert!(
        warm_text.contains(r#""theme":"warm-paper""#),
        "unexpected reply: {warm_text}"
    );

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn lever_reloads_tools_and_permissions_when_crowbar_command_changes() {
    let dir = TempDir::new();
    let crowbar_bin = dir.0.join("crowbar");
    let state_file = dir.0.join("appearance-state.json");
    write_fake_crowbar(&crowbar_bin, APPEARANCE_DESCRIBE, &state_file);

    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [
                {
                    "match": "read appearance",
                    "steps": [
                        {
                            "kind": "mcp_call",
                            "id": "call_get",
                            "tool": "appearance_get",
                            "arguments": {},
                            "reply": "GOT={mcp_result}"
                        }
                    ]
                },
                {
                    "match": "run ping",
                    "steps": [
                        {
                            "kind": "mcp_call",
                            "id": "call_ping",
                            "tool": "sample_ping",
                            "arguments": {},
                            "reply": "PING={mcp_result}"
                        }
                    ]
                }
            ]
        }),
    );

    let uid = unsafe { libc::geteuid() };
    let extra = vec![
        "--harness".into(),
        STUB_BIN.into(),
        "--harness-name".into(),
        "Stub".into(),
        "--harness-arg".into(),
        "--script".into(),
        "--harness-arg".into(),
        script.to_str().unwrap().into(),
    ];
    let mut lever = RunningLever::start_with_env(
        &dir.0,
        uid,
        uid,
        &extra,
        &[("CROWBAR_BIN", crowbar_bin.to_str().unwrap())],
    );
    let mut client = handshake(&lever.person);
    client.set_read_timeout(Some(Duration::from_secs(10))).unwrap();

    // First turn starts the harness with the initial 2-action catalog.
    write_frame(&mut client, &json!({ "op": "send", "text": "read appearance" })).unwrap();
    let sent = read_frame(&mut client).unwrap();
    let tid = sent["thread"].as_str().unwrap().to_string();
    let _ = read_until(&mut client, |f| f["event"] == "done");

    // Replace the `crowbar` binary on disk with one that adds `sample ping`.
    write_fake_crowbar(&crowbar_bin, APPEARANCE_PLUS_PING_DESCRIBE, &state_file);

    // Wait briefly for Lever's inotify watch to reload the catalog and recycle the idle harness.
    let log_path = lever.state.join("lever.log");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let log_text = fs::read_to_string(&log_path).unwrap_or_default();
        if log_text.contains("reloaded 3 OS action tool(s)") {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "Lever did not reload crowbar actions after binary change; log:\n{log_text}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }

    // Now the newly added read-only `sample_ping` tool is listed and allowed in Ask first without asking!
    write_frame(&mut client, &json!({ "op": "send", "thread": tid, "text": "run ping" })).unwrap();
    assert_eq!(read_frame(&mut client).unwrap()["reply"], "sent");
    let mut saw_request = false;
    let mut ping_text = String::new();
    loop {
        let frame = read_frame(&mut client).unwrap();
        if frame["event"] == "request" {
            saw_request = true;
        }
        if frame["event"] == "text" {
            ping_text.push_str(frame["text"].as_str().unwrap_or(""));
        }
        if frame["event"] == "done" {
            break;
        }
    }
    assert!(!saw_request, "newly added read-only tool must be allowed in Ask first");
    assert!(ping_text.contains(r#""pong":true"#), "unexpected reply: {ping_text}");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

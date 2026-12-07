// SPDX-License-Identifier: MIT
//! Integration tests verifying that Lever discovers OS actions from `crowbar describe`,
//! exposes them on its `crowbar` MCP server, enforces OpenCode `ask-first` vs `build`
//! mode rules, and reloads when the `crowbar` command changes on disk.

use crate::common;

use common::fake_root_helper::{FakeRootHelper, result_of};
use common::{BIN, RunningLever, STUB_BIN, TempDir, handshake, read_frame, read_until, write_frame, write_script};
use serde_json::{Value, json};
use std::fs;
use std::io::Write;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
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

const FOUR_KINDS_DESCRIBE: &str = r#"{
  "schema_version": 1,
  "actions": [
    {
      "thing": "appearance",
      "act": "get",
      "summary": "Read appearance.",
      "description": "Read-only non-root action.",
      "mutates": false,
      "needs_root": false,
      "input_schema": { "type": "object", "properties": {}, "additionalProperties": false },
      "output_schema": { "type": "object", "properties": {} }
    },
    {
      "thing": "appearance",
      "act": "set",
      "summary": "Change appearance.",
      "description": "Mutating non-root action.",
      "mutates": true,
      "needs_root": false,
      "input_schema": {
        "type": "object",
        "properties": { "theme": { "type": "string" } },
        "additionalProperties": false
      },
      "output_schema": { "type": "object", "properties": {} }
    },
    {
      "thing": "snapshots",
      "act": "list",
      "summary": "List system snapshots.",
      "description": "Read-only root action.",
      "mutates": false,
      "needs_root": true,
      "input_schema": { "type": "object", "properties": {}, "additionalProperties": false },
      "output_schema": { "type": "object", "properties": {} }
    },
    {
      "thing": "software",
      "act": "install",
      "summary": "Install a package.",
      "description": "Mutating root action.",
      "mutates": true,
      "needs_root": true,
      "input_schema": {
        "type": "object",
        "properties": { "name": { "type": "string" } },
        "additionalProperties": false
      },
      "output_schema": { "type": "object", "properties": {} }
    }
  ]
}"#;

fn write_four_kind_crowbar(path: &Path, describe_env_log: &Path, call_log: &Path) {
    let tmp = path.with_extension("tmp");
    let script = format!(
        r#"#!/bin/sh
set -eu
if [ "$1" = "describe" ]; then
  printf '%s\n' "${{CROWBAR_THREAD_ID:-UNSET}}" >> "{desc_log}"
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
CG=$(sed -n 's/^0:://p' /proc/self/cgroup 2>/dev/null || true)
TID="${{CROWBAR_THREAD_ID:-UNSET}}"
MCP_LEAK="${{CROWBAR_MCP_SOCKET:-}}${{CROWBAR_MCP_AUTH:-}}${{CROWBAR_MCP_SESSION:-}}${{CROWBAR_MCP_META_SESSION_KEY:-}}"
printf '%s %s thread=%s cgroup=%s leak=%s\n' "$THING" "$ACT" "$TID" "$CG" "${{MCP_LEAK:-NONE}}" >> "{calls}"
printf '{{"action":"%s_%s","thread":"%s","cgroup":"%s","leak":"%s"}}\n' "$THING" "$ACT" "$TID" "$CG" "${{MCP_LEAK:-NONE}}"
"#,
        desc_log = describe_env_log.display(),
        calls = call_log.display(),
        describe = FOUR_KINDS_DESCRIBE
    );
    fs::write(&tmp, script).unwrap();
    fs::set_permissions(&tmp, fs::Permissions::from_mode(0o755)).unwrap();
    fs::rename(&tmp, path).unwrap();
}

#[test]
fn four_kind_actions_avoid_double_prompt_and_pass_thread_id_end_to_end() {
    let dir = TempDir::new();
    let crowbar_bin = dir.0.join("crowbar");
    let describe_log = dir.0.join("describe-env.log");
    let call_log = dir.0.join("calls.log");
    let env_out = dir.0.join("harness-env.json");
    write_four_kind_crowbar(&crowbar_bin, &describe_log, &call_log);

    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "models": [{ "id": "stub/stub-1", "name": "Stub One" }],
            "turns": [
                {
                    "match": "call-readonly",
                    "steps": [{
                        "kind": "mcp_call",
                        "id": "c_get",
                        "tool": "appearance_get",
                        "arguments": {},
                        "reply": "{mcp_result}"
                    }]
                },
                {
                    "match": "call-root-readonly",
                    "steps": [{
                        "kind": "mcp_call",
                        "id": "c_snap",
                        "tool": "snapshots_list",
                        "arguments": {},
                        "reply": "{mcp_result}"
                    }]
                },
                {
                    "match": "call-root-mutating",
                    "steps": [{
                        "kind": "mcp_call",
                        "id": "c_inst",
                        "tool": "software_install",
                        "arguments": { "packages": ["ripgrep"] },
                        "reply": "{mcp_result}"
                    }]
                },
                {
                    "match": "call-nonroot-mutating",
                    "steps": [{
                        "kind": "mcp_call",
                        "id": "c_set",
                        "tool": "appearance_set",
                        "arguments": { "theme": "light" },
                        "reply": "{mcp_result}"
                    }]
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
        "--harness-arg".into(),
        "--env-out".into(),
        "--harness-arg".into(),
        env_out.to_str().unwrap().into(),
    ];
    // An action that changes the system as root reaches the root helper
    // from Lever, tagged as the thread's (#566).
    let root = FakeRootHelper::always_yes(&dir.0.join("root-helper.sock"));
    // Seed a stray CROWBAR_THREAD_ID in Lever's own environment to prove
    // `crowbar describe` and Probe harnesses strip it.
    let mut lever = RunningLever::start_with_env(
        &dir.0,
        uid,
        uid,
        &extra,
        &[
            ("CROWBAR_BIN", crowbar_bin.to_str().unwrap()),
            ("CROWBAR_THREAD_ID", "stale-outer-thread"),
            ("CROWBAR_ROOT_HELPER_SOCKET", root.path.to_str().unwrap()),
        ],
    );
    let mut client = handshake(&lever.person);
    client.set_read_timeout(Some(Duration::from_secs(10))).unwrap();

    // `crowbar describe` must never inherit a stale CROWBAR_THREAD_ID.
    let desc_lines = fs::read_to_string(&describe_log).unwrap();
    assert!(
        desc_lines.lines().all(|l| l == "UNSET"),
        "crowbar describe must not receive CROWBAR_THREAD_ID: {desc_lines:?}"
    );

    // Probe harness (`models`) must also have CROWBAR_THREAD_ID unset.
    write_frame(&mut client, &json!({ "op": "models" })).unwrap();
    let models = read_frame(&mut client).unwrap();
    assert_eq!(models["reply"], "models");
    let probe_env: Value = serde_json::from_str(&fs::read_to_string(&env_out).unwrap()).unwrap();
    assert!(
        probe_env["CROWBAR_THREAD_ID"].is_null(),
        "probe harness must not receive CROWBAR_THREAD_ID: {probe_env}"
    );

    let run_no_request = |client: &mut std::os::unix::net::UnixStream, thread: Option<&str>, prompt: &str| {
        write_frame(client, &json!({ "op": "send", "thread": thread, "text": prompt })).unwrap();
        let sent = read_frame(client).unwrap();
        assert_eq!(sent["reply"], "sent", "{sent}");
        let tid = sent["thread"].as_str().unwrap().to_string();
        let mut saw_request = false;
        let mut text = String::new();
        loop {
            let frame = read_frame(client).unwrap();
            if frame["event"] == "request" {
                saw_request = true;
            }
            if frame["event"] == "text" {
                text.push_str(frame["text"].as_str().unwrap_or(""));
            }
            if frame["event"] == "done" {
                break;
            }
        }
        assert!(
            !saw_request,
            "prompt '{prompt}' must run without a harness permission request in Ask first"
        );
        // crowbar answers with JSON; an act as root with what it did.
        let payload: Value = serde_json::from_str(&text).unwrap_or_else(|_| result_of(&text));
        (tid, payload)
    };

    // 1. Read-only non-root (`appearance_get`): allowed in Ask first, receives thread A's ID.
    let (tid_a, out_get) = run_no_request(&mut client, None, "call-readonly");
    assert_eq!(out_get["action"], "appearance_get");
    assert_eq!(out_get["thread"], tid_a);
    assert_eq!(out_get["leak"], "NONE");

    // Thread A's harness process itself also receives CROWBAR_THREAD_ID == tid_a.
    let thread_a_env: Value = serde_json::from_str(&fs::read_to_string(&env_out).unwrap()).unwrap();
    assert_eq!(thread_a_env["CROWBAR_THREAD_ID"], tid_a);

    // 2. Read-only needing root (`snapshots_list`): allowed in Ask first, receives thread A's ID.
    let (_, out_snap) = run_no_request(&mut client, Some(&tid_a), "call-root-readonly");
    assert_eq!(out_snap["action"], "snapshots_list");
    assert_eq!(out_snap["thread"], tid_a);
    assert_eq!(out_snap["leak"], "NONE");

    // 3. Mutating needing root (`software_install`): allowed in Ask first (no double-prompt:
    //    Fulcrum asks), and reaches the root helper tagged with thread A's ID, not crowbar.
    let calls_before_root = fs::read_to_string(&call_log).unwrap().lines().count();
    let (_, out_inst_a) = run_no_request(&mut client, Some(&tid_a), "call-root-mutating");
    assert_eq!(out_inst_a["action"], "software_install");
    assert_eq!(out_inst_a["thread"], tid_a);
    assert_eq!(out_inst_a["leak"], "NONE");
    assert_eq!(
        fs::read_to_string(&call_log).unwrap().lines().count(),
        calls_before_root
    );
    assert_eq!(root.requests()[0]["act"]["args"], json!({ "packages": ["ripgrep"] }));

    // 4. Non-root mutating (`appearance_set`): still asks in Ask first; rejecting skips crowbar,
    //    approving runs crowbar with thread A's ID.
    let calls_before_reject = fs::read_to_string(&call_log).unwrap().lines().count();
    write_frame(
        &mut client,
        &json!({ "op": "send", "thread": tid_a, "text": "call-nonroot-mutating" }),
    )
    .unwrap();
    assert_eq!(read_frame(&mut client).unwrap()["reply"], "sent");
    let req = read_until(&mut client, |f| f["event"] == "request" && f["state"] == "waiting");
    write_frame(
        &mut client,
        &json!({ "op": "answer", "thread": tid_a, "request": req["request"], "answer": "no" }),
    )
    .unwrap();
    let _ = read_until(&mut client, |f| f["event"] == "stopped" || f["event"] == "done");
    assert_eq!(
        fs::read_to_string(&call_log).unwrap().lines().count(),
        calls_before_reject,
        "rejected appearance_set must not invoke crowbar"
    );

    write_frame(
        &mut client,
        &json!({ "op": "send", "thread": tid_a, "text": "call-nonroot-mutating" }),
    )
    .unwrap();
    assert_eq!(read_frame(&mut client).unwrap()["reply"], "sent");
    let req2 = read_until(&mut client, |f| f["event"] == "request" && f["state"] == "waiting");
    write_frame(
        &mut client,
        &json!({ "op": "answer", "thread": tid_a, "request": req2["request"], "answer": "once" }),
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
    let out_set: Value = serde_json::from_str(&set_text).unwrap();
    assert_eq!(out_set["action"], "appearance_set");
    assert_eq!(out_set["thread"], tid_a);

    // 5. A second thread gets its own distinct CROWBAR_THREAD_ID.
    let (tid_b, out_inst_b) = run_no_request(&mut client, None, "call-root-mutating");
    assert_ne!(tid_a, tid_b);
    assert_eq!(out_inst_b["action"], "software_install");
    assert_eq!(out_inst_b["thread"], tid_b);

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn person_opencode_rules_override_default_allow_on_root_actions() {
    let dir = TempDir::new();
    let crowbar_bin = dir.0.join("crowbar");
    let describe_log = dir.0.join("describe-env.log");
    let call_log = dir.0.join("calls.log");
    write_four_kind_crowbar(&crowbar_bin, &describe_log, &call_log);

    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [
                {
                    "match": "install-pkg",
                    "steps": [{
                        "kind": "mcp_call",
                        "id": "c_inst",
                        "tool": "software_install",
                        "arguments": { "packages": ["ripgrep"] },
                        "reply": "{mcp_result}"
                    }]
                },
                {
                    "match": "list-snaps",
                    "steps": [{
                        "kind": "mcp_call",
                        "id": "c_snap",
                        "tool": "snapshots_list",
                        "arguments": {},
                        "reply": "{mcp_result}"
                    }]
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
    let root = FakeRootHelper::always_yes(&dir.0.join("root-helper.sock"));
    let mut lever = RunningLever::start_with_env(
        &dir.0,
        uid,
        uid,
        &extra,
        &[
            ("CROWBAR_BIN", crowbar_bin.to_str().unwrap()),
            (
                "OPENCODE_CONFIG_CONTENT",
                r#"{"permission":{"crowbar_software_install":"ask","crowbar_snapshots_list":"deny"}}"#,
            ),
            ("CROWBAR_ROOT_HELPER_SOCKET", root.path.to_str().unwrap()),
        ],
    );
    let mut client = handshake(&lever.person);
    client.set_read_timeout(Some(Duration::from_secs(10))).unwrap();

    // Person asked to prompt on `crowbar_software_install`: Ask first must ask.
    write_frame(&mut client, &json!({ "op": "send", "text": "install-pkg" })).unwrap();
    let sent = read_frame(&mut client).unwrap();
    assert_eq!(sent["reply"], "sent");
    let tid = sent["thread"].as_str().unwrap().to_string();
    let req = read_until(&mut client, |f| f["event"] == "request" && f["state"] == "waiting");
    write_frame(
        &mut client,
        &json!({ "op": "answer", "thread": tid, "request": req["request"], "answer": "once" }),
    )
    .unwrap();
    let mut inst_text = String::new();
    loop {
        let frame = read_frame(&mut client).unwrap();
        if frame["event"] == "text" {
            inst_text.push_str(frame["text"].as_str().unwrap_or(""));
        }
        if frame["event"] == "done" {
            break;
        }
    }
    let out_inst: Value = result_of(&inst_text);
    assert_eq!(out_inst["action"], "software_install");
    assert_eq!(out_inst["thread"], tid);

    // Person denied `crowbar_snapshots_list`: denied without calling crowbar.
    let calls_before_deny = fs::read_to_string(&call_log).unwrap_or_default().lines().count();
    write_frame(
        &mut client,
        &json!({ "op": "send", "thread": tid, "text": "list-snaps" }),
    )
    .unwrap();
    assert_eq!(read_frame(&mut client).unwrap()["reply"], "sent");
    let mut saw_request = false;
    loop {
        let frame = read_frame(&mut client).unwrap();
        if frame["event"] == "request" {
            saw_request = true;
        }
        if frame["event"] == "done" {
            break;
        }
    }
    assert!(!saw_request, "denied tool must not raise a permission request");
    assert_eq!(
        fs::read_to_string(&call_log).unwrap_or_default().lines().count(),
        calls_before_deny,
        "denied snapshots_list must not invoke crowbar"
    );

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

fn proc_cgroup_path(pid: u32) -> Option<String> {
    let content = fs::read_to_string(format!("/proc/{pid}/cgroup")).ok()?;
    content
        .lines()
        .find_map(|line| line.strip_prefix("0::").map(str::to_string))
}

struct DelegatedCgroupGuard {
    root: PathBuf,
    lever_leaf: PathBuf,
}

impl DelegatedCgroupGuard {
    fn try_create() -> Option<Self> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let rel = proc_cgroup_path(std::process::id())?;
        let trimmed = rel.trim_start_matches('/');
        if trimmed.is_empty() {
            return None;
        }
        let own = PathBuf::from("/sys/fs/cgroup").join(trimmed);
        let parent = own.parent()?;
        let uid = unsafe { libc::geteuid() };
        let meta = fs::metadata(parent).ok()?;
        if meta.uid() != uid {
            return None;
        }
        fs::OpenOptions::new().write(true).open(own.join("cgroup.procs")).ok()?;
        fs::OpenOptions::new()
            .write(true)
            .open(parent.join("cgroup.procs"))
            .ok()?;

        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = parent.join(format!("crowbar-lever-act-test-{}-{n}", std::process::id()));
        let lever_leaf = root.join("lever");
        let _ = fs::remove_dir(&lever_leaf);
        let _ = fs::remove_dir(&root);
        fs::create_dir(&root).ok()?;
        if fs::create_dir(&lever_leaf).is_err() {
            let _ = fs::remove_dir(&root);
            return None;
        }
        Some(Self { root, lever_leaf })
    }
}

impl Drop for DelegatedCgroupGuard {
    fn drop(&mut self) {
        let _ = fs::write(self.root.join("cgroup.kill"), "1\n");
        let deadline = Instant::now() + Duration::from_secs(2);
        let threads_dir = self.root.join("threads");
        while Instant::now() < deadline {
            if let Ok(entries) = fs::read_dir(&threads_dir) {
                for entry in entries.flatten() {
                    let _ = fs::remove_dir(entry.path());
                }
            }
            let _ = fs::remove_dir(&threads_dir);
            let _ = fs::remove_dir(&self.lever_leaf);
            if fs::remove_dir(&self.root).is_ok() || !self.root.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

#[test]
fn crowbar_tool_call_runs_in_threads_real_cgroup_v2_when_delegated() {
    let Some(cg) = DelegatedCgroupGuard::try_create() else {
        let _ = writeln!(
            std::io::stderr(),
            "skipping real cgroup v2 action test: no writable delegated cgroup v2 parent in this environment"
        );
        return;
    };

    let dir = TempDir::new();
    let crowbar_bin = dir.0.join("crowbar");
    let describe_log = dir.0.join("describe-env.log");
    let call_log = dir.0.join("calls.log");
    write_four_kind_crowbar(&crowbar_bin, &describe_log, &call_log);

    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [
                {
                    "match": "install-pkg",
                    "steps": [{
                        "kind": "mcp_call",
                        "id": "c_snap",
                        "tool": "snapshots_list",
                        "arguments": {},
                        "reply": "{mcp_result}"
                    }]
                }
            ]
        }),
    );

    let state = dir.0.join("state");
    let surface_dir = dir.0.join("surface-dir");
    let person_dir = dir.0.join("person-dir");
    fs::create_dir_all(&surface_dir).unwrap();
    let surface = surface_dir.join("surface");
    let person = person_dir.join("person");
    let uid = unsafe { libc::geteuid() };

    let settings_path = dir.0.join("lever-settings.json");
    fs::write(
        &settings_path,
        serde_json::to_vec(&json!({
            "version": 1,
            "instances": [{
                "id": "opencode",
                "kind": "opencode",
                "name": "Stub",
                "accent": "#8a7a6a",
                "enabled": true,
                "program": STUB_BIN,
                "args": ["--script", script.to_str().unwrap()],
            }]
        }))
        .unwrap(),
    )
    .unwrap();

    let mut cmd = Command::new(BIN);
    cmd.args([
        "--state",
        state.to_str().unwrap(),
        "--surface-socket",
        surface.to_str().unwrap(),
        "--shell-uid",
        &uid.to_string(),
        "--person-socket",
        person.to_str().unwrap(),
        "--person-uid",
        &uid.to_string(),
        "--cgroup-dir",
        cg.root.to_str().unwrap(),
        "--settings",
        settings_path.to_str().unwrap(),
    ]);
    let home = dir.0.join("lever-home");
    cmd.env("HOME", &home)
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("XDG_DATA_HOME", home.join(".local/share"))
        .env("XDG_RUNTIME_DIR", dir.0.join("runtime"))
        .env_remove("DBUS_SESSION_BUS_ADDRESS")
        .env("CROWBAR_BIN", &crowbar_bin);
    for key in [
        "OPENCODE_CONFIG",
        "OPENCODE_CONFIG_DIR",
        "OPENCODE_CONFIG_CONTENT",
        "OPENCODE_DB",
    ] {
        cmd.env_remove(key);
    }

    let procs_file = fs::OpenOptions::new()
        .write(true)
        .open(cg.lever_leaf.join("cgroup.procs"))
        .expect("open lever leaf cgroup.procs");
    // SAFETY: only async-signal-safe `write(2)` runs in `pre_exec`.
    unsafe {
        use std::os::unix::io::AsRawFd;
        let procs_fd = procs_file.as_raw_fd();
        cmd.pre_exec(move || {
            let mut written = 0;
            let bytes = b"0\n";
            while written < bytes.len() {
                let n = libc::write(procs_fd, bytes[written..].as_ptr().cast(), bytes.len() - written);
                if n < 0 {
                    let err = std::io::Error::last_os_error();
                    if err.kind() == std::io::ErrorKind::Interrupted {
                        continue;
                    }
                    return Err(err);
                }
                written += n as usize;
            }
            Ok(())
        });
    }

    let child: Child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn crowbar-lever inside delegated cgroup");
    drop(procs_file);

    let mut lever = RunningLever {
        child: Some(child),
        state,
        surface,
        person,
    };
    lever.wait_for_sockets();

    let mut client = handshake(&lever.person);
    client.set_read_timeout(Some(Duration::from_secs(10))).unwrap();

    write_frame(&mut client, &json!({ "op": "send", "text": "install-pkg" })).unwrap();
    let sent = read_frame(&mut client).unwrap();
    assert_eq!(sent["reply"], "sent");
    let tid = sent["thread"].as_str().unwrap().to_string();

    let mut saw_request = false;
    let mut text = String::new();
    loop {
        let frame = read_frame(&mut client).unwrap();
        if frame["event"] == "request" {
            saw_request = true;
        }
        if frame["event"] == "text" {
            text.push_str(frame["text"].as_str().unwrap_or(""));
        }
        if frame["event"] == "done" {
            break;
        }
    }
    assert!(!saw_request, "root action must not double-prompt in Ask first");
    // A root query runs crowbar in the thread's control group, where the
    // root helper reads which thread asked.
    let out: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(out["action"], "snapshots_list");
    assert_eq!(out["thread"], tid);
    let cg_path = out["cgroup"].as_str().unwrap();
    let expected_suffix = format!("/threads/{tid}");
    assert!(
        cg_path.ends_with(&expected_suffix),
        "crowbar tool call must run in thread's cgroup (expected suffix {expected_suffix}, got {cg_path})"
    );

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn subagent_os_action_mcp_call_passes_owning_threads_id() {
    use common::fake_harness::FakeHarnessHandle;
    use crowbar_lever::harness::{HarnessCapabilities, HarnessConfig, HarnessDialect, HarnessEvent};
    use crowbar_lever::log::Log;
    use crowbar_lever::service::{
        DEFAULT_DISCOVERY_DEBOUNCE, DEFAULT_IDLE_TIMEOUT, DEFAULT_STOP_TIMEOUT, DEFAULT_WAKE_QUIET, Service, unix_now,
    };
    use crowbar_lever::store::Store;

    let dir = TempDir::new();
    let crowbar_bin = dir.0.join("crowbar");
    let describe_log = dir.0.join("describe-env.log");
    let call_log = dir.0.join("calls.log");
    write_four_kind_crowbar(&crowbar_bin, &describe_log, &call_log);

    let db_path = dir.0.join("lever.db");
    let log_path = dir.0.join("lever.log");
    let tool_sock = dir.0.join("tool.sock");
    let store = Store::open(&db_path, unix_now()).unwrap();
    let mut log = Log::open(log_path).unwrap();
    let handle = FakeHarnessHandle::new(HarnessCapabilities {
        supports_modes: true,
        supports_steering: true,
        supports_list_sessions: true,
        supports_load_session: true,
        supports_delete_session: true,
        supports_prompt_images: false,
        holds_prompt_during_subagent_request: true,
    });
    let cfg = HarnessConfig {
        id: "fake".into(),
        name: "Fake".into(),
        program: "fake-harness".into(),
        args: Vec::new(),
        env: Vec::new(),
        watch_paths: Vec::new(),
        dialect: Some(HarnessDialect::GenericAcp),
    };
    let mut svc = Service::new(
        store,
        Some(cfg),
        Box::new(handle.factory()),
        None,
        None,
        tool_sock,
        DEFAULT_IDLE_TIMEOUT,
        DEFAULT_STOP_TIMEOUT,
        DEFAULT_WAKE_QUIET,
        DEFAULT_DISCOVERY_DEBOUNCE,
    );
    svc.set_crowbar_bin_for_test(crowbar_bin);
    let root = FakeRootHelper::always_yes(&dir.0.join("root-helper.sock"));
    svc.set_root_helper_socket(root.path.clone());

    let sent = svc.handle_request(1, true, false, &json!({ "op": "send", "text": "hello" }), &mut log);
    let tid = sent.reply.unwrap()["thread"].as_str().unwrap().to_string();
    handle.set_session_mode("s-parent", "ask-first");
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(&mut log);
    handle.push_event(HarnessEvent::SessionReady {
        thread_id: tid.clone(),
        session_id: "s-parent".into(),
        afresh: false,
        catalog: None,
        current_model: None,
    });
    svc.on_harness_readable(&mut log);

    let servers = handle.mcp_servers_for(&tid);
    let auth = servers[0]
        .env
        .iter()
        .find(|(k, _)| k == crowbar_lever::mcp::ENV_MCP_AUTH)
        .unwrap()
        .1
        .clone();
    let session_tok = servers[0]
        .env
        .iter()
        .find(|(k, _)| k == crowbar_lever::mcp::ENV_MCP_SESSION)
        .unwrap()
        .1
        .clone();

    // Register a live subagent owned by `tid`.
    handle.register_subagent("s-sub", None);
    handle.push_event(HarnessEvent::SubagentUpdated {
        thread_id: tid.clone(),
        harness_subagent_id: "s-sub".into(),
        title: Some("Helper".into()),
        state: Some("working".into()),
        error: None,
        from_launcher: false,
    });
    svc.on_harness_readable(&mut log);

    // Subagent calls a `needs_root` OS action via `_meta`: the root helper must
    // receive the owning parent thread's ID, not the subagent's session ID.
    let sub_call = svc.handle_request(
        99,
        false,
        true,
        &json!({
            "op": "mcp-call",
            "auth": auth,
            "session": session_tok,
            "meta_session": "s-sub",
            "tool": "software_install",
            "arguments": { "packages": ["ripgrep"] }
        }),
        &mut log,
    );
    // The reply waits for the person's answer, and comes on a later wake.
    assert!(sub_call.reply.is_none(), "an act as root waits for the person");
    let deadline = Instant::now() + Duration::from_secs(5);
    let reply = loop {
        let woke = svc.on_wake(&mut log);
        if let Some(reply) = woke.replies.into_iter().find(|r| r.peer_id == 99) {
            break reply.message;
        }
        assert!(Instant::now() < deadline, "the act as root was never answered");
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(reply["ok"], true, "{reply}");
    let out: Value = result_of(reply["text"].as_str().unwrap());
    assert_eq!(out["action"], "software_install");
    assert_eq!(out["thread"], tid);
    assert_eq!(out["leak"], "NONE");
}

#[test]
fn slow_non_root_os_action_does_not_block_lever_event_loop() {
    let dir = TempDir::new();
    let crowbar_bin = dir.0.join("crowbar");
    let script_body = r#"#!/bin/sh
set -eu
if [ "$1" = "describe" ]; then
  cat <<'EOF'
{
  "schema_version": 1,
  "actions": [
    {
      "thing": "sample",
      "act": "slow",
      "summary": "Slow action.",
      "description": "Slow non-root action.",
      "mutates": false,
      "needs_root": false,
      "input_schema": { "type": "object", "properties": {}, "additionalProperties": false },
      "output_schema": { "type": "object", "properties": {} }
    }
  ]
}
EOF
  exit 0
fi
sleep 0.6
printf '{"done":true}\n'
"#;
    fs::write(&crowbar_bin, script_body).unwrap();
    fs::set_permissions(&crowbar_bin, fs::Permissions::from_mode(0o755)).unwrap();

    let script = write_script(
        &dir.0,
        &json!({
            "turns": [{
                "match": "go slow",
                "steps": [{
                    "kind": "mcp_call",
                    "id": "call_slow",
                    "tool": "sample_slow",
                    "arguments": {},
                    "reply": "SLOW={mcp_result}"
                }]
            }]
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
    let lever = RunningLever::start_with_env(
        &dir.0,
        uid,
        uid,
        &extra,
        &[("CROWBAR_BIN", crowbar_bin.to_str().unwrap())],
    );
    let mut client = handshake(&lever.person);
    client.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    write_frame(&mut client, &json!({ "op": "send", "text": "go slow" })).unwrap();
    let sent = read_frame(&mut client).unwrap();
    assert_eq!(sent["reply"], "sent");

    // While the 600ms OS action is in flight, a separate person client gets a
    // fast reply on `list` instead of being blocked by the worker child.
    std::thread::sleep(Duration::from_millis(120));
    let mut probe = handshake(&lever.person);
    probe.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let started = Instant::now();
    write_frame(&mut probe, &json!({ "op": "list" })).unwrap();
    let list_reply = read_frame(&mut probe).unwrap();
    assert_eq!(list_reply["reply"], "list");
    assert!(
        started.elapsed() < Duration::from_millis(300),
        "Lever event loop was blocked by slow OS action: {:?}",
        started.elapsed()
    );

    let mut text = String::new();
    loop {
        let frame = read_frame(&mut client).unwrap();
        if frame["event"] == "text" {
            text.push_str(frame["text"].as_str().unwrap_or(""));
        }
        if frame["event"] == "done" {
            break;
        }
    }
    assert!(text.contains(r#""done":true"#), "unexpected reply: {text}");
}

#[test]
fn stop_cancels_in_flight_slow_non_root_os_action_and_kills_child() {
    let dir = TempDir::new();
    let crowbar_bin = dir.0.join("crowbar");
    let pid_file = dir.0.join("child.pid");
    let script_body = format!(
        r#"#!/bin/sh
if [ "$1" = "describe" ]; then
  cat <<'EOF'
{{
  "schema_version": 1,
  "actions": [
    {{
      "thing": "sample",
      "act": "hang",
      "summary": "Hanging action.",
      "description": "Slow non-root action for cancel test.",
      "mutates": false,
      "needs_root": false,
      "input_schema": {{ "type": "object", "properties": {{}}, "additionalProperties": false }},
      "output_schema": {{ "type": "object", "properties": {{}} }}
    }}
  ]
}}
EOF
  exit 0
fi
printf '%s\n' "$$" > "{pid}"
exec sleep 30
"#,
        pid = pid_file.display()
    );
    fs::write(&crowbar_bin, script_body).unwrap();
    fs::set_permissions(&crowbar_bin, fs::Permissions::from_mode(0o755)).unwrap();

    let script = write_script(
        &dir.0,
        &json!({
            "turns": [{
                "match": "hang now",
                "steps": [{
                    "kind": "mcp_call",
                    "id": "call_hang",
                    "tool": "sample_hang",
                    "arguments": {},
                    "reply": "HANG={mcp_result}"
                }]
            }]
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
    let lever = RunningLever::start_with_env(
        &dir.0,
        uid,
        uid,
        &extra,
        &[("CROWBAR_BIN", crowbar_bin.to_str().unwrap())],
    );
    let mut client = handshake(&lever.person);
    client.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    write_frame(&mut client, &json!({ "op": "send", "text": "hang now" })).unwrap();
    let sent = read_frame(&mut client).unwrap();
    assert_eq!(sent["reply"], "sent");
    let thread_id = sent["thread"].as_str().unwrap().to_string();

    // Wait until the crowbar child has started and written its PID.
    let deadline = Instant::now() + Duration::from_secs(5);
    let child_pid: i32 = loop {
        if let Ok(raw) = fs::read_to_string(&pid_file)
            && let Ok(pid) = raw.trim().parse::<i32>()
        {
            break pid;
        }
        assert!(Instant::now() < deadline, "crowbar child did not start in time");
        std::thread::sleep(Duration::from_millis(20));
    };

    // Stop the thread; Lever should cancel the in-flight action and terminate the child promptly.
    let stop_started = Instant::now();
    write_frame(&mut client, &json!({ "op": "stop", "thread": thread_id })).unwrap();
    let mut got_stop_reply = false;
    let mut got_stopped_event = false;
    while !(got_stop_reply && got_stopped_event) {
        let frame = read_frame(&mut client).unwrap();
        if frame.get("reply").and_then(Value::as_str) == Some("ok") {
            got_stop_reply = true;
        }
        if matches!(
            frame.get("event").and_then(Value::as_str),
            Some("stopped" | "done" | "failed")
        ) {
            got_stopped_event = true;
        }
    }
    assert!(
        stop_started.elapsed() < Duration::from_secs(3),
        "stop took too long: {:?}",
        stop_started.elapsed()
    );

    // Child process must exit promptly (not linger for 30s).
    let kill_deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let alive = unsafe { libc::kill(child_pid, 0) } == 0;
        if !alive {
            break;
        }
        assert!(
            Instant::now() < kill_deadline,
            "cancelled crowbar child {child_pid} stayed alive"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
}

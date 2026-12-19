use crate::common::{RunningLever, TempDir, handshake, my_uid, read_frame, write_frame};
use crowbar_lever::settings::{LeverSettings, write_settings_file};
use crowbar_protocol::lever::{CapabilitySettings, CapabilityTarget, HarnessInstanceConfig, HarnessKind};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn sample_jpeg_bytes() -> Vec<u8> {
    let img = image::RgbImage::from_pixel(16, 12, image::Rgb([40, 180, 120]));
    let mut out = Vec::new();
    image::DynamicImage::ImageRgb8(img)
        .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Jpeg)
        .unwrap();
    out
}

fn write_scripted_agy_stub(dir: &Path, report_path: &Path, jpeg_path: &Path, request_shell: bool) -> PathBuf {
    let script_path = dir.join("scripted-agy");
    let script = format!(
        r#"#!/usr/bin/env python3
import json
import os
import shutil
import sys

if "--version" in sys.argv[1:]:
    print("1.6.1")
    sys.exit(0)

report_path = {report_path:?}
jpeg_source = {jpeg_path:?}
request_shell = {request_shell}

cwd = os.getcwd()
gemini_dir = None
agent_name = None
args = sys.argv[1:]
for idx, arg in enumerate(args):
    if arg == "--gemini-dir" and idx + 1 < len(args):
        gemini_dir = args[idx + 1]
    elif arg == "--agent" and idx + 1 < len(args):
        agent_name = args[idx + 1]

settings = {{}}
agent_md = ""
if gemini_dir:
    with open(os.path.join(gemini_dir, "antigravity-cli", "settings.json"), "r", encoding="utf-8") as fh:
        settings = json.load(fh)
    if agent_name:
        with open(os.path.join(gemini_dir, "config", "agents", agent_name, "agent.md"), "r", encoding="utf-8") as fh:
            agent_md = fh.read()

report = {{
    "args": args,
    "cwd": cwd,
    "cwd_mode": oct(os.stat(cwd).st_mode & 0o777),
    "home": os.environ.get("HOME"),
    "xdg_config": os.environ.get("XDG_CONFIG_HOME"),
    "xdg_cache": os.environ.get("XDG_CACHE_HOME"),
    "xdg_data": os.environ.get("XDG_DATA_HOME"),
    "has_crowbar_env": any(k.startswith("CROWBAR_") for k in os.environ),
    "has_wayland": "WAYLAND_DISPLAY" in os.environ,
    "settings": settings,
    "agent_md": agent_md,
    "mcp_servers": None,
    "model_set": None,
    "permission_outcome": None,
}}

def send(msg):
    sys.stdout.write(json.dumps(msg) + "\n")
    sys.stdout.flush()

def save_report():
    with open(report_path, "w", encoding="utf-8") as fh:
        json.dump(report, fh)

session_id = "scripted-agy-ephem-1"
prompt_id = None

for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    msg = json.loads(raw)
    method = msg.get("method")
    msg_id = msg.get("id")
    params = msg.get("params") or {{}}

    if method == "initialize":
        send({{
            "jsonrpc": "2.0",
            "id": msg_id,
            "result": {{
                "protocolVersion": 1,
                "agentInfo": {{"name": "Antigravity ACP Server", "version": "1.6.1"}},
                "agentCapabilities": {{
                    "loadSession": True,
                    "sessionCapabilities": {{"list": {{}}, "close": {{}}}},
                }},
            }},
        }})
    elif method == "session/new":
        report["mcp_servers"] = params.get("mcpServers", [])
        save_report()
        send({{
            "jsonrpc": "2.0",
            "id": msg_id,
            "result": {{
                "sessionId": session_id,
                "configOptions": [
                    {{
                        "id": "model",
                        "name": "Model",
                        "category": "model",
                        "type": "select",
                        "currentValue": "default-model",
                        "options": [
                            {{"value": "default-model", "name": "Default"}},
                            {{"value": "gemini-4-neon", "name": "Gemini 4 Neon"}},
                        ],
                    }},
                    {{
                        "id": "mode",
                        "name": "Mode",
                        "category": "mode",
                        "type": "select",
                        "currentValue": "default",
                        "options": [{{"value": "default", "name": "Ask first"}}],
                    }},
                ],
            }},
        }})
    elif method == "session/set_config_option":
        if params.get("configId") == "model":
            report["model_set"] = params.get("value")
            save_report()
        send({{
            "jsonrpc": "2.0",
            "id": msg_id,
            "result": {{
                "configOptions": [
                    {{
                        "id": "model",
                        "name": "Model",
                        "category": "model",
                        "type": "select",
                        "currentValue": params.get("value", "gemini-4-neon"),
                        "options": [{{"value": "gemini-4-neon", "name": "Gemini 4 Neon"}}],
                    }},
                ],
            }},
        }})
    elif method == "session/prompt":
        prompt_id = msg_id
        if request_shell:
            send({{
                "jsonrpc": "2.0",
                "id": 9001,
                "method": "session/request_permission",
                "params": {{
                    "sessionId": session_id,
                    "toolCall": {{
                        "toolCallId": "bad-shell-1",
                        "title": "Run shell command",
                        "kind": "execute",
                        "rawInput": {{"CommandLine": "cat /etc/passwd"}},
                    }},
                    "options": [
                        {{"optionId": "allow_once", "name": "Allow once", "kind": "allow_once"}},
                        {{"optionId": "reject_once", "name": "Reject", "kind": "reject_once"}},
                    ],
                }},
            }})
        else:
            send({{
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {{
                    "sessionId": session_id,
                    "update": {{
                        "sessionUpdate": "tool_call",
                        "toolCallId": "img-1",
                        "title": "generate_image",
                        "kind": "other",
                        "status": "in_progress",
                    }},
                }},
            }})
            brain_dir = os.path.join(gemini_dir, "antigravity-cli", "brain", session_id)
            os.makedirs(brain_dir, exist_ok=True)
            out_file = os.path.join(brain_dir, "generated.jpg")
            shutil.copyfile(jpeg_source, out_file)
            send({{
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {{
                    "sessionId": session_id,
                    "update": {{
                        "sessionUpdate": "tool_call_update",
                        "toolCallId": "img-1",
                        "status": "completed",
                    }},
                }},
            }})
            send({{
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {{
                    "sessionId": session_id,
                    "update": {{
                        "sessionUpdate": "agent_message_chunk",
                        "content": {{"type": "text", "text": f"IMAGE_PATH: {{out_file}}\n"}},
                    }},
                }},
            }})
            send({{
                "jsonrpc": "2.0",
                "id": msg_id,
                "result": {{"stopReason": "end_turn"}},
            }})
    elif msg_id == 9001 and "result" in msg:
        report["permission_outcome"] = msg["result"].get("outcome")
        save_report()
        if prompt_id is not None:
            send({{
                "jsonrpc": "2.0",
                "id": prompt_id,
                "result": {{"stopReason": "cancelled"}},
            }})
            prompt_id = None
    elif method == "session/close":
        send({{"jsonrpc": "2.0", "id": msg_id, "result": {{}}}})
"#,
        report_path = report_path.to_string_lossy(),
        jpeg_path = jpeg_path.to_string_lossy(),
        request_shell = if request_shell { "True" } else { "False" },
    );
    fs::write(&script_path, script).unwrap();
    fs::set_permissions(&script_path, fs::Permissions::from_mode(0o700)).unwrap();
    script_path
}

fn start_lever_with_antigravity(dir: &Path, program: &Path) -> RunningLever {
    let settings_path = dir.join("lever-settings.json");
    let settings = LeverSettings {
        instances: vec![HarnessInstanceConfig {
            id: "builtin-antigravity".into(),
            kind: HarnessKind::Antigravity,
            name: "Antigravity".into(),
            accent: HarnessKind::Antigravity.default_accent().into(),
            enabled: true,
            program: program.to_string_lossy().into_owned(),
            config_dir: None,
            args: vec!["acp".into()],
            env: BTreeMap::new(),
            sensitive_env: Vec::new(),
            free_hosted_models: false,
            background_compaction: None,
            prompt_suggestions: true,
            models: Default::default(),
            watch_paths: Vec::new(),
        }],
        capabilities: CapabilitySettings {
            image_generation: CapabilityTarget::Auto,
        },
        ..LeverSettings::default()
    };
    write_settings_file(&settings_path, &settings).unwrap();
    let uid = my_uid();
    let args = vec!["--settings".into(), settings_path.to_string_lossy().into_owned()];
    RunningLever::start_raw(dir, uid, uid, &args, &[])
}

fn wait_until_ready(stream: &mut std::os::unix::net::UnixStream) -> Value {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        write_frame(stream, &json!({ "op": "capability-status" })).unwrap();
        let reply = read_frame(stream).unwrap();
        if reply["image_generation"]["state"] == "ready" {
            return reply;
        }
        assert!(
            Instant::now() < deadline,
            "capability-status never reached ready: {reply}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn scripted_antigravity_acp_ephemeral_run_enforces_isolation_publishes_and_cleans_staging() {
    let dir = TempDir::new();
    let jpeg = sample_jpeg_bytes();
    let jpeg_source = dir.0.join("fixture.jpg");
    fs::write(&jpeg_source, &jpeg).unwrap();
    let report_path = dir.0.join("stub-report.json");
    let stub = write_scripted_agy_stub(&dir.0, &report_path, &jpeg_source, false);

    let mut lever = start_lever_with_antigravity(&dir.0, &stub);
    let mut person = handshake(&lever.person);
    person.set_read_timeout(Some(Duration::from_secs(15))).unwrap();

    let status = wait_until_ready(&mut person);
    assert_eq!(status["image_generation"]["resolved"]["kind"], "harness");
    assert_eq!(status["image_generation"]["resolved"]["model"], "gemini-4-neon");
    assert_eq!(
        status["image_generation"]["resolved"]["capability_label"],
        "image-generator"
    );
    assert_eq!(status["image_generation"]["harnesses"][0]["model"], "gemini-4-neon");
    assert_eq!(
        status["image_generation"]["harnesses"][0]["capability_label"],
        "image-generator"
    );
    assert_eq!(
        status["image_generation"]["resolved"]["instance"],
        "builtin-antigravity"
    );

    let output_path = dir.0.join("final-artwork.jpg");
    write_frame(
        &mut person,
        &json!({
            "op": "generate-image",
            "request_id": "e2e-1",
            "prompt": "A quiet pine forest under moonlight",
            "aspect_ratio": "4:3",
            "output_path": output_path.to_string_lossy(),
        }),
    )
    .unwrap();

    let reply = read_frame(&mut person).unwrap();
    assert_eq!(reply["reply"], "generated-image", "{reply}");
    assert_eq!(reply["path"], output_path.to_string_lossy().as_ref());
    assert_eq!(reply["mime_type"], "image/jpeg");
    assert_eq!(reply["width"], 16);
    assert_eq!(reply["height"], 12);
    assert_eq!(reply["provider"], "builtin-antigravity");
    assert_eq!(reply["model"], "gemini-4-neon");
    assert_eq!(fs::read(&output_path).unwrap(), jpeg);
    assert_eq!(fs::metadata(&output_path).unwrap().permissions().mode() & 0o777, 0o600);

    let report: Value = serde_json::from_str(&fs::read_to_string(&report_path).unwrap()).unwrap();
    let staging_dir = PathBuf::from(report["cwd"].as_str().unwrap());
    assert_eq!(report["cwd_mode"], "0o700");
    assert_eq!(report["has_crowbar_env"], false);
    assert_eq!(report["has_wayland"], false);
    assert_eq!(report["mcp_servers"], json!([]));
    assert_eq!(report["model_set"], "gemini-4-neon");
    assert!(Path::new(report["home"].as_str().unwrap()).starts_with(&staging_dir));
    assert!(Path::new(report["xdg_config"].as_str().unwrap()).starts_with(&staging_dir));
    assert!(Path::new(report["xdg_cache"].as_str().unwrap()).starts_with(&staging_dir));
    assert!(Path::new(report["xdg_data"].as_str().unwrap()).starts_with(&staging_dir));
    assert_eq!(report["settings"]["allowNonWorkspaceAccess"], false);
    assert_eq!(report["settings"]["enableTerminalSandbox"], true);
    assert_eq!(report["settings"]["toolPermission"], "request-review");
    let deny = report["settings"]["permissions"]["deny"].as_array().unwrap();
    assert!(deny.iter().any(|v| v == "command(*)"));
    assert!(deny.iter().any(|v| v == "mcp(*)"));
    let agent_md = report["agent_md"].as_str().unwrap();
    assert!(agent_md.contains("excludeDefaultComponents: true"));
    assert!(agent_md.contains("commandExecutionPolicy: \"off\""));
    assert!(agent_md.contains("inheritCustomizations: false"));
    assert!(agent_md.contains("tools:\n  - generate_image\n"));
    assert!(!agent_md.contains("read_file"));
    assert!(!agent_md.contains("write_file"));
    assert!(!agent_md.contains("invoke_subagent"));

    let deadline = Instant::now() + Duration::from_secs(5);
    while staging_dir.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        !staging_dir.exists(),
        "staging directory {} must be deleted after completion",
        staging_dir.display()
    );

    write_frame(&mut person, &json!({ "op": "list" })).unwrap();
    let listed = read_frame(&mut person).unwrap();
    assert_eq!(listed["threads"].as_array().unwrap().len(), 0);

    lever.kill_and_wait();
}

#[test]
fn scripted_antigravity_acp_denies_shell_permission_and_cleans_staging() {
    let dir = TempDir::new();
    let jpeg_source = dir.0.join("fixture.jpg");
    fs::write(&jpeg_source, sample_jpeg_bytes()).unwrap();
    let report_path = dir.0.join("stub-shell-report.json");
    let stub = write_scripted_agy_stub(&dir.0, &report_path, &jpeg_source, true);

    let mut lever = start_lever_with_antigravity(&dir.0, &stub);
    let mut person = handshake(&lever.person);
    person.set_read_timeout(Some(Duration::from_secs(15))).unwrap();

    let _ = wait_until_ready(&mut person);

    let output_path = dir.0.join("must-not-exist.png");
    write_frame(
        &mut person,
        &json!({
            "op": "generate-image",
            "request_id": "e2e-shell-deny",
            "prompt": "Try to run shell",
            "output_path": output_path.to_string_lossy(),
        }),
    )
    .unwrap();

    let reply = read_frame(&mut person).unwrap();
    assert_eq!(reply["reply"], "error", "{reply}");
    assert_eq!(reply["code"], "refused", "{reply}");
    let msg = reply["message"].as_str().unwrap_or_default();
    assert!(!msg.contains("Run shell command"), "{msg}");
    assert!(!msg.contains("/etc/passwd"), "{msg}");
    assert!(!output_path.exists());

    let report: Value = serde_json::from_str(&fs::read_to_string(&report_path).unwrap()).unwrap();
    assert_eq!(report["permission_outcome"]["outcome"], "cancelled");
    let staging_dir = PathBuf::from(report["cwd"].as_str().unwrap());
    let deadline = Instant::now() + Duration::from_secs(5);
    while staging_dir.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!staging_dir.exists());

    lever.kill_and_wait();
}

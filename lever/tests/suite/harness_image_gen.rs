use crate::common::{RunningLever, TempDir, handshake, my_uid, read_frame, write_frame};
use crowbar_lever::settings::{LeverSettings, write_settings_file};
use crowbar_protocol::lever::{CapabilitySettings, CapabilityTarget, HarnessInstanceConfig, HarnessKind};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixDatagram;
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

fn scripted_agy(dir: &Path, name: &str) -> (PathBuf, UnixDatagram) {
    let program = dir.join(name);
    fs::copy(crate::common::built_example("crowbar-stub-image"), &program).unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
    let report = UnixDatagram::bind(program.with_extension("report")).unwrap();
    report.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    (program, report)
}

fn read_report(socket: &UnixDatagram) -> Value {
    let mut buf = vec![0; 16 * 1024];
    let len = socket.recv(&mut buf).unwrap();
    serde_json::from_slice(&buf[..len]).unwrap()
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
    let (stub, report) = scripted_agy(&dir.0, "scripted-agy");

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
            "reference_images": [jpeg_source],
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

    let report = read_report(&report);
    let staging_dir = PathBuf::from(report["cwd"].as_str().unwrap());
    assert_eq!(report["reference_ok"], true);
    assert_eq!(
        report["denied"],
        json!({"read":true,"write":true,"reference":true,"command":true})
    );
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
    let (stub, report) = scripted_agy(&dir.0, "request-shell");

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

    let report = read_report(&report);
    assert_eq!(report["permission_outcome"]["outcome"], "cancelled");
    let staging_dir = PathBuf::from(report["cwd"].as_str().unwrap());
    let deadline = Instant::now() + Duration::from_secs(5);
    while staging_dir.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!staging_dir.exists());

    lever.kill_and_wait();
}

#[test]
fn scripted_antigravity_must_confirm_the_exact_model_before_receiving_the_brief() {
    for variant in ["wrong-model", "missing-model"] {
        let dir = TempDir::new();
        let (stub, report) = scripted_agy(&dir.0, variant);
        let mut lever = start_lever_with_antigravity(&dir.0, &stub);
        let mut person = handshake(&lever.person);
        person.set_read_timeout(Some(Duration::from_secs(15))).unwrap();
        wait_until_ready(&mut person);
        write_frame(&mut person, &json!({"op":"generate-image","prompt":"A red balloon"})).unwrap();
        let reply = read_frame(&mut person).unwrap();
        assert_eq!(reply["reply"], "error", "{variant}: {reply}");
        report.set_nonblocking(true).unwrap();
        assert_eq!(
            report.recv(&mut [0; 8]).unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock,
            "{variant}"
        );
        assert!(
            reply["message"].as_str().unwrap().contains("Model"),
            "{variant}: {reply}"
        );
        lever.kill_and_wait();
    }
}

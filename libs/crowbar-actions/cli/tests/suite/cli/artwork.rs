// SPDX-License-Identifier: MIT

use super::*;
use crowbar_actions::appearance::library::artwork_fixture::{self as fixture, harness, inactive, provider};
use crowbar_ipc::frames::{DEFAULT_MAX_FRAME, FramedStream, VERSION_1, states_version};
use crowbar_protocol::lever::LEVER_SOCKET_ENV;
use serde_json::json;
use std::os::unix::net::{UnixListener, UnixStream};
use std::time::{Duration, Instant};

fn invoke(home: &TempHome, thread: Option<&str>, replies: &[Value], args: &[&str]) -> Output {
    invoke_with(home, thread, replies, args, |_, _| {})
}

fn invoke_with(
    home: &TempHome,
    thread: Option<&str>,
    replies: &[Value],
    args: &[&str],
    mut after_check: impl FnMut(usize, &UnixListener) + Send,
) -> Output {
    let socket = home.root.join("agent");
    let listener = UnixListener::bind(&socket).unwrap();
    let mut env = vec![(LEVER_SOCKET_ENV, socket.to_str().unwrap())];
    if let Some(id) = thread {
        env.push((crowbar_actions::root_helper::ENV_THREAD_ID, id));
    }
    let out = std::thread::scope(|scope| {
        let server = scope.spawn(|| {
            for (i, incoming) in listener.incoming().enumerate() {
                let mut peer = FramedStream::from_stream(incoming.unwrap(), DEFAULT_MAX_FRAME);
                let until = Instant::now() + Duration::from_secs(5);
                let Ok(version) = peer.read_frame_bytes_before(until) else {
                    break;
                };
                assert!(states_version(&version, VERSION_1));
                peer.write_version_before(VERSION_1, until).unwrap();
                let request = peer.read_frame_before::<Value>(until).unwrap();
                let answer = replies.get(i).or_else(|| replies.last()).unwrap();
                if let Some(thread) = thread {
                    assert_eq!(request, json!({"op":"thread-image-status", "thread":thread}));
                    peer.write_frame_before(&thread_status(answer), until).unwrap();
                } else {
                    assert_eq!(request, json!({"op":"capability-status"}));
                    peer.write_frame_before(answer, until).unwrap();
                }
                assert!(peer.read_frame_before::<Value>(until).is_err());
                after_check(i + 1, &listener);
            }
        });
        let out = home.run_with_env(args, None, &env);
        drop(UnixStream::connect(&socket).unwrap());
        server.join().unwrap();
        out
    });
    fs::remove_file(socket).unwrap();
    out
}

fn thread_status(status: &Value) -> Value {
    if status["reply"] != "capability-status" {
        return status.clone();
    }
    let image = &status["image_generation"];
    let mut result = json!({"reply":"thread-image-status","state":image["state"]});
    if image["state"] == "ready" {
        result["target"] = image["resolved"].clone();
        result["revision"] = json!("a".repeat(64));
        if image["resolved"]["kind"] == "provider" {
            result["endpoint"] = image["providers"][0]["base_url"].clone();
        }
    }
    result
}

fn success(out: &Output) -> Value {
    assert!(out.status.success(), "{out:?}");
    let text = std::str::from_utf8(&out.stdout).unwrap();
    for hidden in ["private-example", "private note", "Private example", "current"] {
        assert!(!text.contains(hidden), "{text}");
    }
    serde_json::from_str(text).unwrap()
}

#[test]
fn artwork_discloses_the_resolved_target_or_explains_why_generation_is_unavailable() {
    let home = TempHome::new("art-offer");
    let catalog: CatalogDescription = serde_json::from_slice(&home.run(&["describe"], None).stdout).unwrap();
    let schema = &catalog
        .actions
        .iter()
        .find(|a| a.thing == "theme" && a.act == "artwork")
        .unwrap()
        .output_schema;
    for (status, expected, message) in [
        (inactive("off"), "off", "off"),
        (inactive("unavailable"), "unavailable", "unavailable"),
        (inactive("ambiguous"), "ambiguous", "Several Models"),
        (
            provider(),
            "offered",
            "Provider Studio Images (studio) · Model coast-1 · https://example.org",
        ),
        (harness(), "offered", "Harness Work (work) · Model gemini-4-neon"),
    ] {
        let replies = std::slice::from_ref(&status);
        let result = success(&invoke(&home, None, replies, &["theme", "artwork", "--json"]));
        assert_eq!(result["status"], expected);
        let out = invoke(&home, None, replies, &["theme", "artwork"]);
        assert!(out.status.success());
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(text.contains(message), "{text}");
        if expected == "offered" {
            assert_eq!(result["target"], status["image_generation"]["resolved"]);
            let kind = &result["target"]["kind"];
            let fields = result.as_object().unwrap();
            let offered = schema["oneOf"]
                .as_array()
                .unwrap()
                .iter()
                .find(|form| form["properties"]["status"]["const"] == "offered")
                .unwrap();
            assert_eq!(offered["additionalProperties"], false);
            assert!(
                fields.keys().all(|key| offered["properties"].get(key).is_some()),
                "{result}"
            );
            assert_eq!(result["endpoint"].is_string(), kind == "provider");
            let target = offered["properties"]["target"]["oneOf"]
                .as_array()
                .unwrap()
                .iter()
                .find(|form| form["properties"]["kind"]["const"] == *kind)
                .unwrap();
            let actual = result["target"].as_object().unwrap();
            assert!(actual.keys().all(|key| target["properties"].get(key).is_some()));
            let required = target["required"].as_array().unwrap();
            assert!(required.contains(&json!("model")));
            assert!(required.iter().all(|key| actual.contains_key(key.as_str().unwrap())));
            assert_eq!(result["offer"].as_str().unwrap().len(), 64);
            assert!(text.contains(result["offer"].as_str().unwrap()));
        } else {
            assert_eq!(result, json!({"status":expected}));
            assert!(text.contains("Lever Settings") && !text.contains("Generate"));
        }
    }
    let out = home.run_with_env(&["theme", "artwork"], None, &[(LEVER_SOCKET_ENV, "")]);
    assert!(out.status.success());
    assert!(String::from_utf8(out.stdout).unwrap().contains("unavailable"));
    assert!(!home.xdg_config.exists());
}

fn direct_offer(home: &TempHome, status: &Value) -> String {
    let result = invoke(
        home,
        None,
        std::slice::from_ref(status),
        &["theme", "artwork", "--json"],
    );
    success(&result)["offer"].as_str().unwrap().to_owned()
}

#[test]
fn direct_generation_pins_the_disclosed_target_and_saves_one_new_theme() {
    use std::os::unix::fs::PermissionsExt;

    let home = TempHome::new("art-direct");
    let paths = home.appearance_paths();
    let store = paths.theme_store();
    let reference = result_image(&home);
    let mut made = Vec::new();
    let bytes = fs::read(&reference).unwrap();
    let dimension = |at| u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap());
    let width = dimension(16);
    let height = dimension(20);
    let prompt = "Sea glass at dusk";
    for (status, backend, id, model, editing) in [
        (provider(), "provider", "studio", "coast-1", true),
        (harness(), "harness", "work", "gemini-4-neon", false),
    ] {
        let offer = direct_offer(&home, &status);
        let socket = home.root.join("generation");
        let listener = UnixListener::bind(&socket).unwrap();
        let input = json!({"generate":{"offer":offer,"prompt":prompt}}).to_string();
        let args = if editing {
            vec![
                "theme",
                "artwork",
                "--offer",
                &offer,
                "--prompt",
                prompt,
                "--reference",
                reference.to_str().unwrap(),
                "--json",
            ]
        } else {
            vec!["theme", "artwork", "--input", &input, "--json"]
        };
        let (created, staging) = std::thread::scope(|scope| {
            let server = scope.spawn(|| {
                let mut peer = fixture::status(&listener, &status).unwrap();
                let until = Instant::now() + Duration::from_secs(5);
                let request = peer.read_frame_before::<Value>(until).unwrap();
                let mut expected = json!({"op":"generate-image","request_id":request["request_id"],"prompt":prompt,
                    "aspect_ratio":"16:9","backend":backend,"provider":id,"model":model,"output_path":request["output_path"]});
                if backend == "provider" {
                    expected["expected_provider"] = status["image_generation"]["providers"][0].clone();
                }
                if editing {
                    expected["reference_images"] = json!([reference]);
                }
                assert_eq!(request, expected);
                let output = Path::new(request["output_path"].as_str().unwrap());
                let dir = output.parent().unwrap();
                assert!(output.is_absolute() && !output.exists());
                assert_eq!(fs::metadata(dir).unwrap().permissions().mode() & 0o777, 0o700);
                assert!(!request["request_id"].as_str().unwrap().is_empty());
                let reply = fixture::generated(&request, &bytes, width, height).unwrap();
                peer.write_frame_before(&reply, until).unwrap();
                dir.to_owned()
            });
            let output = home.run_with_env(&args, None, &[(LEVER_SOCKET_ENV, socket.to_str().unwrap())]);
            (success(&output), server.join().unwrap())
        });
        fs::remove_file(socket).unwrap();
        assert!(!staging.exists() && reference.exists());
        assert_eq!(created["status"], "created");
        assert_eq!(created["backgrounds"], json!(["artwork.png"]));
        let theme = store.get_theme(created["id"].as_str().unwrap()).unwrap();
        assert_eq!(created["version"], theme.version());
        let record = fs::read_to_string(theme.root_dir.as_ref().unwrap().join("theme.json")).unwrap();
        for private in [prompt, "private-example", &format!("\"{backend}\""), &offer] {
            assert!(!record.contains(private));
        }
        made.push(theme.id);
        assert!(store.saved_appearance().unwrap().is_none());
    }
    assert_eq!(made, ["agent-artwork", "agent-artwork-2"]);
}

#[test]
fn interrupting_generation_cancels_its_request_and_removes_the_private_staging_folder() {
    use rustix::process::{Pid, Signal, kill_process};
    use std::os::unix::process::ExitStatusExt;

    let home = TempHome::new("art-interrupt");
    let offer = direct_offer(&home, &provider());
    let socket = home.root.join("generate");
    let listener = UnixListener::bind(&socket).unwrap();
    let mut process = Command::new(env!("CARGO_BIN_EXE_crowbar"))
        .args(["theme", "artwork", "--offer", &offer, "--prompt", "Rain"])
        .env_clear()
        .env("HOME", &home.root)
        .env("XDG_CONFIG_HOME", &home.xdg_config)
        .env(LEVER_SOCKET_ENV, socket)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut peer = fixture::status(&listener, &provider()).unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    let request = peer.read_frame_before::<Value>(until).unwrap();
    assert_eq!(request["op"], "generate-image");
    let output = Path::new(request["output_path"].as_str().unwrap());
    assert!(output.parent().unwrap().exists());
    kill_process(Pid::from_child(&process), Signal::INT).unwrap();
    assert_eq!(
        peer.read_frame_before::<Value>(until).unwrap(),
        json!({"op":"cancel-capability","request_id":request["request_id"]})
    );
    assert_eq!(process.wait().unwrap().signal(), Some(libc::SIGINT));
    assert!(!output.parent().unwrap().exists());
    assert!(!home.xdg_config.exists());
}

#[test]
fn stale_or_unavailable_targets_and_agent_calls_send_no_direct_generation_request() {
    let home = TempHome::new("art-routing");
    let offer = direct_offer(&home, &provider());
    let args = [
        "theme",
        "artwork",
        "--offer",
        &offer,
        "--prompt",
        "private note",
        "--json",
    ];
    let mut changed = provider();
    changed["image_generation"]["resolved"]["model"] = json!("other");
    let mut moved = provider();
    moved["image_generation"]["providers"][0]["base_url"] = json!("https://other.example.org");
    let mut account = provider();
    account["image_generation"]["providers"][0]["api_key_secret"] = json!("another-account");
    for status in [
        changed,
        moved,
        account,
        harness(),
        inactive("ambiguous"),
        inactive("unavailable"),
        inactive("off"),
    ] {
        rejected(&invoke(&home, None, &[status], &args), ErrorKind::Conflict);
    }
    let thread_offer = offered(&home);
    let request = json!({"generate":{"offer":thread_offer,"prompt":"private note"}});
    let error = invoke(
        &home,
        Some("current"),
        &[],
        &["theme", "artwork", "--input", &request.to_string(), "--json"],
    );
    rejected(&error, ErrorKind::PermissionDenied);
    assert!(String::from_utf8(error.stderr).unwrap().contains("generate_image"));
    assert!(!home.xdg_config.exists());
}

fn offered(home: &TempHome) -> String {
    let check = invoke(
        home,
        Some("current"),
        &[provider()],
        &["theme", "artwork", "--input", "{}", "--json"],
    );
    success(&check)["offer"].as_str().unwrap().to_owned()
}

fn result_image(home: &TempHome) -> PathBuf {
    let store = home.appearance_paths().theme_store();
    let theme = store.get_theme("nullkeel-black").unwrap();
    let source = home.root.join("private-example.png");
    fs::copy(
        store.resolve_background_path(&theme, Some("black.png")).unwrap(),
        &source,
    )
    .unwrap();
    source
}

fn rejected(out: &Output, kind: ErrorKind) {
    assert_eq!(out.status.code(), Some(i32::from(kind.exit_code())), "{out:?}");
    assert!(out.stdout.is_empty());
    let text = std::str::from_utf8(&out.stderr).unwrap();
    assert!(!text.contains("private-example"), "{text}");
}

fn stage(home: &TempHome, image: &Path) -> Value {
    let offer = offered(home);
    let result = json!({"returned":{"offer":offer,"image":image}});
    let out = invoke(
        home,
        Some("current"),
        &[provider()],
        &["theme", "artwork", "--input", &result.to_string(), "--json"],
    );
    let created = success(&out);
    assert_eq!(created["status"], "created");
    created
}

fn own_themes(home: &TempHome) -> usize {
    let library = home.appearance_paths().theme_store().library();
    library
        .iter()
        .filter(|entry| entry.origin == crowbar_actions::appearance::library::ThemeOrigin::Personal)
        .count()
}

#[test]
fn a_return_matches_only_its_calling_thread_and_offer_and_accepts_no_other_context() {
    let home = TempHome::new("art-stale");
    let offer = offered(&home);
    let image = result_image(&home);
    let person = direct_offer(&home, &provider());
    let outside_thread = invoke(
        &home,
        None,
        &[provider()],
        &[
            "theme",
            "artwork",
            "--offer",
            &person,
            "--image",
            image.to_str().unwrap(),
            "--json",
        ],
    );
    rejected(&outside_thread, ErrorKind::PermissionDenied);
    let result = json!({"offer":offer,"image":image});
    for bad in [
        json!(null),
        json!([]),
        json!({"returned":null}),
        json!({"generate":null}),
        json!({"generate":{"offer":offer,"prompt":" "}}),
        json!({"generate":{"offer":offer,"prompt":"private note","reference":null}}),
        json!({"generate":{"offer":offer,"prompt":"private note","reference":"relative"}}),
        json!({"generate":{"offer":offer,"prompt":"private note","context":"private"}}),
        json!({"generate":{"offer":offer,"prompt":"private note","output_path":image}}),
        json!({"generate":{"offer":offer,"prompt":"private note"},"returned":result}),
        json!({"returned":[offer,image]}),
        json!({"returned":{"image":image}}),
        json!({"returned":{"offer":offer}}),
        json!({"returned":{"offer":offer,"image":"private-example.png"}}),
        json!({"returned":{"offer":offer,"image":image,"prompt":"private-example"}}),
        json!({"returned":result,"window":9}),
        json!({"returned":result,"context":"private-example"}),
        json!({"supported":true}),
        json!({"thread":"other"}),
        json!({"keep":"agent-artwork"}),
        json!({"image":image}),
    ] {
        let args = bad.to_string();
        let out = invoke(&home, None, &[], &["theme", "artwork", "--input", &args, "--json"]);
        rejected(&out, ErrorKind::InvalidInput);
    }
    let send = |replies: &[Value], token: &str| {
        invoke(
            &home,
            Some("current"),
            replies,
            &[
                "theme",
                "artwork",
                "--offer",
                token,
                "--image",
                image.to_str().unwrap(),
                "--json",
            ],
        )
    };
    for check in 0..3 {
        let mut statuses = [provider(), provider(), provider()];
        statuses[check] = harness();
        rejected(&send(&statuses, &offer), ErrorKind::Conflict);
    }
    let mut new_turn = thread_status(&provider());
    new_turn["revision"] = json!("b".repeat(64));
    rejected(&send(&[new_turn], &offer), ErrorKind::Conflict);
    rejected(
        &send(
            &[json!({"reply":"error","code":"unauthorized","message":"private note"})],
            &offer,
        ),
        ErrorKind::Conflict,
    );
    let other = invoke(
        &home,
        Some("other"),
        &[provider()],
        &[
            "theme",
            "artwork",
            "--input",
            &json!({"returned":result}).to_string(),
            "--json",
        ],
    );
    rejected(&other, ErrorKind::Conflict);
    rejected(&send(&[provider()], &"0".repeat(64)), ErrorKind::Conflict);
    assert_eq!(own_themes(&home), 0);
    assert_eq!(success(&send(&[provider()], &offer))["status"], "created");
}

#[test]
fn an_offer_withdrawn_while_another_save_holds_the_writer_never_saves_a_theme() {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};

    let home = TempHome::new("art-withdrawn");
    let offer = offered(&home);
    let image = result_image(&home);
    let returned = json!({"returned": {"offer": offer, "image": image}});
    let replies = [provider(), provider(), inactive("off")];
    let store = home.appearance_paths().theme_store();
    let mut writer = Some(store.lock_appearance().unwrap());
    let mut checked_early = false;
    let out = invoke_with(
        &home,
        Some("current"),
        &replies,
        &["theme", "artwork", "--input", &returned.to_string(), "--json"],
        |count, listener| {
            if count == 2 {
                let mut fds = [PollFd::new(listener, PollFlags::IN)];
                let timeout = Timespec::try_from(Duration::from_millis(100)).unwrap();
                checked_early = poll(&mut fds, Some(&timeout)).unwrap() != 0;
                drop(writer.take());
            }
        },
    );
    assert!(writer.is_none() && !checked_early);
    rejected(&out, ErrorKind::Conflict);
    assert!(
        String::from_utf8(out.stderr)
            .unwrap()
            .contains("not the one you were shown")
    );
    assert_eq!(own_themes(&home), 0);
    assert!(image.exists());
    assert!(store.saved_appearance().unwrap().is_none());
}

#[test]
fn a_returned_picture_is_a_theme_to_apply_undo_or_delete() {
    use std::os::unix::fs::PermissionsExt;
    let home = TempHome::new("art-return");
    let store = home.appearance_paths().theme_store();
    let image = result_image(&home);
    let run = |args: &[&str]| success(&home.run(args, None));
    let before = run(&["appearance", "get", "--json"]);
    let first = stage(&home, &image);
    let second = stage(&home, &image);
    assert_eq!(
        (&first["id"], &second["id"]),
        (&json!("agent-artwork"), &json!("agent-artwork-2"))
    );
    assert_ne!(first["name"], second["name"]);
    let root = store.user_themes_dir().join("agent-artwork");
    let picture = root.join("backgrounds/artwork.png");
    for file in [&root, &root.join("theme.json"), &picture] {
        assert_eq!(fs::metadata(file).unwrap().permissions().mode() & 0o077, 0);
    }
    assert_eq!(fs::read(&image).unwrap(), fs::read(&picture).unwrap());
    fs::remove_file(image).unwrap();
    assert_eq!(run(&["appearance", "get", "--json"]), before);
    let version = first["version"].as_str().unwrap();
    let delete = [
        "theme",
        "delete",
        "agent-artwork",
        "--expected-version",
        version,
        "--json",
    ];
    assert_eq!(run(&delete)["desktop_theme"], Value::Null);
    assert!(!root.exists());
    let applied = run(&["theme", "apply", "agent-artwork-2", "--json"]);
    assert_eq!(applied["selected_background"], "artwork.png");
    let undone = run(&["appearance", "undo", "--expected-revision=1", "--json"]);
    assert_eq!(undone["theme_id"], before["theme_id"]);
    assert_eq!(own_themes(&home), 1);
}

#[test]
fn returned_artwork_uses_the_same_bounded_picture_import_as_a_new_theme() {
    let home = TempHome::new("art-bounds");
    let offer = offered(&home);
    let image = result_image(&home);
    let link = home.root.join("link.png");
    std::os::unix::fs::symlink(&image, &link).unwrap();
    let broken = home.root.join("broken.png");
    fs::write(&broken, b"not an image").unwrap();
    let large = home.root.join("large.png");
    fs::File::create(&large).unwrap().set_len(64 * 1024 * 1024 + 1).unwrap();
    for path in [&link, &broken, &large, &home.root] {
        let file = path.to_str().unwrap();
        let local = home.run(&["theme", "create", "Example", "--image", file, "--json"], None);
        let returned = invoke(
            &home,
            Some("current"),
            &[provider()],
            &[
                "theme",
                "artwork",
                &format!("--offer={offer}"),
                &format!("--image={file}"),
                "--json",
            ],
        );
        rejected(&returned, ErrorKind::InvalidInput);
        assert_eq!(returned.stderr, local.stderr);
    }
    assert!(!home.xdg_config.exists());
}

#[test]
fn the_catalog_distinguishes_making_artwork_from_applying_it() {
    let home = TempHome::new("art-actions");
    let catalog: CatalogDescription = serde_json::from_slice(&home.run(&["describe"], None).stdout).unwrap();
    let action = |name: &str| {
        catalog
            .actions
            .iter()
            .find(|a| a.thing == "theme" && a.act == name)
            .unwrap()
    };
    let artwork = action("artwork");
    assert!(artwork.mutates && !artwork.needs_root);
    assert_eq!(artwork.input_schema["maxProperties"], 1);
    assert_eq!(artwork.input_schema["additionalProperties"], false);
    let args = &artwork.input_schema["properties"];
    assert_eq!(args.as_object().unwrap().len(), 2);
    assert!(args.get("harness").is_none());
    assert_eq!(args["generate"]["required"], json!(["offer", "prompt"]));
    assert_eq!(args["generate"]["additionalProperties"], false);
    assert_eq!(args["generate"]["properties"]["reference"]["pattern"], "^/");
    assert_eq!(
        args["generate"]["properties"]["offer"],
        args["returned"]["properties"]["offer"]
    );
    assert!(artwork.description.contains("generate_image"));
    assert_eq!(args["returned"]["required"], json!(["image", "offer"]));
    assert_eq!(args["returned"]["additionalProperties"], false);
    for text in ["new theme", "desktop stays unchanged", "ask before theme apply"] {
        assert!(artwork.description.contains(text), "{}", artwork.description);
    }
}

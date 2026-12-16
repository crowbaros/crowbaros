// SPDX-License-Identifier: MIT

use super::*;
use crowbar_ipc::frames::{DEFAULT_MAX_FRAME, FramedStream, VERSION_1};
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
                let Ok(version) = peer.read_frame_before::<Value>(until) else {
                    break;
                };
                assert_eq!(version, json!({"version":1}));
                peer.write_version_before(VERSION_1, until).unwrap();
                let start = (2 * i).min(replies.len().saturating_sub(2));
                let replies = &replies[start..];
                while let Ok(request) = peer.read_frame_before::<Value>(until) {
                    let answer = match request {
                        q if q == json!({"op":"status"}) => &replies[0],
                        q if q == json!({"op":"commands","instance":"work"}) => &replies[1],
                        other => panic!("Unexpected request {other}"),
                    };
                    peer.write_frame_before(answer, until).unwrap();
                }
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

fn available() -> [Value; 2] {
    [
        json!({"reply":"status","version":"1","models_chosen":true,"harness_started":true,
            "harnesses":[{"id":"work","kind":"codex","name":"Example","state":"ready"}]}),
        json!({"reply":"commands","known":true,"instance":"work",
            "commands":[{"kind":"skill","name":"imagegen","description":"Private example"}]}),
    ]
}

fn success(out: &Output) -> Value {
    assert!(out.status.success(), "{out:?}");
    let text = std::str::from_utf8(&out.stdout).unwrap();
    for hidden in ["private-example", "private note", "Private example", "current", "paint"] {
        assert!(!text.contains(hidden), "{text}");
    }
    serde_json::from_str(text).unwrap()
}

#[test]
fn artwork_checks_the_only_enabled_harness_without_requesting_thread_history() {
    let home = TempHome::new("art-offer");
    let query = |thread, replies: &[Value]| success(&invoke(&home, thread, replies, &["theme", "artwork", "--json"]));
    let thread = Some("current");
    let mut replies = available();
    let offer = query(thread, &replies);
    assert_eq!(offer["status"], "offered");
    assert_eq!(offer["offer"].as_str().unwrap().len(), 64);
    let message = |answers: &[Value]| {
        let out = invoke(&home, thread, answers, &["theme", "artwork"]);
        assert!(out.status.success());
        String::from_utf8(out.stdout).unwrap()
    };
    assert!(message(&replies).contains("An image generator is listed. Check access in this turn."));
    assert_eq!(query(None, &replies[..1])["status"], "ask-agent");
    let mut inactive = replies.clone();
    inactive[0]["harnesses"][0]["state"] = json!("locked");
    assert_eq!(query(None, &inactive[..1])["status"], "unavailable");
    assert_eq!(query(thread, &inactive[..1])["status"], "unavailable");
    let mut lost = replies.clone();
    lost[0]["harness_started"] = json!(false);
    assert_eq!(query(thread, &lost[..1])["status"], "ask-agent");
    lost[0]["harness_started"] = json!(true);
    lost[1]["instance"] = json!("other");
    assert_eq!(query(thread, &lost)["status"], "unknown");
    lost[1]["instance"] = json!("work");
    lost[1]["thread"] = json!("current");
    assert_eq!(query(thread, &lost)["status"], "unknown");
    replies[1]["commands"] = json!([{"name":"view-image","description":"imagegen"},{"name":"capture"}]);
    assert_eq!(query(thread, &replies)["status"], "unsupported");
    assert!(message(&replies).contains("No image generator is listed. Use Generate"));
    replies[1]["known"] = json!(false);
    assert_eq!(query(thread, &replies)["status"], "unknown");
    replies[0]["models_chosen"] = json!(false);
    assert_eq!(query(None, &replies[..1])["status"], "no-model");
    let disconnected = home.run_with_env(
        &["theme", "artwork"],
        None,
        &[(LEVER_SOCKET_ENV, home.root.to_str().unwrap())],
    );
    assert!(disconnected.status.success());
    let text = String::from_utf8(disconnected.stdout).unwrap();
    assert!(text.contains("unavailable") && text.contains("Generate"), "{text}");
    assert!(!home.xdg_config.exists());
}

#[test]
fn the_agent_can_identify_its_harness_kind_but_never_guess_between_instances() {
    let home = TempHome::new("art-harness");
    let image = result_image(&home);
    let run = |replies: &[Value], args: &[&str]| invoke(&home, Some("current"), replies, args);
    let mut replies = available();
    let other = json!({"id":"other","name":"Another","kind":"opencode","state":"ready"});
    replies[0]["harnesses"].as_array_mut().unwrap().insert(0, other);
    let plain = ["theme", "artwork", "--json"];
    let check = ["theme", "artwork", "--harness", "codex", "--json"];
    assert_eq!(success(&run(&replies[..1], &plain))["status"], "unknown");
    let hint = run(&replies[..1], &["theme", "artwork"]);
    assert!(hint.status.success());
    let text = String::from_utf8(hint.stdout).unwrap();
    assert!(
        text.contains("left it out") && text.contains("--harness") && text.contains("Generate"),
        "{text}"
    );
    let result = success(&run(&replies, &check));
    assert_eq!(result["status"], "offered");
    let offer = result["offer"].as_str().unwrap();
    let typed =
        |args: Value, replies: &[Value]| run(replies, &["theme", "artwork", "--input", &args.to_string(), "--json"]);
    assert_eq!(success(&typed(json!({"harness":"codex"}), &replies)), result);
    let returned = json!({"offer":offer,"image":image,"harness":"codex"});
    for bad in [
        json!("work"),
        json!(""),
        json!(null),
        json!({"codex":null}),
        json!(true),
    ] {
        rejected(&typed(json!({"harness":bad}), &[]), ErrorKind::InvalidInput);
        let mut invalid = returned.clone();
        invalid["harness"] = bad;
        rejected(&typed(json!({"returned":invalid}), &[]), ErrorKind::InvalidInput);
    }
    let send = |replies: &[Value]| typed(json!({"returned":returned}), replies);
    let mut changed = replies.clone();
    changed[0]["harnesses"][1]["state"] = json!("locked");
    assert_eq!(success(&run(&changed[..1], &check))["status"], "unavailable");
    rejected(&send(&changed[..1]), ErrorKind::Conflict);
    changed[0]["harnesses"][0]["kind"] = json!("codex");
    assert_eq!(success(&run(&changed[..1], &check))["status"], "unknown");
    rejected(&send(&changed[..1]), ErrorKind::Conflict);
    changed[0]["harnesses"][0]["id"] = json!("work");
    changed[0]["harnesses"][1]["kind"] = json!("opencode");
    assert_eq!(success(&run(&changed[..1], &check))["status"], "unknown");
    assert!(!home.xdg_config.exists());
    let review = success(&send(&replies));
    assert_eq!(review["status"], "review");
    let by_flag = success(&run(
        &replies,
        &[
            "theme",
            "artwork",
            "--offer",
            offer,
            "--harness=codex",
            "--image",
            image.to_str().unwrap(),
            "--json",
        ],
    ));
    assert_eq!(by_flag["status"], "review");
    assert_ne!(by_flag["id"], review["id"]);
}

fn offered(home: &TempHome) -> String {
    let check = invoke(
        home,
        Some("current"),
        &available(),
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
        &available(),
        &["theme", "artwork", "--input", &result.to_string(), "--json"],
    );
    let review = success(&out);
    assert_eq!(review["status"], "review");
    assert_eq!(review["revision"], 1);
    assert!(review["id"].as_str().unwrap().starts_with("art-"));
    review
}

#[test]
fn an_offer_matches_only_its_calling_thread_and_generator_and_accepts_no_other_context() {
    let home = TempHome::new("art-stale");
    let offer = offered(&home);
    let image = result_image(&home);
    let result = json!({"offer":offer,"image":image});
    for bad in [
        json!(null),
        json!([]),
        json!({"returned":null}),
        json!({"returned":[offer,image]}),
        json!({"returned":{"image":image}}),
        json!({"returned":{"offer":offer}}),
        json!({"returned":{"offer":offer,"image":"private-example.png"}}),
        json!({"returned":{"offer":offer,"image":image,"prompt":"private-example"}}),
        json!({"returned":result,"window":9}),
        json!({"returned":result,"context":"private-example"}),
        json!({"returned":result,"cancel":"art-0123456789abcdef01234567"}),
        json!({"returned":result,"keep":null}),
        json!({"supported":true}),
        json!({"thread":"other"}),
        json!({"cancel":null}),
        json!({"keep":"../private-example"}),
        json!({"image":image}),
    ] {
        let args = bad.to_string();
        let out = invoke(
            &home,
            Some("current"),
            &[],
            &["theme", "artwork", "--input", &args, "--json"],
        );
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
    let mut stale = available();
    stale[1]["commands"][0]["name"] = json!("generate-image");
    rejected(&send(&stale, &offer), ErrorKind::Conflict);
    let lost_mid_import = [available(), stale.clone()].concat();
    rejected(&send(&lost_mid_import, &offer), ErrorKind::Conflict);
    stale[1]["commands"][0]["name"] = json!("imagegen");
    stale[0]["harnesses"][0]["kind"] = json!("opencode");
    rejected(&send(&stale[..1], &offer), ErrorKind::Conflict);
    let other = invoke(
        &home,
        Some("other"),
        &available()[..1],
        &[
            "theme",
            "artwork",
            "--input",
            &json!({"returned":result}).to_string(),
            "--json",
        ],
    );
    rejected(&other, ErrorKind::Conflict);
    rejected(&send(&available()[..1], &"0".repeat(64)), ErrorKind::Conflict);
    assert!(!home.xdg_config.exists());
    assert_eq!(success(&send(&available(), &offer))["status"], "review");
}

#[test]
fn a_return_requires_the_offered_generator_in_any_list_position() {
    let home = TempHome::new("art-order");
    let image = result_image(&home);
    let call = |replies: &[Value], args: Value| {
        invoke(
            &home,
            Some("current"),
            replies,
            &["theme", "artwork", "--input", &args.to_string(), "--json"],
        )
    };
    let mut initial = available();
    let second = json!({"kind":"slash","name":"generate-image"});
    initial[1]["commands"].as_array_mut().unwrap().push(second.clone());
    let offer = success(&call(&initial, json!({})));
    let returned = json!({"returned":{"offer":offer["offer"],"image":image}});
    let mut reordered = initial.clone();
    reordered[1]["commands"].as_array_mut().unwrap().reverse();
    let mut withdrawn = available();
    withdrawn[1]["commands"] = json!([second]);
    let stale = [initial.clone(), initial.clone(), withdrawn].concat();
    rejected(&call(&stale, returned.clone()), ErrorKind::Conflict);
    assert_eq!(
        success(&home.run(&["theme", "drafts", "--json"], None))["drafts"],
        json!([])
    );
    let checks = [reordered.clone(), initial, reordered].concat();
    assert_eq!(success(&call(&checks, returned))["status"], "review");
}

#[test]
fn a_return_never_asks_a_replacement_harness_for_commands() {
    let home = TempHome::new("art-replaced");
    let store = home.appearance_paths().theme_store();
    let image = result_image(&home);
    let call = |replies: &[Value], args: &Value| {
        invoke(
            &home,
            Some("current"),
            replies,
            &["theme", "artwork", "--input", &args.to_string(), "--json"],
        )
    };
    for mut returned in [json!({}), json!({"harness":"codex"})] {
        let offer = success(&call(&available(), &returned));
        assert_eq!(offer["status"], "offered");
        returned["offer"] = offer["offer"].clone();
        returned["image"] = json!(image);
        for check in 0..3 {
            let mut replies = [available(), available(), available()].concat();
            replies[2 * check]["harnesses"][0]["id"] = json!("replacement");
            rejected(&call(&replies, &json!({"returned":returned})), ErrorKind::Conflict);
        }
    }
    let page = success(&home.run(&["theme", "drafts", "--json"], None));
    assert_eq!(page["drafts"], json!([]));
    assert!(image.exists());
    assert!(store.saved_appearance().unwrap().is_none());
    assert!(store.appearance_history().unwrap().is_empty());
}

#[test]
fn an_offer_withdrawn_while_another_save_holds_the_writer_never_publishes_a_review_draft() {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};

    let home = TempHome::new("art-withdrawn");
    let offer = offered(&home);
    let image = result_image(&home);
    let returned = json!({"returned": {"offer": offer, "image": image}});
    let mut stopped = available();
    stopped[0]["harness_started"] = json!(false);
    let replies = [available(), available(), stopped].concat();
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
            .contains("could not be confirmed")
    );
    let page = success(&home.run(&["theme", "drafts", "--json"], None));
    assert_eq!(page["drafts"], json!([]));
    assert!(image.exists());
    assert!(store.saved_appearance().unwrap().is_none());
    assert!(store.appearance_history().unwrap().is_empty());
}

#[test]
fn a_returned_picture_is_a_private_trial_until_kept_or_discarded_offline() {
    use std::os::unix::fs::PermissionsExt;
    let home = TempHome::new("art-review");
    let paths = home.appearance_paths();
    let store = paths.theme_store();
    let image = result_image(&home);
    let run = |args: &[&str]| {
        let output = home.run(args, None);
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    let before = run(&["appearance", "get", "--json"]);
    let history = run(&["appearance", "history", "--json"]);
    let first = stage(&home, &image);
    let id = first["id"].as_str().unwrap();
    let second = stage(&home, &image);
    let other = second["id"].as_str().unwrap();
    assert_ne!(id, other);
    assert_ne!(first["name"], second["name"]);
    let root = paths.config_dir().join("theme-drafts").join(id);
    let record = root.join("draft.json");
    let picture = root.join("0/artwork.png");
    for file in [&root, &record, &picture] {
        assert_eq!(fs::metadata(file).unwrap().permissions().mode() & 0o077, 0);
    }
    assert!(!fs::read_to_string(&record).unwrap().contains("private-example"));
    assert_eq!(fs::read(&image).unwrap(), fs::read(&picture).unwrap());
    let row = &run(&["theme", "drafts", "--wallpapers", id, "--json"]);
    assert_eq!(row["drafts"][0]["artwork"], true);
    assert_eq!(row["wallpapers"], json!([null]));
    rejected(
        &home.run(
            &[
                "theme",
                "apply",
                "--draft",
                id,
                "--expected-revision=1",
                "--expected-appearance=0",
                "--json",
            ],
            None,
        ),
        ErrorKind::Conflict,
    );
    rejected(
        &home.run(&["theme", "save", id, "--expected-revision=1", "--json"], None),
        ErrorKind::Conflict,
    );
    assert!(store.get_theme("agent-artwork").is_none());
    assert_eq!(
        run(&["theme", "artwork", "--cancel", id, "--json"]),
        json!({"status":"discarded","id":id})
    );
    assert!(!root.exists());
    assert!(image.exists());
    let keep = json!({"keep": other}).to_string();
    let kept = run(&["theme", "artwork", "--input", &keep, "--json"]);
    assert_eq!(kept, json!({"status":"kept","id":other,"revision":2}));
    rejected(
        &home.run(&["theme", "artwork", "--cancel", other, "--json"], None),
        ErrorKind::Conflict,
    );
    let list = run(&["theme", "drafts", "--json"]);
    let rows = list["drafts"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["id"], other);
    assert_eq!(rows[0]["revision"], 2);
    assert!(rows[0].get("artwork").is_none());
    assert_eq!(run(&["appearance", "get", "--json"]), before);
    assert_eq!(run(&["appearance", "history", "--json"]), history);
    fs::remove_file(image).unwrap();
    let applied = run(&[
        "theme",
        "apply",
        "--draft",
        other,
        "--expected-revision=2",
        "--expected-appearance=0",
        "--json",
    ]);
    assert_eq!(applied["revision"], 1);
    assert_eq!(applied["theme_id"], "agent-artwork-2");
    let undo = run(&["theme", "undo", "--json"]);
    assert_eq!(undo["status"], "applied");
    assert_eq!(run(&["appearance", "get", "--json"])["theme_id"], before["theme_id"]);
    assert!(store.get_theme("agent-artwork-2").is_some());
}

#[test]
fn returned_artwork_uses_the_same_bounded_picture_import_as_a_local_draft() {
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
            &available(),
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
fn a_changed_trial_or_an_ordinary_draft_that_looks_like_one_is_never_discarded() {
    let home = TempHome::new("art-changed");
    let paths = home.appearance_paths();
    let other = "art-0123456789abcdef01234567";
    success(&home.run(&["theme", "create", other, "--json"], None));
    let input = result_image(&home);
    let trial = stage(&home, &input);
    let id = trial["id"].as_str().unwrap();
    let root = paths.config_dir().join("theme-drafts");
    let path = root.join(id);
    let extra = path.join("notes");
    fs::write(&extra, "Keep this").unwrap();
    for arg in ["--cancel", "--keep"] {
        for target in [other, id] {
            rejected(
                &home.run(&["theme", "artwork", arg, target, "--json"], None),
                ErrorKind::Conflict,
            );
        }
        assert_eq!(fs::read_to_string(&extra).unwrap(), "Keep this");
        assert!(root.join(other).join("draft.json").exists());
    }
    fs::remove_file(extra).unwrap();
    let replacement = path.join("0/artwork.png");
    fs::write(&replacement, b"Different").unwrap();
    assert!(
        !home
            .run(&["theme", "artwork", "--cancel", id, "--json"], None)
            .status
            .success()
    );
    assert_eq!(fs::read(replacement).unwrap(), b"Different");
}

#[test]
fn discard_cancels_only_this_artworks_active_desktop_preview() {
    use crowbar_ipc::line::{read_request_line, write_json_line};
    use crowbar_protocol::launcher::{MAX_PERSON_REQUEST_BYTES, SOCKET_ENV};
    use rustix::event::{PollFd, PollFlags, Timespec, poll};

    let home = TempHome::new("art-trial");
    let image = result_image(&home);
    let socket = home.root.join("launcher");
    let listener = UnixListener::bind(&socket).unwrap();
    let trial_id = "23522b3e75af4b2681f0d09ac1ea8901";
    for matched in [false, true] {
        let review = stage(&home, &image);
        let id = review["id"].as_str().unwrap();
        let current = if matched { id } else { "unrelated" };
        let serve = |command: Value, answer: Value| {
            let mut fds = [PollFd::new(&listener, PollFlags::IN)];
            let timeout = Timespec::try_from(Duration::from_secs(5)).unwrap();
            assert_eq!(poll(&mut fds, Some(&timeout)).unwrap(), 1);
            let (mut stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let line = read_request_line(&mut stream, MAX_PERSON_REQUEST_BYTES).unwrap();
            assert_eq!(
                serde_json::from_slice::<Value>(&line).unwrap(),
                json!({"op":"theme_trial","command":command})
            );
            write_json_line(&mut stream, &answer).unwrap();
        };
        std::thread::scope(|scope| {
            let server = scope.spawn(|| {
                serve(
                    json!({"action":"current"}),
                    json!({"ok":true,"trial":{
                        "trial_id":trial_id, "sequence":1,"base_revision":0,"theme_id":"draft-preview",
                        "draft":{"id":current,"revision":1,"variant":"dark"},
                        "keeps_photo":false,"background":"draft-wallpaper","expires_in_seconds":20
                    }}),
                );
                if matched {
                    serve(
                        json!({"action":"cancel","trial_id":trial_id}),
                        json!({"ok":true,"revision":0}),
                    );
                }
            });
            let output = home.run_with_env(
                &["theme", "artwork", "--cancel", id, "--json"],
                None,
                &[(SOCKET_ENV, socket.to_str().unwrap())],
            );
            server.join().unwrap();
            assert_eq!(success(&output)["status"], "discarded");
        });
    }
    assert!(
        home.appearance_paths()
            .theme_store()
            .appearance_history()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_free_model_in_the_calling_harness_can_offer_its_generator_without_sign_in() {
    let home = TempHome::new("art-free");
    let query = |replies: &[Value]| {
        success(&invoke(
            &home,
            Some("current"),
            replies,
            &["theme", "artwork", "--json"],
        ))
    };
    let mut replies = available();
    replies[0]["harnesses"][0]["state"] = json!("not-signed-in");
    replies[0]["harnesses"][0]["kind"] = json!("opencode");
    replies[1]["commands"] = json!([{"name":"generate-image"}]);
    assert_eq!(query(&replies[..1])["status"], "unavailable");
    replies[0]["free_hosted_models"] = json!(true);
    assert_eq!(query(&replies)["status"], "offered");
    let other = json!({"id":"elsewhere","kind":"opencode","name":"Elsewhere","state":"ready"});
    replies[0]["harnesses"].as_array_mut().unwrap().push(other);
    assert_eq!(query(&replies[..1])["status"], "unknown");
    replies[0]["harnesses"].as_array_mut().unwrap().pop();
    replies[0]["harnesses"][0]["kind"] = json!("codex");
    assert_eq!(query(&replies[..1])["status"], "unavailable");
    assert!(!home.xdg_config.exists());
}

#[test]
fn the_catalog_distinguishes_reviewing_artwork_from_keeping_and_applying_it() {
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
    assert_eq!(args.as_object().unwrap().len(), 4);
    assert_eq!(args["harness"], args["returned"]["properties"]["harness"]);
    assert_eq!(
        args["harness"]["enum"],
        json!(crowbar_protocol::lever::HarnessKind::ALL)
    );
    assert_eq!(args["returned"]["required"], json!(["image", "offer"]));
    assert_eq!(args["returned"]["additionalProperties"], false);
    for name in ["keep", "cancel"] {
        assert_eq!(args[name]["pattern"], "^art-[0-9a-f]{24}$");
    }
    for command in ["preview", "apply"] {
        let description = &action(command).input_schema["properties"]["id"]["description"];
        assert!(description.as_str().unwrap().contains("theme artwork"), "{description}");
    }
    assert!(action("apply").description.contains("keep the artwork"));
}

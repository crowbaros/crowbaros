use super::*;
use std::fs;
use std::io::Read;
use std::os::unix::fs::{DirBuilderExt, symlink};

struct Runtime(PathBuf);

impl Runtime {
    fn new() -> Self {
        let path = Path::new("/dev/shm").join(format!("lever-test-{}", sys::random_hex(16)));
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        Self(path)
    }

    fn secrets(&self) -> Secrets {
        let mut secrets = Secrets::default();
        secrets.set_runtime(self.0.clone());
        secrets
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn origin(thread: &str) -> Origin {
    Origin {
        thread: thread.into(),
        turn: 1,
        subagent: None,
    }
}

fn prompt() -> Prompt {
    Prompt::parse(&json!({"label":"Example","reason":"Sign in","clientRequestId":"one",
        "fields":[{"name":"item","label":"Code"}]}))
    .unwrap()
}

fn provide(secrets: &mut Secrets, thread: &str, text: &str) -> PathBuf {
    let path = secrets
        .provide(
            &origin(thread),
            &prompt(),
            BTreeMap::from([("item".into(), SecretValue::new(text))]),
            "r-live",
            None,
        )
        .unwrap();
    let reply: serde_json::Value = serde_json::from_str(&path).unwrap();
    PathBuf::from(reply["file"].as_str().unwrap())
}

fn erased(path: &Path, mut reader: File, len: usize) {
    assert!(!path.exists());
    let mut bytes = Vec::new();
    reader.read_to_end(&mut bytes).unwrap();
    assert!(bytes == vec![0; len]);
}

#[test]
fn expiry_clears_the_file_and_retry_without_inheriting_across_threads_or_turns() {
    let runtime = Runtime::new();
    let mut secrets = runtime.secrets();
    let path = provide(&mut secrets, "t-first", "example-value");
    let reader = File::open(&path).unwrap();
    let deadline = secrets.active[0].expires;
    assert!(deadline.saturating_sub(boottime()) <= Duration::from_secs(86400));
    secrets.expire(deadline.checked_sub(Duration::from_nanos(1)).unwrap());
    assert!(path.is_file());
    assert!(secrets.retry(&origin("t-first"), &prompt()).unwrap().is_ok());
    assert!(secrets.retry(&origin("t-fork"), &prompt()).is_none());
    assert!(
        secrets
            .retry(
                &Origin {
                    turn: 2,
                    ..origin("t-first")
                },
                &prompt()
            )
            .is_none()
    );
    assert_eq!(secrets.redact("t-first", "example-value"), "[redacted]");
    assert_eq!(secrets.redact("t-side", "example-value"), "example-value");
    assert!(secrets.private_on_this_machine("Value: example-value"));
    assert!(secrets.private_on_this_machine(path.to_str().unwrap()));
    assert!(!secrets.private_on_this_machine("ordinary answer"));
    secrets.bind(&origin("t-first"), &prompt(), "r-live", CallReply::Provided);
    secrets.expire(deadline);
    erased(&path, reader, 13);
    assert!(secrets.next_expiry().is_none());
    let retry = secrets.retry(&origin("t-first"), &prompt()).unwrap();
    assert!(retry.unwrap_err().contains("erased"));
    assert_eq!(secrets.redact("t-first", "example-value"), "example-value");
}

#[test]
fn a_shared_team_checks_decoded_members_against_active_private_input() {
    let runtime = Runtime::new();
    let mut secrets = runtime.secrets();
    provide(&mut secrets, "t-first", "example-value");
    let path = DefinitionPath::try_from("global/teams/check.json".to_owned()).unwrap();
    let team = r#"{"members":[{"role":"ex\u0061mple-value"}]}"#;
    assert!(!secrets.public_definition(&path, team));
    assert!(secrets.public_definition(&path, r#"{"members":[{"role":"reviewer"}]}"#));
}

#[test]
fn a_queue_receipt_owns_only_its_own_files_and_delivery_keeps_the_original_deadline() {
    let runtime = Runtime::new();
    let mut secrets = runtime.secrets();
    let before = boottime();
    let mut attach = |id: &str, value: &str| {
        let values = BTreeMap::from([("Service key".into(), SecretValue::new(value))]);
        let mut message = secrets.prepare_message("t-1", "ask-first", "", &values).ok().unwrap();
        assert!(!message.text.contains(value));
        let path = PathBuf::from(message.text.lines().last().unwrap());
        let reader = File::open(&path).unwrap();
        secrets.accept_message(&mut message, 0, Some(id));
        (path, reader)
    };
    let (first, a) = attach("q-1", "first-example");
    let (second, b) = attach("q-2", "second-example");
    let deadline = secrets.active[1].expires;
    assert!((before + Duration::from_secs(86400)..=boottime() + Duration::from_secs(86400)).contains(&deadline));
    secrets.discard_queued("q-1");
    erased(&first, a, "first-example".len());
    assert_eq!(secrets.redact("t-1", "first-example"), "first-example");
    assert_eq!(secrets.redact("t-1", "second-example"), "[redacted]");
    secrets.delivered("q-2", 2);
    secrets.discard_queued("q-2");
    secrets.end_turn("t-1", 2);
    secrets.expire(deadline.checked_sub(Duration::from_nanos(1)).unwrap());
    assert!(second.is_file());
    secrets.expire(deadline);
    erased(&second, b, "second-example".len());
    assert!(secrets.next_expiry().is_none());
}

#[test]
fn startup_erases_stale_files_without_following_links_or_touching_unrelated_files() {
    let runtime = Runtime::new();
    let mut secrets = runtime.secrets();
    let path = provide(&mut secrets, "t-1", "example-value");
    let reader = File::open(&path).unwrap();
    let folder = path.parent().unwrap();
    let other = runtime.0.join("untouched");
    fs::write(&other, b"leave alone").unwrap();
    let link = folder.join(format!("secret-{}", sys::random_hex(16)));
    symlink(&other, &link).unwrap();
    let hard_link = folder.join(format!("secret-{}", sys::random_hex(16)));
    fs::hard_link(&other, &hard_link).unwrap();
    let other_dir = runtime.0.join("elsewhere");
    fs::create_dir(&other_dir).unwrap();
    symlink(&other_dir, folder.parent().unwrap().join("t-2")).unwrap();
    let outside = other_dir.join(format!("secret-{}", sys::random_hex(16)));
    fs::write(&outside, b"leave alone").unwrap();
    assert!(private_directory(&runtime.0, "t-2").is_none());
    assert!(private_directory(&runtime.0, "../elsewhere").is_none());
    sweep(&runtime.0);
    erased(&path, reader, 13);
    for file in [other, link, hard_link, outside] {
        assert_eq!(fs::read(file).unwrap(), b"leave alone");
    }
}

#[test]
fn visible_fields_leave_ordinary_output_intact_and_a_skipped_single_field_has_no_file() {
    let runtime = Runtime::new();
    let mut secrets = runtime.secrets();
    let mut prompt = prompt();
    prompt.fields[0].secret = false;
    prompt.fields[0].optional = true;
    let original = origin("t-1");
    let values = BTreeMap::from([("item".into(), SecretValue::new("example-user"))]);
    let reply = secrets.provide(&original, &prompt, values, "r-live", None).unwrap();
    let path: serde_json::Value = serde_json::from_str(&reply).unwrap();
    assert!(path["file"].is_string());
    assert_eq!(secrets.redact("t-1", "/home/example-user"), "/home/example-user");
    let skipped = secrets
        .provide(&origin("t-2"), &prompt, BTreeMap::new(), "r-empty", None)
        .unwrap();
    assert_eq!(skipped, "{}");
}

#[test]
fn a_buffered_match_stays_private_when_a_shorter_value_expires_first() {
    let runtime = Runtime::new();
    for (first, longer, held, tail, expected) in [
        ("repeat", "repeated", "repeat", "", "[redacted]"),
        ("repeat", "repeated", "repeat", " now", "[redacted] now"),
        ("repeat", "repeated", "repeat", "ed", "[redacted]"),
        ("repeat", "repeated", "repeate", "!", "[redacted]e!"),
        ("αβγ", "aαβγ-plus", "aαβγ", " later", "a[redacted] later"),
        ("repeat", "repeated", "re", "turn", "return"),
    ] {
        let mut secrets = runtime.secrets();
        provide(&mut secrets, "t-1", first);
        provide(&mut secrets, "t-1", longer);
        let expiry = secrets.active[0].expires;
        secrets.active[1].expires = expiry + Duration::from_secs(1);
        let mut stream = OutputRedactor::default();
        assert!(stream.push(&secrets, "t-1", held).is_empty());
        secrets.expire(expiry);
        assert_eq!(secrets.redact("t-1", first), first);
        let mut result = String::new();
        for ch in tail.chars() {
            result.push_str(&stream.push(&secrets, "t-1", &ch.to_string()));
        }
        result.push_str(&stream.flush(&secrets, "t-1"));
        assert_eq!(result, expected);
    }
}

#[test]
fn every_utf8_chunk_boundary_preserves_public_text_and_hides_the_longest_active_value() {
    let runtime = Runtime::new();
    let mut secrets = runtime.secrets();
    for sample in ["12345", "αβγ", "αβγ-plus", "repeated", "repeat"] {
        provide(&mut secrets, "t-1", sample);
    }
    let text = "12345 before αβγ-plusαβγ repeated repeat αβ";
    for (first, _) in text.char_indices() {
        for (second, _) in text.char_indices().filter(|(i, _)| *i >= first) {
            let mut redactor = OutputRedactor::default();
            let mut result = String::new();
            for chunk in [&text[..first], &text[first..second], &text[second..]] {
                result.push_str(&redactor.push(&secrets, "t-1", chunk));
            }
            result.push_str(&redactor.flush(&secrets, "t-1"));
            assert_eq!(result, "12345 before [redacted][redacted] [redacted] [redacted] αβ");
        }
    }
    let mut stream = OutputRedactor::default();
    assert!(stream.push(&secrets, "t-1", "repeat").is_empty());
    secrets.clear(Some("t-1"));
    assert_eq!(stream.flush(&secrets, "t-1"), "[redacted]");
}

#[test]
fn only_the_first_matching_steer_reply_can_release_one_follow_up_even_with_no_file() {
    let runtime = Runtime::new();
    let mut prompt = prompt();
    prompt.fields[0].optional = true;
    let replies = [InputReply::Refused, InputReply::Taken, InputReply::Uncertain];
    for reply in replies {
        for repeated in replies {
            let mut secrets = runtime.secrets();
            let origin = origin("t-1");
            let recipient = Recipient {
                instance: "example".into(),
                session: Some("main".into()),
                model: None,
                mode: "ask-first".into(),
                cwd: "/tmp".into(),
            };
            secrets
                .provide(&origin, &prompt, BTreeMap::new(), "r-1", Some(recipient))
                .unwrap();
            secrets.end_turn("t-1", 1);
            secrets.forget_stopped(|_| false);
            assert_eq!(secrets.pending_inputs().len(), 1);
            let context = secrets.steer_input("r-1", 5, 2).unwrap();
            assert!(secrets.steer_input("r-1", 6, 2).is_none());
            assert!(!secrets.input_steer_answered(6, repeated));
            assert!(secrets.pending_inputs().is_empty());
            assert!(secrets.input_steer_answered(5, reply));
            assert!(!secrets.input_steer_answered(5, repeated));
            assert!(secrets.steer_input("r-1", 7, 2).is_none());
            if matches!(reply, InputReply::Refused) {
                let pending = secrets.pending_inputs();
                assert_eq!(pending.len(), 1);
                assert!(!pending[0].can_steer);
                secrets.start_input("r-1", 2);
                assert_eq!(secrets.input_context("r-1").unwrap().2, context);
                secrets.finish_input("r-1", "provided");
            }
            assert!(secrets.pending_inputs().is_empty());
            assert!(secrets.input_context("r-1").is_none());
            let expected = if matches!(reply, InputReply::Uncertain) {
                "uncertain"
            } else {
                "provided"
            };
            if matches!(reply, InputReply::Refused) {
                assert_eq!(secrets.next_receipt().unwrap().outcome, "submitted");
            }
            let receipt = secrets.next_receipt().unwrap();
            assert_eq!(receipt.request, "r-1");
            assert_eq!(receipt.outcome, expected);
            assert!(secrets.next_receipt().is_none());
        }
    }
}

#[test]
fn private_attachment_names_exclude_values_and_filenames_on_other_threads() {
    let runtime = Runtime::new();
    let mut secrets = runtime.secrets();
    let path = provide(&mut secrets, "t-first", "other-example");
    for name in ["other-example", path.file_name().unwrap().to_str().unwrap()] {
        let values = BTreeMap::from([(name.to_owned(), SecretValue::new("next-example"))]);
        assert!(secrets.prepare_message("t-second", "ask-first", "", &values).is_err());
    }
    assert!(path.is_file());
}

#[test]
fn a_queued_secret_is_bound_to_one_record_and_must_still_be_live_at_dispatch() {
    for end in ["expiry", "stop", "replace", "failed", "read-only"] {
        let runtime = Runtime::new();
        let mut secrets = runtime.secrets();
        let values = BTreeMap::from([("Service".into(), SecretValue::new("example-value"))]);
        let mut message = secrets
            .prepare_message("t-1", "ask-first", "Check", &values)
            .ok()
            .unwrap();
        let text = message.text.to_string();
        let path = PathBuf::from(text.lines().last().unwrap());
        let reader = File::open(&path).unwrap();
        secrets.accept_message(&mut message, 0, Some("q-1"));
        let expiry = secrets.active[0].expires;
        secrets.change_target("t-1", "session_changed");
        assert!(secrets.queued_ready("t-1", "q-1", &text));
        assert!(!secrets.queued_ready("t-1", "q-2", &text));
        assert!(!secrets.queued_ready("t-1", "q-1", "Check"));
        assert!(!secrets.queued_ready("t-1", "q-1", &format!("{text}-changed")));
        secrets.start_queued("q-1", 2);
        secrets.change_target("t-1", "session_changed");
        secrets.discard_queued("q-1");
        assert!(secrets.prompt_ready("t-1", 2, &text, "workspace-write").is_ok());
        assert!(secrets.prompt_ready("t-1", 3, &text, "workspace-write").is_err());
        match end {
            "expiry" => secrets.expire(expiry),
            "stop" => secrets.stop(Some("t-1")),
            "replace" => {
                fs::remove_file(&path).unwrap();
                fs::write(&path, "replacement").unwrap();
            }
            "failed" => secrets.end_turn("t-1", 2),
            _ => {}
        }
        let mode = if end == "read-only" {
            "read-only"
        } else {
            "workspace-write"
        };
        assert!(secrets.prompt_ready("t-1", 2, &text, mode).is_err());
        secrets.end_turn("t-1", 2);
        if end == "replace" {
            assert_eq!(fs::read_to_string(&path).unwrap(), "replacement");
            fs::remove_file(&path).unwrap();
        }
        erased(&path, reader, "example-value".len());
    }
}

#[test]
fn only_the_private_file_footer_of_this_thread_requires_a_live_delivery() {
    let file = format!("/run/example/crowbar-lever/secrets/t-one/secret-{}", "a".repeat(32));
    let attached = format!("Review\n\nService (private file)\n{file}");
    assert!(attached_file("t-one", &attached));
    assert!(!attached_file("t-other", &attached));
    assert!(!attached_file("t-one", "Discuss Service (private file)"));
    assert!(!attached_file("t-one", &file));
    assert!(!attached_file("t-one", &format!("{attached}\nAn example")));
    assert!(!attached_file("t-one", &attached.replace("/secrets/", "/other/")));
    assert!(!attached_file("t-one", &attached.replace("secret-", "report-")));
}

#[test]
fn retiring_unconfirmed_input_wipes_files_and_prevents_retries_only_in_the_receiving_turn() {
    let runtime = Runtime::new();
    for steer in [true, false] {
        for reason in [
            "stopped",
            "archived",
            "timed_out",
            "model_changed",
            "access_changed",
            "session_changed",
            "folder_changed",
            "goal_changed",
            "deleted",
        ] {
            let mut secrets = runtime.secrets();
            let source = origin("t-sign-in");
            let mut prompt = prompt();
            let recipient = Recipient {
                instance: "example".into(),
                session: Some("main".into()),
                model: None,
                mode: "ask-first".into(),
                cwd: "/tmp".into(),
            };
            let values = BTreeMap::from([("item".into(), SecretValue::new("example-value"))]);
            let result = secrets
                .provide(&source, &prompt, values, "r-1", Some(recipient))
                .unwrap();
            let path: serde_json::Value = serde_json::from_str(&result).unwrap();
            let path = Path::new(path["file"].as_str().unwrap());
            let reader = File::open(path).unwrap();
            secrets.end_turn(&source.thread, 1);
            assert!(!secrets.input_in_progress(&source.thread));
            if steer {
                assert!(secrets.steer_input("r-1", 7, 2).is_some());
            } else {
                secrets.dispatch_input("r-1", 2);
                secrets.start_input("r-1", 2);
                assert!(secrets.input_context("r-1").is_none());
                assert!(secrets.pending_inputs().is_empty());
            }
            assert!(secrets.input_in_progress(&source.thread));
            if reason == "timed_out" {
                secrets.expire(secrets.active[0].expires);
            } else if reason == "stopped" {
                secrets.stop_turn(Some(&source.thread), Some(2));
            } else {
                secrets.retire(Some(&source.thread), None, reason);
            }
            erased(path, reader, 13);
            assert!(!secrets.input_in_progress(&source.thread));
            assert!(!secrets.awaiting_input_delivery(&source.thread));
            assert!(!secrets.input_steer_answered(7, InputReply::Taken));
            assert!(!secrets.input_steer_answered(7, InputReply::Refused));
            let receipt = secrets.next_receipt().unwrap();
            assert_eq!(receipt.outcome, "uncertain");
            assert_eq!(receipt.unconfirmed.unwrap().1, reason);
            assert!(secrets.next_receipt().is_none());
            prompt.key = None;
            let target = Origin {
                turn: 2,
                ..source.clone()
            };
            assert_eq!(secrets.retry(&target, &prompt), Some(Err(UNCONFIRMED)));
            assert!(secrets.retry(&source, &prompt).is_none());
            secrets.end_turn(&target.thread, target.turn);
            assert!(secrets.retry(&target, &prompt).is_none());
        }
    }
}

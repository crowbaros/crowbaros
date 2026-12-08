use super::super::acts::{
    MAX_COMMAND_ARGS, PowerAct, ResolvedAct, ResolvedPlan, SERVICE_ACT_DEADLINE, ServiceVerb, SnapshotAct, SoftwareAct,
};
use super::super::exec::{StderrScanner, Utf8ChunkDecoder, failure_detail, run_root_act, run_root_act_within};
use crowbar_ipc::root_helper::{RootAct, RootErrorCode};
use std::time::{Duration, Instant};

#[test]
fn a_root_command_resolves_its_program_and_shows_each_argument_exactly() {
    let resolved = ResolvedAct::resolve(
        &RootAct::Command {
            argv: vec!["true".into(), "two words".into(), "it's".into(), "--flag=x".into()],
            cwd: "/".into(),
        },
        &|| false,
    )
    .unwrap();
    let ResolvedAct::Command { program, args, cwd } = &resolved else {
        panic!("expected a command, got {resolved:?}");
    };
    assert!(program.starts_with('/') && program.ends_with("/true"), "{program}");
    assert_eq!(args, &vec!["two words".to_string(), "it's".into(), "--flag=x".into()]);
    assert_eq!(cwd, "/");
    assert_eq!(
        ResolvedPlan::Single(resolved.clone()).canonical_act_text(),
        format!("command: {program} 'two words' 'it'\\''s' --flag=x\nin: /")
    );

    let forged = ResolvedAct::resolve(
        &RootAct::Command {
            argv: vec![
                "/usr/bin/true".into(),
                "x\naction: software update".into(),
                "a\tb\\n".into(),
            ],
            cwd: "/".into(),
        },
        &|| false,
    )
    .unwrap();
    let text = ResolvedPlan::Single(forged).canonical_act_text();
    assert_eq!(text.lines().count(), 2, "{text}");
    assert!(text.contains("$'x\\naction: software update'"), "{text}");
    assert!(text.contains("$'a\\tb\\\\n'"), "{text}");
    assert!(!text.contains('\t'), "{text}");

    assert!(
        ResolvedAct::resolve(
            &RootAct::Command {
                argv: vec!["/opt/tool-not-yet/bin/tool".into()],
                cwd: "/opt/dir-not-yet".into(),
            },
            &|| false,
        )
        .is_ok()
    );
    let missing_dir = ResolvedAct::Command {
        program: "/usr/bin/true".into(),
        args: Vec::new(),
        cwd: "/no/such/dir-for-root-helper-test".into(),
    };
    assert!(run_root_act(&missing_dir, &|| false, &mut |_, _| {}).is_err());

    let bad = [
        (vec![], "/"),
        (vec!["bin/true".to_string()], "/"),
        (vec!["no-such-program-anywhere".to_string()], "/"),
        (vec!["/usr/bin/true".to_string()], "tmp"),
        (vec!["/usr/bin/true".to_string(), "a\0b".to_string()], "/"),
        (vec!["/usr/bin/true".to_string(); MAX_COMMAND_ARGS + 1], "/"),
    ];
    for (argv, cwd) in bad {
        let err = ResolvedAct::resolve(
            &RootAct::Command {
                argv: argv.clone(),
                cwd: cwd.into(),
            },
            &|| false,
        )
        .unwrap_err();
        assert_eq!(err.0, RootErrorCode::InvalidInput, "{argv:?} in {cwd}: {}", err.1);
    }
}

#[test]
fn a_root_command_runs_in_its_directory_with_a_plain_environment_and_fails_on_its_exit_status() {
    let dir = std::env::temp_dir();
    let dir = dir.canonicalize().unwrap();
    let act = ResolvedAct::Command {
        program: "/bin/sh".into(),
        args: vec![
            "-c".into(),
            "pwd; printf '%s' \"${CROWBAR_ROOT_HELPER_SOCKET:-none}\"".into(),
        ],
        cwd: dir.to_string_lossy().into_owned(),
    };
    let mut out = String::new();
    let result = run_root_act(&act, &|| false, &mut |_, text| out.push_str(text)).unwrap();
    assert_eq!(out, format!("{}\nnone", dir.display()));
    assert_eq!(result["exit_code"], 0);
    assert_eq!(result["cwd"], dir.to_string_lossy().as_ref());

    let failing = ResolvedAct::Command {
        program: "/bin/sh".into(),
        args: vec!["-c".into(), "echo nope >&2; exit 3".into()],
        cwd: "/".into(),
    };
    let (code, message) = run_root_act(&failing, &|| false, &mut |_, _| {}).unwrap_err();
    assert_eq!(code, RootErrorCode::IoError);
    assert!(message.contains("nope"), "{message}");
    let noisy = ResolvedAct::Command {
        program: "/bin/sh".into(),
        args: vec!["-c".into(), "echo 'ERROR: only a word' >&2".into()],
        cwd: "/".into(),
    };
    assert!(run_root_act(&noisy, &|| false, &mut |_, _| {}).is_ok());
    let says_on_stdout = ResolvedAct::Command {
        program: "/bin/sh".into(),
        args: vec![
            "-c".into(),
            "echo 'timeout: down: /var/service/x: 1s, normally up, want up'; exit 1".into(),
        ],
        cwd: "/".into(),
    };
    let (code, message) = run_root_act(&says_on_stdout, &|| false, &mut |_, _| {}).unwrap_err();
    assert_eq!(code, RootErrorCode::IoError);
    assert!(message.contains("timeout: down: /var/service/x"), "{message}");
}

/// A service act whose `sv` hangs, as on a service's own `check` program
/// that never returns, is ended with its process group, so the act lock is
/// never held for good (#587).
#[test]
fn an_act_past_its_deadline_is_ended_with_its_process_group() {
    let service = ResolvedAct::Service {
        verb: ServiceVerb::Start,
        name: "sshd".into(),
    };
    assert_eq!(service.deadline(), Some(SERVICE_ACT_DEADLINE));
    assert!(service.leads_own_group());
    for other in [
        ResolvedAct::Software(SoftwareAct::Update),
        ResolvedAct::Power(PowerAct::Sleep),
    ] {
        assert_eq!(other.deadline(), None, "{other:?}");
    }

    let dir = std::env::temp_dir().join(format!("cb-rh-deadline-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let pidfile = dir.join("child.pid");
    let hung = ResolvedAct::Command {
        program: "/bin/sh".into(),
        args: vec!["-c".into(), format!("sleep 30 & echo $! > {}; wait", pidfile.display())],
        cwd: "/".into(),
    };
    assert!(hung.leads_own_group());
    let started = Instant::now();
    let (code, message) =
        run_root_act_within(&hung, &|| false, &mut |_, _| {}, Some(Duration::from_millis(300))).unwrap_err();
    assert_eq!(code, RootErrorCode::IoError);
    assert!(message.contains("did not finish within"), "{message}");
    // Coarse upper bound only to show early abort; the pidfile check below proves group termination.
    assert!(started.elapsed() < Duration::from_secs(10), "{:?}", started.elapsed());
    let child: u32 = std::fs::read_to_string(&pidfile)
        .expect("the shell wrote its background child's pid before the deadline")
        .trim()
        .parse()
        .expect("a pid");
    let gone = |pid: u32| {
        std::fs::read_to_string(format!("/proc/{pid}/stat")).map_or(true, |stat| {
            stat.rsplit(')')
                .next()
                .is_some_and(|rest| rest.trim_start().starts_with('Z'))
        })
    };
    let deadline = Instant::now() + Duration::from_secs(2);
    while !gone(child) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(gone(child), "the background child {child} outlived the deadline");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_service_act_gives_svs_reason_before_its_check_programs_words() {
    let service = ResolvedAct::Service {
        verb: ServiceVerb::Stop,
        name: "sshd".into(),
    };
    let sv_said = "timeout: run: /var/service/sshd: (pid 9) 40s, want down";
    assert_eq!(failure_detail(&service, "not ready", sv_said), sv_said);
    assert_eq!(failure_detail(&service, "not ready", ""), "not ready");
    let command = ResolvedAct::Command {
        program: "/bin/true".into(),
        args: Vec::new(),
        cwd: "/".into(),
    };
    assert_eq!(failure_detail(&command, "nope", sv_said), "nope");
    assert_eq!(failure_detail(&command, "", sv_said), sv_said);
}

#[test]
fn a_failing_commands_last_stdout_line_stays_whole_across_reads() {
    let act = ResolvedAct::Command {
        program: "/bin/sh".into(),
        args: vec![
            "-c".into(),
            "printf 'timeout: '; sleep 0.1; echo 'down: /var/service/x: 1s, want up'; echo 'not ready' >&2; exit 1"
                .into(),
        ],
        cwd: "/".into(),
    };
    let (_, message) = run_root_act(&act, &|| false, &mut |_, _| {}).unwrap_err();
    assert!(message.contains("not ready"), "{message}");
    let quiet = ResolvedAct::Command {
        program: "/bin/sh".into(),
        args: vec![
            "-c".into(),
            "printf 'timeout: '; sleep 0.1; echo 'down: /var/service/x: 1s, want up'; exit 1".into(),
        ],
        cwd: "/".into(),
    };
    let (_, message) = run_root_act(&quiet, &|| false, &mut |_, _| {}).unwrap_err();
    assert!(message.contains("timeout: down: /var/service/x"), "{message}");
}

#[test]
fn a_stop_ends_a_command_that_closed_its_output_and_runs_on() {
    let act = ResolvedAct::Command {
        program: "/bin/sh".into(),
        args: vec!["-c".into(), "exec >&- 2>&-; sleep 30".into()],
        cwd: "/".into(),
    };
    let started = Instant::now();
    let gone_after = started + Duration::from_millis(300);
    let (code, message) = run_root_act(&act, &|| Instant::now() >= gone_after, &mut |_, _| {}).unwrap_err();
    assert_eq!(code, RootErrorCode::Unavailable);
    assert!(message.contains("ended"), "{message}");
    assert!(started.elapsed() < Duration::from_secs(10), "{:?}", started.elapsed());
}

#[test]
fn a_command_that_leaves_a_child_holding_its_output_still_ends() {
    let act = ResolvedAct::Command {
        program: "/bin/sh".into(),
        args: vec!["-c".into(), "sleep 30 & echo started".into()],
        cwd: "/".into(),
    };
    let started = Instant::now();
    let mut out = String::new();
    let result = run_root_act(&act, &|| false, &mut |_, text| out.push_str(text));
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(out, "started\n");
    assert!(started.elapsed() < Duration::from_secs(10), "{:?}", started.elapsed());
}

#[test]
fn a_stop_ends_an_explicit_command_and_all_it_began() {
    let marker = std::env::temp_dir().join(format!("cb-rh-stop-{}", std::process::id()));
    let _ = std::fs::remove_file(&marker);
    let act = ResolvedAct::Command {
        program: "/bin/sh".into(),
        args: vec!["-c".into(), format!("(sleep 2; touch {}) & sleep 30", marker.display())],
        cwd: "/".into(),
    };
    let started = Instant::now();
    let gone_after = started + Duration::from_millis(300);
    let result = run_root_act(&act, &|| Instant::now() >= gone_after, &mut |_, _| {});
    let (code, message) = result.unwrap_err();
    assert_eq!(code, RootErrorCode::Unavailable);
    assert!(message.contains("ended"), "{message}");
    assert!(started.elapsed() < Duration::from_secs(10), "{:?}", started.elapsed());
    std::thread::sleep(Duration::from_millis(2500));
    assert!(!marker.exists(), "a child the command began went on after the Stop");
}

#[test]
fn power_and_snapshot_acts_show_what_they_do_and_power_runs_voids_own_commands() {
    assert_eq!(
        ResolvedAct::Power(PowerAct::Restart).command_spec(),
        Some(("/usr/bin/reboot".to_string(), Vec::new()))
    );
    assert_eq!(
        ResolvedAct::Power(PowerAct::Off).command_spec(),
        Some(("/usr/bin/poweroff".to_string(), Vec::new()))
    );
    assert_eq!(
        ResolvedAct::Power(PowerAct::Sleep).command_spec(),
        Some(("/usr/bin/zzz".to_string(), Vec::new()))
    );
    assert_eq!(
        ResolvedPlan::Single(ResolvedAct::Power(PowerAct::Sleep)).canonical_act_text(),
        "action: power sleep\neffect: the desktop locks and the machine sleeps\ncommand: /usr/bin/zzz"
    );
    let restore = ResolvedAct::Snapshots(SnapshotAct::Restore { label: "before".into() });
    assert_eq!(restore.command_spec(), None);
    assert_eq!(
        ResolvedPlan::Single(restore).canonical_act_text(),
        "action: snapshots restore\nlabel: before\neffect: the system files return to this snapshot at the next boot; home stays as it is"
    );
}

#[test]
fn utf8_chunk_decoder_reassembles_split_multibyte_characters() {
    let sample = "Removing ‘tree’ — done ✓\n";
    let bytes = sample.as_bytes();
    let mut decoder = Utf8ChunkDecoder::default();
    let mut out = String::new();
    for chunk in bytes.chunks(2) {
        out.push_str(&decoder.push(chunk));
    }
    out.push_str(&decoder.finish());
    assert_eq!(out, sample);
}

#[test]
fn stderr_scanner_detects_error_past_4kib_and_retains_tail() {
    let mut scanner = StderrScanner::default();
    let filler = "warning: benign notice line\n".repeat(250);
    assert!(filler.len() > 4096);
    scanner.push(&filler);
    scanner.push("ERR");
    scanner.push("OR: package conflict at end\n");
    let (failed, tail) = scanner.finish();
    assert!(failed, "ERROR: after >4 KiB of warnings must still be detected");
    assert!(tail.len() <= 4096);
    assert!(tail.contains("ERROR: package conflict at end"), "{tail}");
}

#[test]
fn a_service_act_runs_sv_on_the_services_own_directory() {
    let act = ResolvedAct::Service {
        verb: ServiceVerb::Restart,
        name: "sshd".into(),
    };
    assert_eq!(
        act.command_spec(),
        Some((
            "/usr/bin/sv".to_string(),
            vec!["restart".to_string(), "/var/service/sshd".to_string()]
        ))
    );
    assert_eq!(act.audit_label(), "act:services.restart");
}

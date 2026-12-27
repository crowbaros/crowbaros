use super::super::SystemTools;
use super::super::acts::{PowerAct, ResolvedAct, Resolver, SERVICE_ACT_DEADLINE, ServiceAct, SnapshotAct, SoftwareAct};
use super::super::clean_up::Tools;
use super::super::exec::{
    StderrScanner, Utf8ChunkDecoder, failure_detail, run_install, run_root_act, run_root_act_within,
};
use super::super::installed::Installed;
use super::FakeBackend;
use super::clean_up::{has_xbps_and_is_root, publish, runs};
use crowbar_ipc::root_helper::{
    ActRow, MAX_COMMAND_ARGS, OutputStream, RootAct, RootErrorCode, UPDATE_THE_SYSTEM_FIRST,
};
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::path::Path;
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
        resolved.words().rows,
        [
            ActRow::machine("Command", format!("{program} 'two words' 'it'\\''s' --flag=x")),
            ActRow::machine("In", "/"),
        ]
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
    let rows = forged.words().rows;
    assert_eq!(rows.len(), 2, "{rows:?}");
    let command = &rows[0].value;
    assert!(command.contains("$'x\\naction: software update'"), "{command}");
    assert!(command.contains("$'a\\tb\\\\n'"), "{command}");
    assert!(!command.contains('\t') && !command.contains('\n'), "{command}");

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

fn is_gone(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat")).map_or(true, |stat| {
        stat.rsplit(')')
            .next()
            .is_some_and(|rest| rest.trim_start().starts_with('Z'))
    })
}

/// A service act whose `sv` hangs, as on a service's own `check` program
/// that never returns, is ended with its process group, so the act lock is
/// never held for good (#587).
#[test]
fn an_act_past_its_deadline_is_ended_with_its_process_group() {
    let service = ResolvedAct::Service {
        verb: ServiceAct::Start,
        name: "sshd".into(),
    };
    assert_eq!(service.deadline(), Some(SERVICE_ACT_DEADLINE));
    assert!(service.leads_own_group());
    for other in [
        ResolvedAct::Software(SoftwareAct::Update { xbps_on_hold: false }),
        ResolvedAct::Power(PowerAct::Sleep),
    ] {
        assert_eq!(other.deadline(), None, "{other:?}");
    }

    let dir = std::env::temp_dir().join(format!("cb-rh-deadline-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let pidfile = dir.join("child.pid");
    let hung = ResolvedAct::Command {
        program: "/bin/sh".into(),
        args: vec!["-c".into(), format!("sleep 60 & echo $! > {}; wait", pidfile.display())],
        cwd: "/".into(),
    };
    assert!(hung.leads_own_group());
    let mut child = None;
    for deadline in [
        Duration::from_millis(300),
        Duration::from_secs(3),
        Duration::from_secs(15),
    ] {
        let (code, message) = run_root_act_within(&hung, &hung.commands(), &|| false, &mut |_, _| {}, Some(deadline))
            .flatten()
            .unwrap_err();
        assert_eq!(code, RootErrorCode::IoError);
        assert!(message.contains("did not finish within"), "{message}");
        child = std::fs::read_to_string(&pidfile)
            .ok()
            .and_then(|pid| pid.trim().parse::<u32>().ok());
        if child.is_some() {
            break;
        }
    }
    let child = child.expect("the shell wrote its background child's pid before the deadline");
    let deadline = Instant::now() + Duration::from_secs(20);
    while !is_gone(child) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(is_gone(child), "the background child {child} outlived the deadline");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_service_act_gives_svs_reason_before_its_check_programs_words() {
    let service = ResolvedAct::Service {
        verb: ServiceAct::Stop,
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
    let act = ResolvedAct::Command {
        program: "/bin/sh".into(),
        args: vec!["-c".into(), "sleep 60 & echo $!; wait".into()],
        cwd: "/".into(),
    };
    let out = RefCell::new(String::new());
    let result = run_root_act(&act, &|| out.borrow().contains('\n'), &mut |_, text| {
        out.borrow_mut().push_str(text);
    });
    let (code, message) = result.unwrap_err();
    assert_eq!(code, RootErrorCode::Unavailable);
    assert!(message.contains("ended"), "{message}");
    let child: u32 = out.borrow().trim().parse().expect("the child's pid");
    let deadline = Instant::now() + Duration::from_secs(20);
    while !is_gone(child) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(is_gone(child), "a child the command began went on after the Stop");
}

#[test]
fn power_and_snapshot_acts_show_what_they_do_and_power_runs_voids_own_commands() {
    assert_eq!(
        ResolvedAct::Power(PowerAct::Restart).commands(),
        [("/usr/bin/reboot".to_string(), Vec::new())]
    );
    assert_eq!(
        ResolvedAct::Power(PowerAct::Off).commands(),
        [("/usr/bin/poweroff".to_string(), Vec::new())]
    );
    assert_eq!(
        ResolvedAct::Power(PowerAct::Sleep).commands(),
        [("/usr/bin/zzz".to_string(), Vec::new())]
    );
    let restore = ResolvedAct::Snapshots(SnapshotAct::Restore { label: "before".into() });
    assert_eq!(restore.commands(), []);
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
        verb: ServiceAct::Restart,
        name: "sshd".into(),
    };
    assert_eq!(
        act.commands(),
        [(
            "/usr/bin/sv".to_string(),
            vec!["restart".to_string(), "/var/service/sshd".to_string()]
        )]
    );
    assert_eq!(act.audit_label(), "act:services.restart");
}

const STAND_IN_XBPS: &str = r#"cd "${0%/*}" || exit 1
echo "$*" >> asked
if [ -e mirror-down ]; then echo "ERROR: [reposync] failed to fetch the index" >&2; fi
case "$*" in
  "-Suy xbps")
    if [ -e not-carried ]; then echo "ERROR: Package 'xbps' not found in repository pool." >&2; exit 2; fi
    if [ -e unwritable ]; then echo "ERROR: xbps-2.0_1: failed to unpack" >&2; exit 1; fi
    if [ -e no-archive ]; then echo "ERROR: xbps-2.0_1: No such file or directory" >&2; exit 2; fi
    if [ "$(cat xbps)" = 2.0_1 ]; then echo "Package 'xbps' is up to date." >&2; exit 0; fi
    echo 2.0_1 > needs-xbps
    if [ -e held ]; then echo "xbps-2.0_1: on hold"; exit 0; fi
    echo 2.0_1 > xbps
    echo "xbps-2.0_1: updated successfully." ;;
  -Suy)
    if [ ! -e not-carried ] && [ "$(cat xbps)" != 2.0_1 ]; then
      echo "ERROR: The 'xbps' package must be updated, please run \`xbps-install -u xbps\`" >&2
      exit 16
    fi
    echo 2.0_1 > needs-xbps
    echo 2.0_1 > tool
    echo "tool-2.0_1: updated successfully." ;;
  *) exit 2 ;;
esac
"#;

struct StandInUpdate {
    dir: tempfile::TempDir,
    xbps_on_hold: bool,
}

impl StandInUpdate {
    fn new(xbps: &str, state: Option<&str>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        for (name, text) in [
            ("xbps-install", STAND_IN_XBPS),
            ("xbps", xbps),
            ("needs-xbps", "1.0_1"),
            ("tool", "1.0_1"),
        ] {
            std::fs::write(dir.path().join(name), text).unwrap();
        }
        if let Some(state) = state {
            std::fs::write(dir.path().join(state), "").unwrap();
        }
        Self {
            dir,
            xbps_on_hold: state == Some("held"),
        }
    }

    fn run(&self) -> (Result<serde_json::Value, (RootErrorCode, String)>, String) {
        let act = ResolvedAct::Software(SoftwareAct::Update {
            xbps_on_hold: self.xbps_on_hold,
        });
        let commands: Vec<_> = act
            .commands()
            .into_iter()
            .map(|(program, args)| {
                assert_eq!(program, "/usr/bin/xbps-install");
                let stand_in = self.dir.path().join("xbps-install").to_string_lossy().into_owned();
                ("/bin/sh".to_string(), std::iter::once(stand_in).chain(args).collect())
            })
            .collect();
        let mut out = String::new();
        let ran = run_root_act_within(&act, &commands, &|| false, &mut |_, text| out.push_str(text), None).flatten();
        (ran, out)
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.dir.path().join(name))
            .unwrap()
            .trim()
            .to_string()
    }

    fn installed(&self) -> [String; 3] {
        ["xbps", "needs-xbps", "tool"].map(|name| self.read(name))
    }
}

#[test]
fn an_install_marks_what_it_was_asked_for_as_chosen_and_a_mark_that_fails_does_not_fail_it() {
    let act = ResolvedAct::Software(SoftwareAct::install(vec!["tree".into(), "nss".into()], false));
    let words = |command: &str| -> Vec<String> { command.split(' ').map(str::to_string).collect() };
    assert_eq!(
        act.commands(),
        [
            ("/usr/bin/xbps-install".to_string(), words("-y -- tree nss")),
            ("/usr/bin/xbps-pkgdb".to_string(), words("-m manual -- tree nss")),
        ]
    );
    let dir = tempfile::tempdir().unwrap();
    let stand_in = |name: &str, program: &str| {
        let link = dir.path().join(name);
        std::os::unix::fs::symlink(program, &link).unwrap();
        (link.to_string_lossy().into_owned(), Vec::new())
    };
    let good = stand_in("xbps-install", "/bin/true");
    let bad = stand_in("not-installed", "/bin/false");
    let mark = stand_in("xbps-pkgdb", "/bin/false");
    let there = Listed {
        listed: "ii tree-2.1_1 Lists\nii nss-3_1 Security\n",
        ..NOTHING_THERE
    };
    let runs =
        |install: &(String, Vec<String>)| run_install(&act, &[install.clone(), mark.clone()], &there, &mut |_, _| {});
    assert_eq!(
        runs(&good).unwrap(),
        serde_json::json!({ "action": "install", "packages": ["tree", "nss"], "exit_code": 0 })
    );
    assert!(runs(&bad).unwrap_err().1.contains("not-installed exited with"));
}

struct Listed {
    listed: &'static str,
    provided: &'static str,
    dependencies: &'static str,
    tree: &'static str,
    would_install: Result<&'static str, &'static str>,
}

const NOTHING_THERE: Listed = Listed {
    listed: "",
    provided: "",
    dependencies: "",
    tree: "",
    would_install: Ok(""),
};

impl Tools for Listed {
    fn query(&self, args: &[&str]) -> Result<Option<String>, String> {
        let rows = match args {
            ["-l"] => self.listed,
            ["-s", "", "-p", "provides"] => self.provided,
            ["-s", "", "-p", "run_depends"] => self.dependencies,
            ["-x", "--fulldeptree", "--", "app"] => self.tree,
            _ => panic!("{args:?}"),
        };
        Ok(Some(rows.into()))
    }

    fn would_install(&self, _packages: &[&str]) -> Result<String, String> {
        self.would_install.map(Into::into).map_err(Into::into)
    }

    fn would_remove(&self, _packages: &[&str]) -> Result<String, String> {
        unreachable!()
    }

    fn run(
        &self,
        _program: &str,
        _args: Vec<String>,
        _on_output: &mut dyn FnMut(OutputStream, &str),
    ) -> Result<(), String> {
        unreachable!()
    }
}

fn install_on(installed: Installed, packages: &[&str]) -> ResolvedAct {
    let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
    backend.installed = installed;
    let packages: Vec<String> = packages.iter().map(ToString::to_string).collect();
    let install = RootAct::software_install(&packages, None);
    Resolver::for_one_request(&backend).resolve(&install).unwrap()
}

#[test]
fn an_install_marks_the_packages_that_are_there_by_their_own_names_and_apart_from_the_rest() {
    let installed = Installed::read(&Listed {
        listed: "ii gawk-5.4.2_1    GNU awk\nii zlib-1.4_1  Compression\nuu python3-3.14.10_1 Python\nii dash-0.5_3 Shell\nii bash-5.3_2 Shell\n",
        provided: "gawk-5.4.2_1: cmd:awk-0_1\ngawk-5.4.2_1: awk-0_1\ndash-0.5_3: posix-shell-0_1\nbash-5.3_2: posix-shell-0_1\n",
        ..NOTHING_THERE
    })
    .unwrap();
    for (asked, marked) in [
        (&["zlib"][..], &["zlib"][..]),
        (&["zlib", "awk"], &["zlib gawk"]),
        (&["awk", "gawk", "awk-0_1"], &["gawk"]),
        (&["zlib-1.0_1", "zlib-1.4_1"], &["zlib"]),
        (&["posix-shell"], &["bash dash"]),
        (&["cron-daemon", "zlib", "tree"], &["zlib", "cron-daemon tree"]),
        (&["python3-devel", "python3-3.14"], &["python3-devel python3-3.14"]),
        (&["tree-2.1_1"], &["tree-2.1_1"]),
    ] {
        let act = install_on(installed.clone(), asked);
        let commands: Vec<String> = act
            .commands()
            .into_iter()
            .map(|(program, args)| format!("{program} {}", args.join(" ")))
            .collect();
        let mut expected = vec![format!("/usr/bin/xbps-install -y -- {}", asked.join(" "))];
        expected.extend(
            marked
                .iter()
                .map(|names| format!("/usr/bin/xbps-pkgdb -m manual -- {names}")),
        );
        assert_eq!(commands, expected);
        let rows = act.words().rows;
        let shown: Vec<_> = rows
            .iter()
            .map(|row| (row.label.as_str(), row.value.as_str()))
            .collect();
        assert_eq!(shown[0], ("Packages", asked.join(" ").as_str()));
        assert_eq!(shown[1], ("Command", expected[0].as_str()));
        let then: Vec<_> = expected[1..].iter().map(|command| ("Then", command.as_str())).collect();
        assert_eq!(shown[2..], then);
    }
}

fn goes_by(root: &Path, repo: &str) {
    let settings = root.join("etc/xbps.d");
    std::fs::create_dir_all(&settings).unwrap();
    std::fs::write(settings.join("repo.conf"), format!("repository={repo}\n")).unwrap();
}

#[test]
fn xbps_itself_marks_what_was_asked_for_beside_a_name_that_is_no_package() {
    if !has_xbps_and_is_root() {
        return;
    }
    let (root, repo) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (root, repo_path) = (root.path().to_str().unwrap(), repo.path().to_str().unwrap());
    publish(
        repo.path(),
        &[
            ("library", "usr/lib/library.so.1", &[]),
            ("other", "usr/lib/other.so.1", &[]),
            ("gawk", "usr/bin/gawk", &["--provides", "awk-0_1"]),
            ("cronie", "usr/bin/crond", &["--provides", "cron-daemon-0_1"]),
            ("tree", "usr/bin/tree", &[]),
        ],
    );
    goes_by(Path::new(root), repo_path);
    let there = ["library", "other", "gawk"];
    let from_repo = ["-r", root, "-i", "-R", repo_path];
    runs("/usr/bin/xbps-install", &[&from_repo[..], &["-y"], &there].concat());
    runs(
        "/usr/bin/xbps-pkgdb",
        &[&["-r", root, "-m", "auto"][..], &there].concat(),
    );

    let tools = SystemTools { root: root.into() };
    let act = install_on(
        Installed::read(&tools).unwrap(),
        &["library", "awk", "cron-daemon", "tree"],
    );
    let commands: Vec<_> = act
        .commands()
        .into_iter()
        .map(|(program, args)| {
            let place = if program.ends_with("xbps-install") {
                &from_repo[..]
            } else {
                &from_repo[..2]
            };
            let args = place.iter().map(ToString::to_string).chain(args).collect();
            (program, args)
        })
        .collect();
    run_install(&act, &commands, &tools, &mut |_, _| {}).unwrap();
    let is_automatic = |name: &str| {
        let mark = tools.query(&["-p", "automatic-install", name]).unwrap();
        mark.is_some_and(|mark| mark.trim() == "yes")
    };
    assert_eq!(
        ["library", "gawk", "cronie", "tree", "other"].map(is_automatic),
        [false, false, false, false, true]
    );
}

#[test]
fn an_install_of_a_package_that_is_there_already_succeeds_and_one_that_printed_another_error_does_not() {
    let install = StandInInstall::new();
    let says = |words: &str, status: u8, listed| {
        install.says(words, status);
        install
            .run(
                &["tree"],
                &Listed {
                    listed,
                    ..NOTHING_THERE
                },
            )
            .0
    };
    let there = "ii tree-2.1_1 Lists\n";
    let already = "ERROR: Package 'tree' already installed.";
    assert!(says(already, 0, there).is_ok());
    assert!(says(already, 1, there).is_err());
    assert!(says(&format!("{already}\nERROR: tree-2.1_1: broken"), 0, "").is_err());
}

const STAND_IN_INSTALL: &str = r#"cd "${0%/*}" || exit 1
echo "$*" >> asked
case "$1" in
  -S) echo "ERROR: [reposync] failed to fetch the index" >&2; exit "$(cat list)" ;;
  -y) cat words >&2; exit "$(cat status)" ;;
esac
"#;

struct StandInInstall(tempfile::TempDir);

impl StandInInstall {
    fn new() -> Self {
        let install = Self(tempfile::tempdir().unwrap());
        for (name, text) in [("xbps", STAND_IN_INSTALL), ("list", "0")] {
            install.write(name, text);
        }
        install.says("", 0);
        install
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.0.path().join(name), text).unwrap();
    }

    fn says(&self, words: &str, status: u8) {
        self.write("words", words);
        self.write("status", &status.to_string());
    }

    fn run(&self, packages: &[&str], tools: &dyn Tools) -> (Result<(), (RootErrorCode, String)>, String) {
        self.write("asked", "");
        let packages = packages.iter().map(ToString::to_string).collect();
        let act = ResolvedAct::Software(SoftwareAct::install(packages, true));
        let stand_in = self.0.path().join("xbps").to_string_lossy().into_owned();
        let commands: Vec<_> = act
            .commands()
            .into_iter()
            .map(|(_, args)| ("/bin/sh".to_string(), [vec![stand_in.clone()], args].concat()))
            .collect();
        let mut out = String::new();
        let ran = run_install(&act, &commands, tools, &mut |_, text| out.push_str(text));
        (ran.map(drop), out)
    }

    fn asked(&self) -> String {
        std::fs::read_to_string(self.0.path().join("asked")).unwrap()
    }
}

#[test]
fn an_install_that_would_change_what_is_installed_stops_once_the_lists_are_loaded() {
    let install = StandInInstall::new();
    let run = |would_install| {
        let tools = Listed {
            would_install,
            listed: "ii tree-2.1_1 Lists\nii old-1.0_1 Old\n",
            ..NOTHING_THERE
        };
        (install.run(&["tree"], &tools).0, install.asked())
    };
    let new = "tree-2.1_1 install x86_64 https://example.org 10 5\nhalf-1_1 configure x86_64 https://example.org 1 1\n";
    for list in ["0", "1"] {
        install.write("list", list);
        assert_eq!(
            run(Ok(new)),
            (Ok(()), "-S\n-y -- tree\n-m manual -- tree\n".to_string())
        );
    }
    let (ran, asked) = run(Ok(
        "lib-2.0_1 update x86_64 https://example.org 10 5\ntree-2.1_1 install x86_64 https://example.org 10 5\n",
    ));
    let (code, message) = ran.unwrap_err();
    assert_eq!(code, RootErrorCode::Conflict);
    assert!(
        message.starts_with(UPDATE_THE_SYSTEM_FIRST) && message.contains("lib-2.0_1"),
        "{message}"
    );
    assert_eq!(asked, "-S\n");
    let in_words = |printed: &str, words: &str| format!("{words}\n{printed}");
    let unresolved = "/usr/bin/xbps-install (exit status: 8): ERROR: Transaction aborted due to unresolved shlibs.";
    let conflict = "/usr/bin/xbps-install (exit status: 11): CONFLICT: old-1.0_1 with tree-2.1_1 in transaction (matched by tree>=0)";
    let gone = "/usr/bin/xbps-install (exit status: 2): ERROR: Package 'tree' not found in repository pool.";
    let update_first = "The system has to be updated first: this does not go with the packages that are installed. Void's packages are updated together, never one alone. If no update waits, try again later.";
    let remove = "It conflicts with old, so it was stopped. Remove old first, then try again.";
    for (printed, code, message) in [
        (unresolved, RootErrorCode::Conflict, in_words(unresolved, update_first)),
        (conflict, RootErrorCode::Conflict, in_words(conflict, remove)),
        (gone, RootErrorCode::IoError, gone.to_string()),
    ] {
        let (ran, asked) = run(Err(printed));
        assert_eq!((ran.unwrap_err(), asked.as_str()), ((code, message), "-S\n"));
    }
}

#[test]
fn an_install_sets_up_what_is_there_half_installed_and_is_done_only_when_every_package_is_in_place() {
    let half = Installed::read(&Listed {
        listed: "uu gawk-5.4_1 GNU awk\nii tree-2.1_1 Lists\nuu nano-9_1 Editor\n",
        provided: "gawk-5.4_1: awk-0_1\n",
        ..NOTHING_THERE
    })
    .unwrap();
    for (asked, set_up) in [
        (&["awk", "tree", "new"][..], Some("gawk")),
        (&["nano-9_1", "awk"], Some("gawk nano")),
        (&["tree", "new"], None),
    ] {
        let act = install_on(half.clone(), asked);
        let commands = act.commands();
        let reconfigure = (commands.iter()).find(|(program, _)| program == "/usr/bin/xbps-reconfigure");
        assert_eq!(
            reconfigure.map(|(_, args)| args.join(" ")),
            set_up.map(|names| format!("-- {names}"))
        );
        let first = &commands[0].1;
        assert_eq!(first.join(" "), format!("-y -- {}", asked.join(" ")));
        let shown: Vec<_> = act.words().rows.into_iter().map(|row| row.value).collect();
        let is_shown = |names| shown.contains(&format!("/usr/bin/xbps-reconfigure -- {names}"));
        assert!(set_up.is_none_or(is_shown), "{shown:?}");
    }
    let install = StandInInstall::new();
    let ends = |listed| {
        install
            .run(
                &["tree", "nano"],
                &Listed {
                    listed,
                    ..NOTHING_THERE
                },
            )
            .0
    };
    assert_eq!(ends("ii tree-2.1_1 Lists\nii nano-9_1 Editor\n"), Ok(()));
    for left in ["ii tree-2.1_1 Lists\nuu nano-9_1 Editor\n", "ii tree-2.1_1 Lists\n"] {
        let says = "Not fully installed: nano. Install it again to finish it.";
        assert_eq!(ends(left), Err((RootErrorCode::IoError, says.to_string())));
    }
}

#[test]
fn setup_includes_only_unfinished_dependencies_once_before_the_packages_that_need_them() {
    let installed = Installed::read(&Listed {
        listed: "uu app-1_1 A\nuu lib-1_1 L\nuu zed-1_1 Z\nii ready-1_1 R\nuu other-1_1 O\n",
        provided: "lib-1_1: virtual-1_1\n",
        dependencies: "app-1_1: ready>=1_1\nready-1_1: virtual>=0\nlib-1_1: zed-1_1\napp-1_1: zed>=0\n",
        ..NOTHING_THERE
    })
    .unwrap();
    for asked in [&["app"][..], &["lib", "app"], &["app-1_1", "virtual", "zed"]] {
        let act = install_on(installed.clone(), asked);
        let commands = act.commands();
        assert_eq!(commands[1].1, ["--", "zed", "lib", "app"]);
        assert!(
            act.words()
                .rows
                .iter()
                .any(|row| row.value == "/usr/bin/xbps-reconfigure -- zed lib app")
        );
    }
}

#[test]
fn only_the_provider_xbps_selected_is_configured() {
    for listed in [
        "uu app-1_1 A\nuu new-1_1 N\nii old-1_1 O\n",
        "uu app-1_1 A\nuu new-1_1 N\nuu old-1_1 O\n",
        "uu app-1_1 A\nuu new-1_1 N\nhr old-1_1 O\n",
    ] {
        let installed = Installed::read(&Listed {
            listed,
            provided: "new-1_1: virtual-2_1\nold-1_1: virtual-1_1\n",
            dependencies: "app-1_1: virtual>=2_1\n",
            tree: "new-1_1\n",
            ..NOTHING_THERE
        })
        .unwrap();
        assert_eq!(installed.half_installed(&["app".into()]).unwrap(), ["new", "app"]);
    }
}

#[test]
fn an_unselected_providers_own_dependencies_are_left_alone() {
    for listed in [
        "uu app-1_1 A\nii new-1_1 N\nii old-1_1 O\nuu other-1_1 X\n",
        "uu app-1_1 A\nii new-1_1 N\nii old-1_1 O\nhr other-1_1 X\n",
    ] {
        let installed = Installed::read(&Listed {
            listed,
            provided: "new-1_1: virtual-2_1\nold-1_1: virtual-1_1\n",
            dependencies: "app-1_1: virtual>=2_1\nold-1_1: other>=0\n",
            tree: "new-1_1\n",
            ..NOTHING_THERE
        })
        .unwrap();
        assert_eq!(installed.half_installed(&["app".into()]).unwrap(), ["app"]);
    }
}

#[test]
fn an_install_is_unfinished_when_its_dependency_still_needs_setup() {
    let before = Listed {
        listed: "uu app-1_1 A\nuu lib-1_1 L\n",
        dependencies: "app-1_1: lib>=0\n",
        ..NOTHING_THERE
    };
    let act = install_on(Installed::read(&before).unwrap(), &["app"]);
    let after = Listed {
        listed: "ii app-1_1 A\nuu lib-1_1 L\n",
        ..before
    };
    let retry = install_on(Installed::read(&after).unwrap(), &["app"]);
    assert_eq!(retry.commands()[1].1, ["--", "lib"]);
    let commands = [("/bin/true".into(), vec![])];
    let (code, why) = run_install(&act, &commands, &after, &mut |_, _| {}).unwrap_err();
    assert_eq!(code, RootErrorCode::IoError);
    assert_eq!(why, "Not fully installed: lib. Install it again to finish it.");
}

#[test]
fn a_half_removed_package_stops_the_install_before_the_ask_and_names_what_to_remove() {
    let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
    backend.installed = Installed::read(&Listed {
        listed: "hr lib-1_1 L\nii mid-1_1 M\nuu app-1_1 A\n",
        dependencies: "app-1_1: mid>=0\nmid-1_1: lib>=0\n",
        ..NOTHING_THERE
    })
    .unwrap();
    for name in ["lib", "lib-1_1", "app"] {
        let act = RootAct::software_install(&[name.into()], None);
        let (code, why) = Resolver::for_one_request(&backend).resolve(&act).unwrap_err();
        assert_eq!(code, RootErrorCode::Conflict);
        assert_eq!(
            why,
            "lib was only partly removed. Remove it together with app, mid first, then try again."
        );
    }
}

#[test]
fn xbps_itself_finishes_a_half_installed_package_with_its_own_script() {
    if !has_xbps_and_is_root() {
        return;
    }
    let (root, repo) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (at, repo_path) = (root.path().to_str().unwrap(), repo.path().to_str().unwrap());
    goes_by(root.path(), repo_path);
    let packages: [(&str, &str, &[&str]); 3] = [
        ("half", "usr/bin/half", &["--provides", "thing-0_1", "-D", "libhalf>=0"]),
        ("libhalf", "usr/lib/libhalf", &[]),
        ("other", "usr/bin/other", &[]),
    ];
    let script = repo.path().join("half/INSTALL");
    std::fs::create_dir_all(script.parent().unwrap()).unwrap();
    std::fs::write(&script, "#!/bin/sh\n[ \"$1\" != post ] || echo \"$2\" >> ./set-up\n").unwrap();
    std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    std::fs::create_dir(repo.path().join("libhalf")).unwrap();
    std::fs::copy(&script, repo.path().join("libhalf/INSTALL")).unwrap();
    publish(repo.path(), &packages);
    runs("/usr/bin/xbps-install", &["-r", at, "-y", "-U", "half", "other"]);
    let set_up = || std::fs::read_to_string(root.path().join("set-up")).unwrap_or_default();
    assert_eq!(set_up(), "");
    let tools = SystemTools {
        root: root.path().into(),
    };
    let act = install_on(Installed::read(&tools).unwrap(), &["thing"]);
    let in_root = |(program, args): (String, Vec<String>)| {
        let root = ["-r", at].map(str::to_string).into_iter();
        (program, root.chain(args).collect())
    };
    let commands: Vec<_> = act.commands().into_iter().map(in_root).collect();
    run_install(&act, &commands, &tools, &mut |_, _| {}).unwrap();
    let listed = tools.query(&["-l"]).unwrap().unwrap();
    assert!(
        listed.contains("ii half-1.0_1") && listed.contains("uu other-1.0_1"),
        "{listed}"
    );
    assert!(listed.contains("ii libhalf-1.0_1"), "{listed}");
    assert_eq!(set_up(), "libhalf\nhalf\n");
}

#[test]
fn an_install_whose_packages_are_all_in_place_is_done_whatever_xbps_could_not_reach() {
    let install = StandInInstall::new();
    let done = |listed, words: &str, status| {
        install.says(words, status);
        let there = Listed {
            listed,
            provided: "gawk-5.4_1: awk-0_1\n",
            ..NOTHING_THERE
        };
        let (ran, out) = install.run(&["tree", "awk"], &there);
        assert!(
            out.contains("failed to fetch the index") && out.contains(words),
            "{out}"
        );
        ran.is_ok()
    };
    let unreached = "ERROR: failed to open repository: https://example.org: I/O error\n";
    let both = "ii tree-2.1_1 Lists\nii gawk-5.4_1 GNU awk\n";
    assert!(!done("", "", 0));
    assert!(done(both, unreached, 0));
    assert!(!done(both, unreached, 3));
    assert!(!done("ii gawk-5.4_1 GNU awk\n", unreached, 0));
    assert!(!done("uu tree-2.1_1 Lists\nii gawk-5.4_1 GNU awk\n", unreached, 0));
}

#[test]
fn xbps_itself_changes_nothing_that_is_there_for_an_install() {
    if !has_xbps_and_is_root() {
        return;
    }
    let (root, repo) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (at, repo_path) = (root.path().to_str().unwrap(), repo.path().to_str().unwrap());
    goes_by(root.path(), repo_path);
    publish(
        repo.path(),
        &[
            ("lib", "usr/lib/lib.so.1", &[]),
            ("old", "usr/bin/old", &["--conflicts", "newcomer>=0"]),
        ],
    );
    runs("/usr/bin/xbps-install", &["-r", at, "-y", "lib", "old"]);
    let new: [(&str, &str, &[&str]); 8] = [
        ("lib-2.0_1", "usr/lib/lib.so.2", &[]),
        (
            "clash",
            "usr/bin/clash",
            &["-D", "lib>=2.0_1", "--conflicts", "lib>=2.0_1"],
        ),
        ("modern", "usr/bin/modern", &["--conflicts", "lib<2.0_1"]),
        ("needy", "usr/bin/needy", &["-D", "lib>=2.0_1"]),
        ("newold", "usr/bin/newold", &["--replaces", "old>=0"]),
        ("foe", "usr/bin/foe", &["--conflicts", "old>=0"]),
        ("newcomer", "usr/bin/newcomer", &[]),
        ("tree", "usr/bin/tree", &["-D", "lib>=1.0_1"]),
    ];
    publish(repo.path(), &new);
    let tools = SystemTools {
        root: root.path().into(),
    };
    let there = || -> BTreeSet<String> {
        let listed = tools.query(&["-l"]).unwrap().unwrap();
        let ids = listed.lines().filter_map(|line| line.split_whitespace().nth(1));
        ids.map(str::to_string).collect()
    };
    let install = |package: &str| {
        let act = ResolvedAct::Software(SoftwareAct::install(vec![package.into()], true));
        let in_root = |(program, args): (String, Vec<String>)| {
            let root = ["-r", at].map(str::to_string).into_iter();
            (program, root.chain(args).collect())
        };
        let commands: Vec<_> = act.commands().into_iter().map(in_root).collect();
        run_install(&act, &commands, &tools, &mut |_, _| {})
    };
    let before = there();
    for package in ["needy", "lib"] {
        let refused = install(package).unwrap_err().1;
        assert!(
            refused.starts_with(UPDATE_THE_SYSTEM_FIRST) && refused.contains("lib-2.0_1"),
            "{refused}"
        );
    }
    let refused = install("newold").unwrap_err().1;
    assert!(refused.contains("take the place of old,"), "{refused}");
    for package in ["foe", "newcomer"] {
        let refused = install(package).unwrap_err().1;
        assert!(
            refused.starts_with("It conflicts with old, so it was stopped."),
            "{refused}"
        );
    }
    let refused = install("clash").unwrap_err().1;
    assert_eq!(
        refused.lines().next().unwrap(),
        "lib is already installed. The version this would bring conflicts with clash. Try again later."
    );
    let refused = install("modern").unwrap_err().1;
    let words = refused.lines().next().unwrap();
    assert!(
        words.starts_with(UPDATE_THE_SYSTEM_FIRST) && words.ends_with("remove lib first, then try again."),
        "{refused}"
    );
    assert_eq!(there(), before);
    install("tree").unwrap();
    assert_eq!(there(), &before | &BTreeSet::from(["tree-1.0_1".to_string()]));
    runs("/usr/bin/xbps-install", &["-r", at, "-yu"]);
    install("modern").unwrap();
    let updated = ["lib-2.0_1", "modern-1.0_1", "old-1.0_1", "tree-1.0_1"];
    assert_eq!(there(), updated.map(str::to_string).into());
}

#[test]
fn an_update_installs_everything_whether_or_not_xbps_itself_has_an_update() {
    for (version, xbps_said) in [
        ("1.0_1", "xbps-2.0_1: updated successfully."),
        ("2.0_1", "Package 'xbps' is up to date."),
    ] {
        let update = StandInUpdate::new(version, None);
        let (ran, out) = update.run();
        assert_eq!(ran.unwrap(), serde_json::json!({ "action": "update", "exit_code": 0 }));
        assert_eq!(out, format!("{xbps_said}\ntool-2.0_1: updated successfully.\n"));
        assert_eq!(update.installed(), ["2.0_1"; 3]);
        assert_eq!(update.read("asked"), "-Suy xbps\n-Suy");
    }
}

#[test]
fn an_update_stops_with_xbpss_words_when_its_own_update_fails() {
    for (state, said) in [
        ("unwritable", "ERROR: xbps-2.0_1: failed to unpack"),
        ("no-archive", "ERROR: xbps-2.0_1: No such file or directory"),
    ] {
        let update = StandInUpdate::new("1.0_1", Some(state));
        let (code, message) = update.run().0.unwrap_err();
        assert_eq!(code, RootErrorCode::IoError);
        assert!(message.ends_with(said), "{message}");
        assert_eq!(update.read("asked"), "-Suy xbps");
        assert_eq!(update.installed(), ["1.0_1"; 3]);
    }
}

#[test]
fn an_update_goes_on_when_no_repository_has_xbps_itself() {
    let update = StandInUpdate::new("1.0_1", Some("not-carried"));
    update.run().0.unwrap();
    assert_eq!(update.installed(), ["1.0_1", "2.0_1", "2.0_1"]);
}

#[test]
fn an_unreachable_repository_fails_an_update_only_after_the_others_updates_are_in() {
    for version in ["1.0_1", "2.0_1"] {
        let update = StandInUpdate::new(version, Some("mirror-down"));
        let (code, message) = update.run().0.unwrap_err();
        assert_eq!(code, RootErrorCode::IoError);
        assert!(
            message.ends_with("ERROR: [reposync] failed to fetch the index"),
            "{message}"
        );
        assert_eq!(update.installed(), ["2.0_1"; 3]);
    }
}

#[test]
fn an_update_changes_nothing_while_a_held_xbps_has_one_and_says_how_to_release_it() {
    let update = StandInUpdate::new("1.0_1", Some("held"));
    let (code, message) = update.run().0.unwrap_err();
    assert_eq!(code, RootErrorCode::IoError);
    assert!(message.contains("The 'xbps' package must be updated"), "{message}");
    assert!(message.contains("`sudo xbps-pkgdb -m unhold xbps`"), "{message}");
    assert_eq!(update.installed(), ["1.0_1"; 3]);

    let current = StandInUpdate::new("2.0_1", Some("held"));
    current.run().0.unwrap();
    assert_eq!(current.installed(), ["2.0_1"; 3]);
}

use super::super::acts::{CoreAct, PowerAct, ResolvedAct, ServiceAct, SnapshotAct, SoftwareAct};
use super::super::plan::ResolvedPlan;
use crowbar_ipc::root_helper::{ActRow, ActWords, AskAct};

fn words(title: &str, sentence: Option<&str>, rows: &[(&str, &str, bool)]) -> ActWords {
    ActWords {
        title: title.into(),
        sentence: sentence.map(str::to_string),
        rows: rows
            .iter()
            .map(|(label, value, machine)| ActRow {
                label: (*label).into(),
                value: (*value).into(),
                machine: *machine,
            })
            .collect(),
    }
}

fn service(verb: ServiceAct) -> ResolvedAct {
    ResolvedAct::Service {
        verb,
        name: "sshd".into(),
    }
}

#[test]
fn each_kind_of_act_is_asked_with_the_title_sentence_and_rows_of_its_kind() {
    let core = ResolvedAct::Core(CoreAct {
        name: "core.crowbar-lever.812.1765300000".into(),
        program: "crowbar-lever".into(),
        bytes: 1536,
        copy: "/home/crowbar/.cache/crowbaros/cores/core.crowbar-lever.812.1765300000".into(),
    });
    let cases = [
        (
            ResolvedAct::Command {
                program: "/usr/bin/make".into(),
                args: vec!["install".into(), "two words".into()],
                cwd: "/home/crowbar/src".into(),
            },
            words(
                "Run a command as root",
                None,
                &[
                    ("Command", "/usr/bin/make install 'two words'", true),
                    ("In", "/home/crowbar/src", true),
                ],
            ),
        ),
        (
            ResolvedAct::Software(SoftwareAct::install(vec!["tree".into(), "ripgrep".into()], true)),
            words(
                "Install software",
                None,
                &[
                    ("Packages", "tree ripgrep", true),
                    ("Command", "/usr/bin/xbps-install -S", true),
                    ("Then", "/usr/bin/xbps-install -y -- tree ripgrep", true),
                    ("Then", "/usr/bin/xbps-pkgdb -m manual -- tree ripgrep", true),
                ],
            ),
        ),
        (
            ResolvedAct::Software(SoftwareAct::Remove {
                packages: vec!["tree".into()],
            }),
            words(
                "Remove software",
                None,
                &[
                    ("Packages", "tree", true),
                    ("Command", "/usr/bin/xbps-remove -y -- tree", true),
                ],
            ),
        ),
        (
            ResolvedAct::Software(SoftwareAct::Update { xbps_on_hold: false }),
            words(
                "Update all software",
                None,
                &[
                    ("Command", "/usr/bin/xbps-install -Suy xbps", true),
                    ("Then", "/usr/bin/xbps-install -Suy", true),
                ],
            ),
        ),
        (
            ResolvedAct::Power(PowerAct::Restart),
            words(
                "Restart the machine",
                Some("The machine restarts now, and apps close without saving."),
                &[("Command", "/usr/bin/reboot", true)],
            ),
        ),
        (
            ResolvedAct::Power(PowerAct::Off),
            words(
                "Power off the machine",
                Some("The machine powers off now, and apps close without saving."),
                &[("Command", "/usr/bin/poweroff", true)],
            ),
        ),
        (
            ResolvedAct::Power(PowerAct::Sleep),
            words(
                "Put the machine to sleep",
                Some("The desktop locks and the machine sleeps."),
                &[("Command", "/usr/bin/zzz", true)],
            ),
        ),
        (
            ResolvedAct::Snapshots(SnapshotAct::Create { label: "before".into() }),
            words(
                "Create a snapshot",
                Some("A read-only snapshot of the system files. Your home is not in it."),
                &[("Label", "before", true)],
            ),
        ),
        (
            ResolvedAct::Snapshots(SnapshotAct::Restore { label: "before".into() }),
            words(
                "Restore a snapshot",
                Some("The system files return to this snapshot at the next boot. Your home stays as it is."),
                &[("Label", "before", true)],
            ),
        ),
        (
            service(ServiceAct::Start),
            words(
                "Start a service",
                Some("runit starts the service."),
                &[
                    ("Service", "sshd", true),
                    ("Command", "/usr/bin/sv start /var/service/sshd", true),
                ],
            ),
        ),
        (
            service(ServiceAct::Stop),
            words(
                "Stop a service",
                Some("The service stops until it is started again or the machine restarts."),
                &[
                    ("Service", "sshd", true),
                    ("Command", "/usr/bin/sv stop /var/service/sshd", true),
                ],
            ),
        ),
        (
            service(ServiceAct::Restart),
            words(
                "Restart a service",
                Some("The service stops and starts again."),
                &[
                    ("Service", "sshd", true),
                    ("Command", "/usr/bin/sv restart /var/service/sshd", true),
                ],
            ),
        ),
        (
            service(ServiceAct::Enable),
            words(
                "Turn on a service",
                Some("The service starts now and each time the machine starts."),
                &[
                    ("Service", "sshd", true),
                    ("Links", "/var/service/sshd -> /etc/sv/sshd", true),
                    ("Command", "/usr/bin/sv start /var/service/sshd", true),
                ],
            ),
        ),
        (
            service(ServiceAct::Disable),
            words(
                "Turn off a service",
                Some("The service stops now and no longer starts with the machine."),
                &[
                    ("Service", "sshd", true),
                    ("Removes", "/var/service/sshd", true),
                    ("Command", "/usr/bin/sv stop /var/service/sshd", true),
                ],
            ),
        ),
        (
            core,
            words(
                "Copy a core dump",
                Some(
                    "Programs running as you can read the copy, the Agent among them. A core holds what its program held: one of the shell, Fulcrum, the unlock helper, or the root helper may hold your password, and one of Lever, a harness, or the keyring's daemon values from the keyring.",
                ),
                &[
                    ("Core", "core.crowbar-lever.812.1765300000", true),
                    ("Program", "crowbar-lever", true),
                    ("Size", "1.5 KiB (1536 bytes)", false),
                    (
                        "Copy to",
                        "/home/crowbar/.cache/crowbaros/cores/core.crowbar-lever.812.1765300000",
                        true,
                    ),
                ],
            ),
        ),
    ];
    for (act, expected) in &cases {
        assert_eq!(
            ResolvedPlan::Single(act.clone()).ask_act(),
            AskAct::One(expected.clone()),
            "{act:?}"
        );
    }

    let AskAct::Batch(batch) = ResolvedPlan::Batch(cases.iter().map(|(act, _)| act.clone()).collect()).ask_act() else {
        panic!("a list is asked as a batch");
    };
    assert_eq!(batch.title, "15 acts as root");
    assert_eq!(
        batch.acts,
        cases.iter().map(|(_, words)| words.clone()).collect::<Vec<_>>()
    );
    assert_eq!(
        ResolvedPlan::Batch(vec![ResolvedAct::Power(PowerAct::Sleep)]).ask_act(),
        AskAct::batch(1, vec![cases[6].1.clone()])
    );
    let AskAct::Batch(one) = ResolvedPlan::Batch(vec![ResolvedAct::Power(PowerAct::Sleep)]).ask_act() else {
        panic!("a list of one is still a batch");
    };
    assert_eq!(one.title, "1 act as root");
}

#[test]
fn no_word_from_a_caller_reaches_a_title_or_a_label() {
    let forged = ResolvedAct::Command {
        program: "/usr/bin/true".into(),
        args: vec!["Install software".into(), "x\nCommand: /usr/bin/true".into()],
        cwd: "/".into(),
    };
    let words = forged.words();
    assert_eq!(words.title, "Run a command as root");
    assert_eq!(
        words.rows.iter().map(|row| row.label.as_str()).collect::<Vec<_>>(),
        ["Command", "In"]
    );
    assert_eq!(
        words.rows[0].value,
        "/usr/bin/true 'Install software' $'x\\nCommand: /usr/bin/true'"
    );
}

#[test]
fn a_word_that_would_hide_or_reorder_text_is_escaped_where_the_person_reads_it() {
    let tricky = ResolvedAct::Command {
        program: "/usr/bin/rm".into(),
        args: vec![
            "-rf".into(),
            "/home/crowbar/\u{202e}txt.exe".into(),
            "a\u{200b}b".into(),
        ],
        cwd: "/home/crowbar/two\u{a0}words".into(),
    };
    let plan = ResolvedPlan::Single(tricky);
    let words = match plan.ask_act() {
        AskAct::One(words) => words,
        AskAct::Batch(_) => panic!("one act is asked as one"),
    };
    assert_eq!(
        words.rows[0].value,
        "/usr/bin/rm -rf $'/home/crowbar/\\u{202E}txt.exe' $'a\\u{200B}b'"
    );
    assert_eq!(words.rows[1].value, "$'/home/crowbar/two\\u{00A0}words'");
    let text = plan.ask_act().text();
    assert!(
        text.chars().all(|c| c == '\n' || c.is_ascii_graphic() || c == ' '),
        "the terminal prints {text:?} as it is, so it holds nothing to hide or reorder"
    );
}

#[test]
fn a_word_of_other_scripts_is_quoted_as_it_is() {
    let act = ResolvedAct::Command {
        program: "/usr/bin/touch".into(),
        args: vec!["naïve パッケージ".into()],
        cwd: "/".into(),
    };
    assert_eq!(act.words().rows[0].value, "/usr/bin/touch 'naïve パッケージ'");
}

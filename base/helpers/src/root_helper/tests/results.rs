use super::super::acts::{PowerAct, ResolvedAct, ServiceVerb, SnapshotAct, SoftwareAct};
use super::super::exec::ran_result;
use serde_json::Value;

fn written(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}

#[test]
fn a_snapshot_change_answers_with_what_it_did_and_the_label() {
    for (act, written) in [
        (
            SnapshotAct::Create {
                label: "before-update".into(),
            },
            r#"{"action":"create","label":"before-update"}"#,
        ),
        (
            SnapshotAct::Restore {
                label: "before-update".into(),
            },
            r#"{"action":"restore","label":"before-update"}"#,
        ),
    ] {
        assert_eq!(serde_json::to_string(&act.result()).unwrap(), written);
    }
}

#[test]
fn a_service_act_answers_with_its_word_the_service_and_svs_exit_code() {
    for (verb, text) in [
        (
            ServiceVerb::Start,
            r#"{"action":"start","service":"sshd","exit_code":0}"#,
        ),
        (ServiceVerb::Stop, r#"{"action":"stop","service":"sshd","exit_code":0}"#),
        (
            ServiceVerb::Restart,
            r#"{"action":"restart","service":"sshd","exit_code":0}"#,
        ),
    ] {
        let act = ResolvedAct::Service {
            verb,
            name: "sshd".into(),
        };
        assert_eq!(ran_result(&act).unwrap(), written(text));
    }
}

#[test]
fn a_power_act_answers_with_its_word_and_its_commands_exit_code() {
    for (act, text) in [
        (PowerAct::Restart, r#"{"action":"restart","exit_code":0}"#),
        (PowerAct::Off, r#"{"action":"off","exit_code":0}"#),
        (PowerAct::Sleep, r#"{"action":"sleep","exit_code":0}"#),
    ] {
        assert_eq!(ran_result(&ResolvedAct::Power(act)).unwrap(), written(text));
    }
}

#[test]
fn a_package_transaction_answers_with_its_word_its_packages_and_xbps_exit_code() {
    for (act, text) in [
        (
            SoftwareAct::Install {
                packages: vec!["ripgrep".into()],
                sync: true,
            },
            r#"{"action":"install","packages":["ripgrep"],"exit_code":0}"#,
        ),
        (
            SoftwareAct::Remove {
                packages: vec!["tree".into(), "jq".into()],
            },
            r#"{"action":"remove","packages":["tree","jq"],"exit_code":0}"#,
        ),
        (SoftwareAct::Update, r#"{"action":"update","exit_code":0}"#),
    ] {
        assert_eq!(ran_result(&ResolvedAct::Software(act)).unwrap(), written(text));
    }
}

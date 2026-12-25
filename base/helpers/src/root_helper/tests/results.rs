use super::super::acts::{PowerAct, ResolvedAct, ServiceAct, SnapshotAct, SoftwareAct};
use super::super::exec::{ran_result, with_boot_check};
use crowbar_ipc::root_helper::RootErrorCode;
use serde_json::{Value, json};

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
            ServiceAct::Start,
            r#"{"action":"start","service":"sshd","exit_code":0}"#,
        ),
        (ServiceAct::Stop, r#"{"action":"stop","service":"sshd","exit_code":0}"#),
        (
            ServiceAct::Restart,
            r#"{"action":"restart","service":"sshd","exit_code":0}"#,
        ),
        (
            ServiceAct::Enable,
            r#"{"action":"enable","service":"sshd","exit_code":0}"#,
        ),
        (
            ServiceAct::Disable,
            r#"{"action":"disable","service":"sshd","exit_code":0}"#,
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
            SoftwareAct::install(vec!["ripgrep".into()], true),
            r#"{"action":"install","packages":["ripgrep"],"exit_code":0}"#,
        ),
        (
            SoftwareAct::Remove {
                packages: vec!["tree".into(), "jq".into()],
            },
            r#"{"action":"remove","packages":["tree","jq"],"exit_code":0}"#,
        ),
        (
            SoftwareAct::Update { xbps_on_hold: false },
            r#"{"action":"update","exit_code":0}"#,
        ),
    ] {
        assert_eq!(ran_result(&ResolvedAct::Software(act)).unwrap(), written(text));
    }
}

#[test]
fn a_software_act_fails_when_the_next_boot_lacks_something_and_keeps_its_own_error_first() {
    let ok = || Ok(json!({ "exit_code": 0 }));
    let lacks = || Err("Kernel 6.18.9_1, the one the machine boots, lacks its initramfs.".to_string());
    assert_eq!(with_boot_check(ok(), Ok(())), ok());
    assert_eq!(
        with_boot_check(ok(), lacks()),
        Err((
            RootErrorCode::CorruptState,
            "The software act finished. Kernel 6.18.9_1, the one the machine boots, lacks its initramfs.".to_string()
        ))
    );
    let failed = || Err((RootErrorCode::IoError, "xbps-install exited with 1".to_string()));
    assert_eq!(with_boot_check(failed(), Ok(())), failed());
    assert_eq!(
        with_boot_check(failed(), lacks()),
        Err((
            RootErrorCode::IoError,
            "xbps-install exited with 1. Kernel 6.18.9_1, the one the machine boots, lacks its initramfs.".to_string()
        ))
    );
}

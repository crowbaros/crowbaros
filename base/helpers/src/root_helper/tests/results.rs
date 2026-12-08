use super::super::acts::SnapshotAct;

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

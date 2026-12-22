// SPDX-License-Identifier: MIT

use super::*;
use crowbar_actions::appearance::profiles::{self, ProfileCompareArgs};
use serde_json::json;

#[test]
fn keyboard_names_and_json_actions_share_the_reviewed_desktop_and_its_undo() {
    let home = TempHome::new("profile-commands");
    let output = |cmd: &[&str], input: Option<&str>| {
        let mut args = cmd.to_vec();
        args.push("--json");
        let result = home.run(&args, input);
        assert!(result.status.success(), "{result:?}");
        serde_json::from_slice::<Value>(&result.stdout).unwrap()
    };
    let first = output(&["profile", "save", "Reading room", "--expected-revision", "0"], None);
    assert_eq!(first["theme_id"], "nullkeel-dark");
    output(
        &["appearance", "set", "--theme", "light", "--app", "editor=always-dark"],
        None,
    );
    let second = output(
        &["profile", "save", "--input", "-"],
        Some(r#"{"name":"Writing","expected_revision":1}"#),
    );
    let library = output(&["profile", "list"], None);
    assert_eq!(library["profiles"], json!([first, second]));
    let review = output(&["profile", "compare", "Writing", "Reading room"], None);
    let typed = profiles::compare(
        &home.appearance_paths(),
        &ProfileCompareArgs {
            from: Some("Writing".into()),
            to: "Reading room".into(),
        },
    )
    .unwrap();
    assert_eq!(review, json!(typed));
    let current = output(&["profile", "compare", "Reading room"], None);
    assert_eq!(current["to"], review["to"]);
    assert_eq!(current["from"]["summary"]["name"], "Current desktop");
    let human = home.run(&["profile", "compare", "Writing", "Reading room"], None);
    let text = String::from_utf8(human.stdout).unwrap();
    assert!(text.contains("Writing · Nullkeel Light · Crowbar"), "{text}");
    assert!(text.contains("Reading room · Nullkeel Dark · Crowbar"), "{text}");
    for field in ["Writing", "Reading room", "Theme", "Variant", "Review code"] {
        assert!(text.contains(field), "{text}");
    }
    assert_eq!(output(&["appearance", "get"], None)["revision"], 1);
    let saved = output(
        &[
            "profile",
            "apply",
            "Reading room",
            "--review",
            typed.to.review.as_deref().unwrap(),
        ],
        None,
    );
    assert_eq!(saved["theme_id"], "nullkeel-dark");
    assert_eq!(saved["apps"]["editor"]["choice"], "always-dark");
    assert_eq!(saved["revision"], 2);
    assert_eq!(output(&["theme", "undo", "2"], None)["status"], "applied");
    let desktop = output(&["appearance", "get"], None);
    assert_eq!(desktop["theme_id"], "nullkeel-light");
    assert_eq!(desktop["apps"]["editor"]["choice"], "always-dark");
    assert_eq!(desktop["revision"], 3);
}

#[test]
fn profile_commands_reject_ambiguous_invocations() {
    let home = TempHome::new("bad-profile-flags");
    for args in [
        &["list", "extra"][..],
        &["save"],
        &["compare"],
        &["compare", "a", "b", "c"],
        &["save", "one", "--expected-revision", "-1"],
        &["save", "one", "--review", "123"],
        &["apply", "--path"],
        &["apply", "one", "--expected-revision", "1"],
    ] {
        let out = home.run(&[&["profile"][..], args].concat(), None);
        assert_eq!(
            out.status.code(),
            Some(i32::from(ErrorKind::InvalidInput.exit_code())),
            "{out:?}"
        );
    }
}

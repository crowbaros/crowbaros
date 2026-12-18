// SPDX-License-Identifier: MIT

use super::*;
use serde_json::json;

#[test]
fn named_app_choices_have_the_same_contract_through_flags_and_json() {
    let home = TempHome::new("app-flags");
    let set = home.run(
        &[
            "appearance",
            "set",
            "--theme",
            "light",
            "--app",
            "editor=always-dark",
            "--app=foot=installed:nord",
            "--app",
            "ghostty=leave-unchanged",
            "--json",
        ],
        None,
    );
    assert!(set.status.success(), "{set:?}");
    let output: Value = serde_json::from_slice(&set.stdout).unwrap();
    let apps = &output["apps"];
    assert_eq!(output["theme_id"], "nullkeel-light");
    assert_eq!(
        apps["editor"],
        json!({"choice":"always-dark", "theme_id":"nullkeel-dark", "support":"live",
        "available":true, "dark_available":true, "light_available":true})
    );
    assert_eq!(apps["foot"]["choice"], "installed:nord");
    assert_eq!(apps["foot"]["theme_id"], "nord");
    assert_eq!(apps["ghostty"]["choice"], "leave-unchanged");
    assert_eq!(output["applications"]["ghostty"], "opted-out");
    assert!(!home.xdg_config.join("crowbaros/ghostty.conf").exists());
    let human = home.run(&["appearance", "get"], None);
    let text = String::from_utf8(human.stdout).unwrap();
    for hint in [
        "Editor: Always dark",
        "Open a new Foot window",
        "Ghostty: Leave unchanged",
    ] {
        assert!(text.contains(hint), "{text}");
    }
    let result = home.run(
        &["appearance", "set", "--input", "-", "--json"],
        Some(r#"{"apps":{"editor":"follow-desktop"}}"#),
    );
    assert!(result.status.success(), "{result:?}");
    let after: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(after["apps"]["editor"]["theme_id"], "nullkeel-light");
    assert_eq!(after["apps"]["foot"], apps["foot"]);
    assert_eq!(after["apps"]["ghostty"], apps["ghostty"]);
}

#[test]
fn bad_app_requests_never_publish_other_edits() {
    let home = TempHome::new("app-invalid");
    for args in [
        vec!["editor=leave-unchanged"],
        vec!["shell=always-dark"],
        vec!["foot=specific"],
        vec!["ghostty=installed:../hidden"],
        vec!["editor=personal:absent"],
        vec!["editor=follow-desktop", "--app", "editor=always-light"],
        vec!["foot"],
    ] {
        let mut command = vec!["appearance", "set", "--json", "--theme", "light", "--app"];
        command.extend(args);
        let result = home.run(&command, None);
        assert_eq!(
            result.status.code(),
            Some(i32::from(ErrorKind::InvalidInput.exit_code())),
            "{result:?}"
        );
        assert!(result.stdout.is_empty());
        assert!(
            home.appearance_paths()
                .theme_store()
                .saved_appearance()
                .unwrap()
                .is_none()
        );
    }
}

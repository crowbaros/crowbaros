// SPDX-License-Identifier: MIT

use super::TempHome;
use crowbar_actions::ErrorKind;
use crowbar_actions::time_format::{self, TimeFormat, TimeFormatPaths};
use serde_json::{Value, json};

#[test]
fn time_format_reads_and_saves_the_choice_from_words_and_from_json() {
    let home = TempHome::new("time-format");
    let paths = TimeFormatPaths::in_dir(home.root.join(".config/crowbaros"));
    let run = |flags: &[&str], input: Option<&str>| {
        let output = home.run(flags, input);
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    let get = || serde_json::from_str::<Value>(&run(&["time-format", "get", "--json"], None)).unwrap();
    assert_eq!(get(), json!({"format":"12-hour"}));
    assert!(!home.root.join(".config").exists());
    assert_eq!(
        run(&["time-format", "set", "24-hour"], None).trim(),
        "Times show in 24-hour."
    );
    assert_eq!(get(), json!({"format":"24-hour"}));
    run(
        &["time-format", "set", "--json", "--input", "-"],
        Some(r#"{"format":"12-hour"}"#),
    );
    assert_eq!(time_format::get(&paths).unwrap().format, TimeFormat::TwelveHour);
    assert!(!home.xdg_config.exists());
}

#[test]
fn time_format_refuses_anything_else_without_creating_settings() {
    let home = TempHome::new("bad-time-format");
    for flags in [
        &["time-format", "get", "12-hour"][..],
        &["time-format", "set"],
        &["time-format", "set", "12"],
        &["time-format", "set", "12-hour", "24-hour"],
        &["time-format", "set", "--input", r#"{"format":"12-hour","zone":"UTC"}"#],
        &["time-format", "get", "--input", "null"],
    ] {
        let output = home.run(flags, None);
        assert_eq!(
            output.status.code(),
            Some(i32::from(ErrorKind::InvalidInput.exit_code())),
            "{flags:?}"
        );
    }
    assert!(!home.xdg_config.exists() && !home.root.join(".config").exists());
}

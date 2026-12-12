// SPDX-License-Identifier: MIT
use std::process::Command;

#[test]
fn an_invalid_review_request_reports_usage_without_opening_the_store() {
    let output = Command::new(env!("CARGO_BIN_EXE_crowbaros-theme-studio"))
        .args(["--review-themes", "extra"])
        .env_clear()
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(
        String::from_utf8(output.stderr)
            .unwrap()
            .contains("Usage: --review-themes")
    );
}

#[test]
fn the_library_recognizes_the_same_review_command() {
    let store = crowbar_theme::ThemeStore::new("/nonexistent/config".into(), "/nonexistent/themes".into());
    let report = crowbaros_theme_studio::command(&["--review-themes".into()], &store).unwrap();
    assert_eq!(report, crowbaros_theme_studio::review_report());
    assert!(crowbaros_theme_studio::command(&["--review-themes".into(), "extra".into()], &store).is_err());
}

#[test]
fn review_reports_the_same_contrast_gaps_without_a_home_or_a_desktop() {
    let output = Command::new(env!("CARGO_BIN_EXE_crowbaros-theme-studio"))
        .arg("--review-themes")
        .env_remove("HOME")
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("DISPLAY")
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        include_str!("fixtures/review.txt")
    );
}

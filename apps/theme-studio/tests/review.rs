// SPDX-License-Identifier: MIT
use std::process::Command;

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

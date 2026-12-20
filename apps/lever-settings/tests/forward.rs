// SPDX-License-Identifier: MIT

#[test]
fn a_failed_navigation_cannot_make_the_second_start_open_a_window() -> Result<(), Box<dyn std::error::Error>> {
    let home = tempfile::tempdir()?;
    crowbar_ui::settings_navigation::test_support::assert_failed_forwarding(
        env!("CARGO_BIN_EXE_crowbaros-lever-settings"),
        home.path(),
        crowbar_protocol::settings::SettingsApp::LeverSettings,
        "projects",
        crowbar_actions::windows::ENV_ACTIONS_SOCKET,
    )
}

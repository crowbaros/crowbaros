// SPDX-License-Identifier: MIT

#[test]
fn the_second_start_requests_focus_only_after_the_window_accepts_navigation() -> Result<(), Box<dyn std::error::Error>>
{
    let home = tempfile::tempdir()?;
    crowbar_ui::settings_navigation::test_support::assert_forwarding(
        env!("CARGO_BIN_EXE_crowbaros-lever-settings"),
        home.path(),
        crowbar_protocol::settings::SettingsApp::LeverSettings,
        "projects",
        crowbar_actions::windows::ENV_ACTIONS_SOCKET,
    )
}

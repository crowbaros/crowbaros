// SPDX-License-Identifier: MIT

use super::TempHome;
use crowbar_actions::zone_suggestions::{self, ZoneSuggestionsPaths};

#[test]
fn off_at_a_terminal_with_its_own_config_folder_is_off_for_the_service() {
    let home = TempHome::new("zone-suggestions");
    let service = ZoneSuggestionsPaths::in_dir(home.root.join(".config/crowbaros"));
    assert!(zone_suggestions::get(&service).unwrap().enabled);
    let output = home.run(&["zone-suggestions", "set", "off"], None);
    assert!(output.status.success(), "{output:?}");
    assert!(!zone_suggestions::get(&service).unwrap().enabled);
    assert!(!home.xdg_config.exists());
}

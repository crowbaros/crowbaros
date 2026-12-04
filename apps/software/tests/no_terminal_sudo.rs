// SPDX-License-Identifier: MIT
//! Ensures Packages (`apps/software`) carries out installs, removals, and
//! updates through `crowbar-actions` and Base's root helper behind Fulcrum's
//! ask, never by spawning a terminal or calling `sudo` (ADR 0054, #565).

use std::fs;
use std::path::Path;

#[test]
fn software_sources_never_spawn_foot_or_call_sudo() {
    let src_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    for entry in fs::read_dir(&src_dir).expect("read apps/software/src") {
        let path = entry.unwrap().path();
        if path.extension().and_then(|s| s.to_str()) != Some("rs") {
            continue;
        }
        let content = fs::read_to_string(&path).unwrap();
        for forbidden in ["/usr/bin/sudo", "/usr/bin/foot", "\"sudo\"", "--transaction"] {
            assert!(
                !content.contains(forbidden),
                "{} must not contain {forbidden:?}",
                path.display()
            );
        }
    }
}

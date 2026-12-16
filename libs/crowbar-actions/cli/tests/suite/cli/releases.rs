// SPDX-License-Identifier: MIT

use super::*;
use serde_json::json;

fn success(home: &TempHome, args: &[&str]) -> Value {
    let out = home.run(args, None);
    assert!(out.status.success(), "{out:?}");
    serde_json::from_slice(&out.stdout).unwrap()
}

fn harbor() -> Value {
    serde_json::from_str(include_str!(
        "../../../../../crowbar-theme/tests/fixtures/theme-v2/valid/harbor/theme.json"
    ))
    .unwrap()
}

fn bundle(home: &TempHome, name: &str, manifest: &Value) -> PathBuf {
    let root = home.root.join(name);
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("theme.json"), serde_json::to_vec(manifest).unwrap()).unwrap();
    root
}

#[test]
fn a_folder_installs_all_variants_together_without_switching_the_desktop() {
    let home = TempHome::new("install-family");
    let before = success(&home, &["appearance", "get", "--json"]);
    let mut family = harbor();
    family["variants"]["day"] = family["variants"]["dark"].clone();
    family["variants"]["day"]["appearance"] = json!("light");
    let folder = bundle(&home, "author", &family);
    let path = folder.to_str().unwrap();
    let report = success(&home, &["theme", "install", path, "--json"]);
    assert_eq!(report["id"], "harbor");
    assert_eq!(report["version"], "1.0.0");
    assert_eq!(report["variants"], json!({"dark":"harbor","day":"harbor-day"}));
    assert_eq!(report["installed"], true);
    assert_eq!(report["sha256"].as_str().unwrap().len(), 64);
    fs::remove_dir_all(folder).unwrap();
    let after = success(&home, &["theme", "list", "--json"]);
    assert_eq!(after["active"], before);
    for (id, tone) in [("harbor", "dark"), ("harbor-day", "light")] {
        let entry = after["themes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["id"] == id)
            .unwrap();
        assert_eq!(entry["personal_theme"], false);
        assert_eq!(entry["theme"], tone);
    }
    let applied = success(&home, &["theme", "apply", "harbor-day", "--json"]);
    assert_eq!(applied["theme_id"], "harbor-day");
}

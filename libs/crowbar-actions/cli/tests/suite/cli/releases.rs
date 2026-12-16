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

fn picture(home: &TempHome) -> Vec<u8> {
    let store = home.appearance_paths().theme_store();
    let theme = store.get_theme("nullkeel-black").unwrap();
    fs::read(store.resolve_background_path(&theme, Some("black.png")).unwrap()).unwrap()
}

fn refuse(home: &TempHome, args: &[&str], kind: &str) -> String {
    let out = home.run(args, None);
    assert!(!out.status.success(), "{args:?}");
    let reply: Value = serde_json::from_slice(&out.stderr).unwrap();
    assert_eq!(reply["error"]["kind"], kind, "{reply}");
    reply["error"]["message"].as_str().unwrap().to_owned()
}

#[test]
fn review_binds_permissions_variant_files_and_artwork_then_apply_uses_the_authors_default() {
    let home = TempHome::new("install-pictures");
    let mut family = harbor();
    let mut night = family["variants"]["dark"].take();
    night["wallpapers"] = json!(["bay", "tide"]);
    night["default_wallpaper"] = json!("tide");
    family["variants"]["dark"] = json!({"file":"night.json"});
    family["wallpapers"] = json!({"bay":{"file":"bay.png"},"tide":{"file":"waves.png"}});
    family["previews"] = json!({"scene":{"file":"bay.png"}});
    let root = bundle(&home, "art", &family);
    let path = root.to_str().unwrap();
    for dir in ["variants", "wallpapers", "previews", "notices"] {
        fs::create_dir(root.join(dir)).unwrap();
    }
    fs::write(root.join("variants/night.json"), serde_json::to_vec(&night).unwrap()).unwrap();
    for file in ["wallpapers/bay.png", "wallpapers/waves.png", "previews/bay.png"] {
        fs::write(root.join(file), picture(&home)).unwrap();
    }
    let credit = root.join("notices/Artwork.txt");
    fs::write(&credit, "Art by the author").unwrap();
    let review = success(&home, &["theme", "install", path, "--review", "--json"]);
    assert_eq!(review["installed"], false);
    assert!(!home.xdg_config.exists());
    let digest = review["sha256"].as_str().unwrap();
    fs::write(&credit, "Other terms").unwrap();
    let command = ["theme", "install", path, "--sha256", digest, "--json"];
    assert!(refuse(&home, &command, "conflict").contains("SHA-256"));
    fs::write(&credit, "Art by the author").unwrap();
    let installed = success(&home, &command);
    assert_eq!(installed["sha256"], digest);
    fs::remove_dir_all(root).unwrap();
    let store = home.appearance_paths().theme_store();
    let theme = store.get_theme("harbor").unwrap();
    assert_eq!(theme.backgrounds, ["waves.png", "bay.png"]);
    let active = success(&home, &["theme", "apply", "harbor", "--json"]);
    assert_eq!(active["selected_background"], "waves.png");
    assert_eq!(active["revision"], 1);
    let next = success(&home, &["wallpaper", "next", "--json"]);
    assert_eq!(next["selected_background"], "bay.png");
}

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

#[test]
fn collisions_include_secondary_ids_and_an_alias_preserves_the_authors_files() {
    let home = TempHome::new("release-collision");
    let mut family = harbor();
    family["variants"]["day"] = family["variants"]["dark"].clone();
    let root = bundle(&home, "author", &family);
    let path = root.to_str().unwrap();
    let store = home.appearance_paths().theme_store();
    let personal = store.user_themes_dir().join("harbor-day");
    fs::create_dir_all(&personal).unwrap();
    fs::write(personal.join("name"), "unrelated").unwrap();
    let command = ["theme", "install", path, "--json"];
    let message = refuse(&home, &command, "conflict");
    assert!(message.contains("harbor-day") && message.contains("--as"));
    assert!(store.get_theme("harbor").is_none());
    let taken = ["theme", "install", path, "--as", "nord", "--json"];
    refuse(&home, &taken, "conflict");
    let command = ["theme", "install", path, "--as", "harbor-study", "--json"];
    let installed = success(&home, &command);
    assert_eq!(installed["id"], "harbor-study");
    assert_eq!(installed["variants"]["day"], "harbor-study-day");
    assert_eq!(fs::read_to_string(personal.join("name")).unwrap(), "unrelated");
    assert_eq!(
        fs::read(root.join("theme.json")).unwrap(),
        serde_json::to_vec(&family).unwrap()
    );
    let before = success(&home, &["theme", "list", "--json"]);
    refuse(&home, &command, "conflict");
    assert_eq!(success(&home, &["theme", "list", "--json"]), before);
}

#[test]
fn invalid_files_and_malformed_pins_cannot_change_an_installed_or_active_design() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let home = TempHome::new("install-refused");
    success(&home, &["theme", "apply", "nord", "--json"]);
    let root = bundle(&home, "source", &harbor());
    let path = root.to_str().unwrap();
    let before = success(&home, &["theme", "list", "--json"]);
    let check = || {
        let message = refuse(&home, &["theme", "install", path, "--json"], "invalid-input");
        assert!(!message.contains(path));
        assert_eq!(success(&home, &["theme", "list", "--json"]), before);
    };
    let manifest = root.join("theme.json");
    let original = fs::read(&manifest).unwrap();
    for (name, data) in [
        ("install.sh", "echo no"),
        ("MIT.txt", "#!/bin/sh"),
        ("README.md", "a\0b"),
    ] {
        fs::write(root.join(name), data).unwrap();
        check();
        fs::remove_file(root.join(name)).unwrap();
    }
    fs::set_permissions(&manifest, fs::Permissions::from_mode(0o700)).unwrap();
    check();
    fs::set_permissions(&manifest, fs::Permissions::from_mode(0o600)).unwrap();
    let alias = home.root.join("file");
    fs::hard_link(&manifest, &alias).unwrap();
    check();
    fs::remove_file(&alias).unwrap();
    fs::rename(&manifest, &alias).unwrap();
    symlink(&alias, &manifest).unwrap();
    check();
    fs::remove_file(&manifest).unwrap();
    fs::write(&manifest, original).unwrap();
    let art = root.join("wallpapers");
    fs::create_dir(&art).unwrap();
    fs::write(art.join("undeclared.png"), picture(&home)).unwrap();
    check();
    fs::remove_file(art.join("undeclared.png")).unwrap();
    fs::create_dir(art.join("nested")).unwrap();
    check();
    fs::remove_dir_all(art).unwrap();
    for bad in ["", "not-a-digest", &"0".repeat(63), &"A".repeat(64)] {
        let args = json!({"source":path,"sha256":bad}).to_string();
        refuse(
            &home,
            &["theme", "install", "--input", &args, "--json"],
            "invalid-input",
        );
    }
    assert_eq!(success(&home, &["theme", "list", "--json"]), before);
}

fn tar(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut builder = tar::Builder::new(Vec::new());
    for (name, bytes) in entries {
        let mut header = tar::Header::new_ustar();
        header.set_size(bytes.len() as u64);
        header.set_mode(0o644);
        builder.append_data(&mut header, name, *bytes).unwrap();
    }
    builder.into_inner().unwrap()
}

fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    gzip.write_all(bytes).unwrap();
    gzip.finish().unwrap()
}

#[test]
fn local_archives_pin_the_original_bytes_and_preserve_legacy_background_order() {
    use sha2::{Digest, Sha256};
    let home = TempHome::new("legacy-tar");
    let legacy = json!({"id":"jetty","name":"Jetty","appearance":"warm-paper",
        "colors":harbor()["variants"]["dark"]["colors"], "backgrounds":["z.png","a.png"]});
    let manifest = serde_json::to_vec(&legacy).unwrap();
    let png = picture(&home);
    let data = tar(&[
        ("theme.json", &manifest),
        ("backgrounds/a.png", &png),
        ("backgrounds/z.png", &png),
    ]);
    let store = home.appearance_paths().theme_store();
    for (file, id, bytes) in [
        ("folder.tar", "jetty", data.clone()),
        ("folder.tar.gz", "jetty-copy", gzip(&data)),
    ] {
        let path = home.root.join(file);
        fs::write(&path, &bytes).unwrap();
        let path = path.to_str().unwrap();
        let digest = format!("{:x}", Sha256::digest(&bytes));
        let args = ["theme", "install", path, "--as", id, "--sha256", &digest, "--json"];
        let report = success(&home, &args);
        assert_eq!(report["sha256"], digest);
        assert_eq!(report["variants"], json!({"warm-paper":id}));
        assert!(report["version"].is_null());
        let theme = store.get_theme(id).unwrap();
        assert_eq!(theme.backgrounds, ["z.png", "a.png"]);
        assert_eq!(
            fs::read(store.resolve_background_path(&theme, None).unwrap()).unwrap(),
            png
        );
        assert!(!store.active_path().exists());
    }
}

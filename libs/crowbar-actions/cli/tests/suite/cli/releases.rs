// SPDX-License-Identifier: MIT

mod downloads;
mod updates;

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
        assert_eq!(entry["origin"], "installed");
        assert_eq!(entry["appearance"], tone);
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

#[test]
fn an_omarchy_folder_is_refused_with_the_import_that_accepts_it() {
    let home = TempHome::new("install-omarchy");
    let root = home.root.join("bay");
    fs::create_dir_all(root.join("backgrounds")).unwrap();
    fs::write(
        root.join("colors.toml"),
        include_str!("../../../../src/appearance/library/tests/omarchy/colors.toml"),
    )
    .unwrap();
    fs::write(root.join("hyprland.conf"), "general {}").unwrap();
    let path = root.to_str().unwrap();
    let before = success(&home, &["theme", "list", "--json"]);
    let install = ["theme", "install", path, "--json"];
    let message = refuse(&home, &install, "invalid-input");
    for part in ["theme create NAME --import omarchy", "theme_create", "import.path"] {
        assert!(message.contains(part), "{message}");
    }
    assert!(!message.contains(path));
    assert_eq!(success(&home, &["theme", "list", "--json"]), before);

    let theme = success(
        &home,
        &["theme", "create", "Bay", "--import", "omarchy", path, "--json"],
    );
    assert_eq!(theme["id"], "bay");
    let after = success(&home, &["theme", "list", "--json"]);
    assert_eq!(after["active"], before["active"]);
    assert_eq!(
        after["themes"].as_array().unwrap().len(),
        before["themes"].as_array().unwrap().len() + 1
    );

    fs::write(root.join("theme.json"), serde_json::to_vec(&harbor()).unwrap()).unwrap();
    let message = refuse(&home, &install, "invalid-input");
    assert!(message.contains("only theme data") && !message.contains("omarchy"));

    fs::remove_file(root.join("theme.json")).unwrap();
    let palette = home.root.join("palette.toml");
    fs::rename(root.join("colors.toml"), &palette).unwrap();
    std::os::unix::fs::symlink(&palette, root.join("colors.toml")).unwrap();
    let message = refuse(&home, &install, "invalid-input");
    assert!(message.contains("only theme data") && !message.contains("omarchy"));
}

#[test]
fn a_directory_suffix_requires_a_folder_on_both_install_surfaces() {
    let home = TempHome::new("theme-directory-suffix");
    let dir = bundle(&home, "harbor", &harbor());
    let manifest = dir.join("theme.json");
    for suffix in ["/", "/."] {
        let folder = format!("{}{suffix}", dir.display());
        let file = format!("{}{suffix}", manifest.display());
        assert_eq!(
            success(&home, &["theme", "install", &folder, "--review", "--json"])["id"],
            "harbor"
        );
        refuse(&home, &["theme", "install", &file, "--json"], "invalid-input");
        let input = json!({"source": file}).to_string();
        refuse(
            &home,
            &["theme", "install", "--input", &input, "--json"],
            "invalid-input",
        );
        assert!(!home.xdg_config.exists());
    }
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
        fs::write(path, b"truncated").unwrap();
        assert!(refuse(&home, &args, "conflict").contains("SHA-256"));
        assert!(store.get_theme(id).is_none());
        fs::write(path, &bytes).unwrap();
        let report = success(&home, &args);
        assert_eq!(report["sha256"], digest);
        assert_eq!(report["variants"], json!({"light":id}));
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

fn altered(data: &[u8], edit: impl FnOnce(&mut tar::Header)) -> Vec<u8> {
    let mut copy = data.to_owned();
    let mut header = tar::Header::from_byte_slice(&copy[..512]).clone();
    edit(&mut header);
    header.set_cksum();
    copy[..512].copy_from_slice(header.as_bytes());
    copy
}

#[test]
fn malformed_archives_paths_links_and_active_content_never_publish_or_replace_files() {
    let home = TempHome::new("refuse-archive");
    let path = home.root.join("theme.tar.gz");
    let witness = home.root.join("witness");
    fs::write(&witness, "unchanged").unwrap();
    success(&home, &["theme", "apply", "nord", "--json"]);
    let before = success(&home, &["theme", "list", "--json"]);
    let manifest = serde_json::to_vec(&harbor()).unwrap();
    let valid = tar(&[("theme.json", &manifest)]);
    let reject = |bytes: &[u8]| {
        fs::write(&path, bytes).unwrap();
        let args = ["theme", "install", path.to_str().unwrap(), "--json"];
        refuse(&home, &args, "invalid-input");
        assert_eq!(fs::read_to_string(&witness).unwrap(), "unchanged");
        assert_eq!(success(&home, &["theme", "list", "--json"]), before);
    };
    for name in [
        "/theme.json",
        "../witness",
        "./theme.json",
        "d/../theme.json",
        "C:/theme.json",
        "wallpapers//a.png",
        "wallpapers/./a.png",
        "wallpapers/../a.png",
        "wallpapers/a/b.png",
        "wallpapers\\a.png",
        "theme.json\0secret",
        "file:theme.json",
    ] {
        reject(&altered(&valid, |h| {
            h.as_old_mut().name.fill(0);
            h.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
        }));
    }
    for kind in b"1234567xgLKSin" {
        reject(&altered(&valid, |h| h.as_old_mut().linkflag[0] = *kind));
    }
    for mode in [0o755, 0o2644, 0o4600, 0o1600] {
        reject(&altered(&valid, |h| h.set_mode(mode)));
    }
    reject(&altered(&valid, |h| h.set_link_name("other").unwrap()));
    reject(&altered(&valid, |h| h.set_size(u64::MAX)));
    reject(&altered(&valid, |h| h.as_old_mut().size[0] = b'9'));
    let mut corrupt = valid.clone();
    corrupt[154] ^= 1;
    reject(&corrupt);
    for n in [0, 511, 512, 513, valid.len() - 512, valid.len() - 1] {
        reject(&valid[..n]);
    }
    let compressed = gzip(&valid);
    reject(&compressed[..compressed.len() - 1]);
    let mut bad_crc = compressed.clone();
    bad_crc[compressed.len() - 8] ^= 1;
    reject(&bad_crc);
    reject(&[compressed.as_slice(), &gzip(&[])].concat());
    reject(&[valid.as_slice(), valid.as_slice()].concat());
    reject(&gzip(&[valid.as_slice(), &vec![0; 1024 * 1024 + 1]].concat()));
    for file in [
        "theme.json",
        "theme.tar",
        "config.sh",
        "shader.glsl",
        "applications/foot.ini",
        "icons/logo.svg",
        "setup.desktop",
    ] {
        reject(&tar(&[("theme.json", &manifest), (file, &manifest)]));
    }
    let mut data = harbor();
    data["install"] = json!(["run"]);
    reject(&tar(&[("theme.json", &serde_json::to_vec(&data).unwrap())]));
    let mut data = harbor();
    data["wallpapers"] = json!({"bay":{"file":"a.png"}});
    reject(&tar(&[
        ("theme.json", &serde_json::to_vec(&data).unwrap()),
        ("wallpapers/a.png", b"#!/bin/sh"),
    ]));
    let tree = home.appearance_paths().theme_store().releases_dir();
    assert!(!tree.exists());
}

#[test]
fn count_and_encoded_size_limits_hold_at_the_boundary_before_publication() {
    let home = TempHome::new("install-limits");
    let path = home.root.join("theme.tar");
    let command = ["theme", "install", path.to_str().unwrap(), "--review", "--json"];
    let mut manifest = serde_json::to_vec(&harbor()).unwrap();
    manifest.resize(256 * 1024, b' ');
    let notice = vec![b' '; 64 * 1024];
    let names: Vec<_> = (0..64).map(|n| format!("notices/License-{n}.txt")).collect();
    let mut files = vec![("theme.json", manifest.as_slice())];
    files.extend(names.iter().map(|name| (name.as_str(), notice.as_slice())));
    fs::write(&path, tar(&files[..64])).unwrap();
    assert_eq!(success(&home, &command)["id"], "harbor");
    fs::write(&path, tar(&files)).unwrap();
    refuse(&home, &command, "invalid-input");
    manifest.push(b' ');
    fs::write(&path, tar(&[("theme.json", &manifest)])).unwrap();
    refuse(&home, &command, "invalid-input");
    fs::File::create(&path).unwrap().set_len(136 * 1024 * 1024 + 1).unwrap();
    refuse(&home, &command, "invalid-input");
    assert!(!home.xdg_config.exists());
}

#[test]
fn a_derived_release_requires_the_exact_installed_parent_and_keeps_its_own_pixels() {
    let home = TempHome::new("install-parent");
    let mut family = harbor();
    family["wallpapers"] = json!({"bay":{"file":"sea.png"}});
    family["variants"]["dark"]["wallpapers"] = json!(["bay"]);
    let parent = bundle(&home, "author", &family);
    let picture = picture(&home);
    fs::create_dir(parent.join("wallpapers")).unwrap();
    fs::write(parent.join("wallpapers/sea.png"), &picture).unwrap();
    let mut amber: Value = serde_json::from_str(include_str!(
        "../../../../../crowbar-theme/tests/fixtures/theme-v2/valid/harbor-amber/theme.json"
    ))
    .unwrap();
    let child = bundle(&home, "child", &amber);
    let install = ["theme", "install", child.to_str().unwrap(), "--json"];
    assert!(refuse(&home, &install, "invalid-input").contains("harbor@1.0.0"));
    let source = success(&home, &["theme", "install", parent.to_str().unwrap(), "--json"]);
    amber["extends"]["version"] = json!("1.0.0+different");
    bundle(&home, "child", &amber);
    assert!(refuse(&home, &install, "invalid-input").contains("1.0.0+different"));
    amber["extends"]["version"] = json!("1.0.0");
    bundle(&home, "child", &amber);
    let report = success(&home, &install);
    assert_eq!(report["id"], "harbor-amber");
    let store = home.appearance_paths().theme_store();
    let installed = store.get_theme("harbor").unwrap().root_dir.unwrap();
    fs::write(installed.join("source/wallpapers/sea.png"), "broken").unwrap();
    assert_eq!(source["version"], "1.0.0");
    let edited = ["theme", "install", child.to_str().unwrap(), "--as", "another", "--json"];
    refuse(&home, &edited, "conflict");
    fs::remove_dir_all(installed).unwrap();
    let design = store.get_theme("harbor-amber").unwrap();
    assert_eq!(design.colors.accent, 0xffb454);
    assert_eq!(
        fs::read(store.resolve_background_path(&design, None).unwrap()).unwrap(),
        picture
    );
    let active = success(&home, &["theme", "apply", "harbor-amber", "--json"]);
    assert_eq!(active["theme_id"], "harbor-amber");
    assert!(active["wallpaper_revision"].is_string());
}

#[test]
fn every_installed_parent_must_agree_on_the_releases_it_inherits() {
    let home = TempHome::new("parent-record");
    let root = bundle(&home, "source", &harbor());
    success(&home, &["theme", "install", root.to_str().unwrap(), "--json"]);
    let child = |id: &str, parent: &str| {
        let mut family = harbor();
        family["id"] = json!(id);
        family["variants"]["dark"] = json!({});
        family["extends"] = json!({"id":parent,"version":"1.0.0","variant":"dark"});
        bundle(&home, id, &family)
    };
    for source in [child("amber", "harbor"), child("lagoon", "amber")] {
        success(&home, &["theme", "install", source.to_str().unwrap(), "--json"]);
    }
    let source = child("beach", "lagoon");
    let install = ["theme", "install", source.to_str().unwrap(), "--json"];
    let releases = home.appearance_paths().theme_store().releases_dir();
    let index = releases.join("amber/release.json");
    let original = fs::read(&index).unwrap();
    let mut altered: Value = serde_json::from_slice(&original).unwrap();
    altered["parents"][0]["content_sha256"] = json!("f".repeat(64));
    fs::write(&index, serde_json::to_vec(&altered).unwrap()).unwrap();
    let before = success(&home, &["theme", "list", "--json"]);
    assert!(refuse(&home, &install, "conflict").contains("dependencies"));
    assert!(!releases.join("beach").exists());
    assert_eq!(success(&home, &["theme", "list", "--json"]), before);
    fs::write(&index, original).unwrap();
    assert_eq!(success(&home, &install)["id"], "beach");
}

fn append_entry(out: &mut tar::Builder<Vec<u8>>, name: &str, kind: u8, data: &[u8]) {
    let mut header = tar::Header::new_ustar();
    header.set_entry_type(tar::EntryType::new(kind));
    header.set_size(data.len() as u64);
    header.set_mode(if kind == b'5' { 0o775 } else { 0o664 });
    out.append_data(&mut header, name, data).unwrap();
}

#[test]
fn a_package_directory_can_also_be_the_enclosing_folder() {
    let home = TempHome::new("enclosing-folder");
    let path = home.root.join("release.tar.gz");
    let run = ["theme", "install", path.to_str().unwrap(), "--review", "--json"];
    let mut family = harbor();
    let variant = serde_json::to_vec(&family["variants"]["dark"]).unwrap();
    family["variants"]["dark"] = json!({"file":"theme.json"});
    let manifest = serde_json::to_vec(&family).unwrap();
    let check = |entries: &[(&str, u8, &[u8])], accepted: bool| {
        let mut builder = tar::Builder::new(Vec::new());
        for &(name, kind, data) in entries {
            append_entry(&mut builder, name, kind, data);
        }
        fs::write(&path, gzip(&builder.into_inner().unwrap())).unwrap();
        if accepted {
            assert_eq!(success(&home, &run)["id"], "harbor");
        } else {
            refuse(&home, &run, "invalid-input");
        }
    };
    for folder in ["variants", "wallpapers", "backgrounds", "previews", "notices"] {
        check(
            &[
                (&format!("{folder}/"), b'5', b""),
                (&format!("{folder}/LICENSE.txt"), b'0', b"Example"),
                (&format!("{folder}/theme.json"), b'0', &manifest),
                (&format!("{folder}/variants/theme.json"), b'0', &variant),
            ],
            true,
        );
    }
    check(
        &[
            ("variants/", b'5', b""),
            ("variants/theme.json", b'0', &variant),
            ("theme.json", b'0', &manifest),
        ],
        true,
    );
    check(
        &[
            ("notices/", b'5', b""),
            ("notices/LICENSE.txt", b'0', b"Example"),
            ("theme.json", b'0', &manifest),
            ("variants/theme.json", b'0', &variant),
        ],
        true,
    );
    check(
        &[
            ("wallpapers/", b'5', b""),
            ("wallpapers/theme.json", b'0', &manifest),
            ("variants/theme.json", b'0', &variant),
        ],
        false,
    );
    assert!(!home.xdg_config.exists());
}

fn release_tar(revision: &str, metadata: &str) -> Vec<u8> {
    let mut builder = tar::Builder::new(Vec::new());
    append_entry(&mut builder, "pax_global_header", b'g', metadata.as_bytes());
    let root = format!("harbor-{revision}/");
    append_entry(&mut builder, &root, b'5', b"");
    append_entry(
        &mut builder,
        &format!("{root}theme.json"),
        b'0',
        &serde_json::to_vec(&harbor()).unwrap(),
    );
    gzip(&builder.into_inner().unwrap())
}

#[test]
fn a_git_archive_allows_only_the_commit_comment_and_one_package_root() {
    let home = TempHome::new("git-archive");
    let path = home.root.join("release.tar.gz");
    let revision = "a".repeat(40);
    let run = ["theme", "install", path.to_str().unwrap(), "--review", "--json"];
    for info in [
        "",
        "16 path=outside\n",
        "52 comment=not-a-commit\n",
        &format!("52 comment={revision}\n12 size=300\n"),
    ] {
        fs::write(&path, release_tar(&revision, info)).unwrap();
        refuse(&home, &run, "invalid-input");
    }
    fs::write(&path, release_tar(&revision, &format!("52 comment={revision}\n"))).unwrap();
    assert_eq!(success(&home, &run)["id"], "harbor");
    assert!(!home.xdg_config.exists());
}

#[test]
fn a_download_is_pinned_to_a_public_repository_an_exact_commit_and_exact_bytes() {
    let home = TempHome::new("download-pins");
    let repository = "https://github.com/example/harbor";
    let commit = "a".repeat(40);
    let digest = "b".repeat(64);
    let help = home.run(&["theme", "download", "--help"], None);
    assert!(help.status.success(), "{help:?}");
    let text = String::from_utf8(help.stdout).unwrap();
    assert!(text.contains("--revision") && text.contains("--sha256"));
    for bad in [
        "http://github.com/example/harbor",
        "https://example.org/example/harbor",
        "https://github.com/example/harbor?main",
        "https://github.com/example/harbor.git",
        "https://github.com/../harbor",
        "https://github.com/example/harbor/path",
        "owner/name",
        "https://github.com/example/%2e%2e",
        "https://user@github.com/example/harbor",
    ] {
        let args = [
            "theme",
            "download",
            bad,
            "--revision",
            &commit,
            "--sha256",
            &digest,
            "--json",
        ];
        refuse(&home, &args, "invalid-input");
    }
    for (revision, sha256) in [
        ("main", digest.as_str()),
        ("aabbccd", digest.as_str()),
        (&commit, ""),
        (&commit, &commit),
    ] {
        let input = json!({"repository":repository,"revision":revision,"sha256":sha256}).to_string();
        refuse(
            &home,
            &["theme", "download", "--input", &input, "--json"],
            "invalid-input",
        );
    }
    for flags in [
        vec![repository, "--sha256", &digest],
        vec![repository, "--revision", &commit],
        vec![repository, "--revision", &commit, "--sha256", &digest, "--apply"],
        vec![
            repository,
            "--revision",
            &commit,
            "--revision",
            &commit,
            "--sha256",
            &digest,
        ],
    ] {
        let mut args = vec!["theme", "download", "--json"];
        args.extend(flags);
        refuse(&home, &args, "invalid-input");
    }
    assert!(!home.xdg_config.exists());
}

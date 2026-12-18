// SPDX-License-Identifier: MIT

use super::*;

fn release(home: &TempHome, version: &str, color: &str, names: &[&str]) -> PathBuf {
    let mut family = harbor();
    family["version"] = json!(version);
    family["variants"]["dark"]["colors"]["accent"] = json!(color);
    if !names.is_empty() {
        family["variants"]["dark"]["wallpapers"] = json!(names);
        for name in names {
            family["wallpapers"][name] = json!({"file":format!("{name}.png")});
        }
    }
    let root = bundle(home, version, &family);
    if !names.is_empty() {
        let art = root.join("wallpapers");
        fs::create_dir_all(&art).unwrap();
        for name in names {
            fs::write(art.join(format!("{name}.png")), picture(home)).unwrap();
        }
    }
    root
}

fn review(home: &TempHome, proposal: &str) -> Value {
    success(home, &["theme", "update", "harbor", proposal, "--json"])
}

fn code(report: &Value) -> &str {
    let text = report["review"].as_str().unwrap_or_else(|| panic!("{report}"));
    assert_eq!(text.len(), 64);
    text
}

fn accept(home: &TempHome, proposal: &str, report: &Value) -> Value {
    let args = [
        "theme",
        "update",
        "harbor",
        proposal,
        "--accept",
        code(report),
        "--json",
    ];
    let done = success(home, &args);
    assert_eq!(done["accepted"], true);
    done
}

fn installed(home: &TempHome) -> Value {
    success(home, &["theme", "update", "harbor", "--json"])
}

#[test]
fn review_and_rollback_keep_customizations_and_do_not_apply_a_release() {
    let home = TempHome::new("review-update");
    let store = home.appearance_paths().theme_store();
    let original = release(&home, "1.0.0", "#8edced", &["bay", "shore"]);
    let proposal = release(&home, "2.0.0", "#ffb454", &["cloud", "shore"]);
    let path = proposal.to_str().unwrap();
    success(&home, &["theme", "install", original.to_str().unwrap(), "--json"]);
    let old = store.get_theme("harbor").unwrap();
    let root = old.root_dir.as_ref().unwrap();
    let manifest = fs::read(root.join("source/theme.json")).unwrap();
    let index = fs::read(root.join("release.json")).unwrap();
    success(&home, &["theme", "apply", "harbor", "shore.png", "--json"]);
    success(&home, &["appearance", "set", "--accent", "#46c992", "--json"]);
    let first = success(&home, &["appearance", "get", "--json"]);
    assert_eq!(first["theme_accent"], "#46c992");
    success(&home, &["appearance", "pin", "2", "--json"]);
    let history = success(&home, &["appearance", "history", "--json"]);
    let preview = review(&home, path);
    assert_eq!(preview["accepted"], false);
    assert_eq!(preview["current"]["version"], "1.0.0");
    assert_eq!(preview["proposed"]["version"], "2.0.0");
    assert_eq!(preview["proposed"]["source"], "local");
    let diff = preview["changes"].to_string();
    for word in ["accent", "#8edced", "#ffb454", "cloud.png", "shore.png"] {
        assert!(diff.contains(word), "{preview}");
    }
    assert!(preview["missing"].to_string().contains("bay.png"));
    assert_eq!(preview["conflicts"], json!([]));
    assert!(!preview.to_string().contains(path));
    assert!(!root.join("selection.json").exists());
    assert!(!root.join("versions").exists());
    assert_eq!(store.get_theme("harbor").unwrap().colors.accent, 0x8edced);
    accept(&home, path, &preview);
    fs::remove_dir_all(original).unwrap();
    fs::remove_dir_all(proposal).unwrap();
    let state = installed(&home);
    assert_eq!(state["current"]["version"], "2.0.0");
    assert_eq!(state["previous"]["version"], "1.0.0");
    assert_eq!(fs::read(root.join("release.json")).unwrap(), index);
    assert_eq!(fs::read(root.join("source/theme.json")).unwrap(), manifest);
    assert_eq!(store.get_theme("harbor").unwrap().colors.accent, 0xffb454);
    assert!(store.resolve_background_path(&old, Some("bay.png")).unwrap().is_file());
    assert_eq!(success(&home, &["appearance", "get", "--json"]), first);
    assert_eq!(success(&home, &["appearance", "history", "--json"]), history);
    success(&home, &["theme", "apply", "harbor", "--json"]);
    let second = success(&home, &["appearance", "get", "--json"]);
    assert_eq!(second["selected_background"], "shore.png");
    assert_eq!(second["accent"]["value"], "#46c992");
    let undo = review(&home, "--rollback");
    assert_eq!(undo["proposed"]["version"], "1.0.0");
    accept(&home, "--rollback", &undo);
    assert_eq!(success(&home, &["appearance", "get", "--json"]), second);
    assert_eq!(store.get_theme("harbor").unwrap().colors.accent, 0x8edced);
    let restored = success(&home, &["theme", "apply", "harbor", "--json"]);
    assert_eq!(restored["theme_accent"], first["theme_accent"]);
    assert_eq!(restored["selected_background"], "shore.png");
    assert_eq!(installed(&home)["previous"]["version"], "2.0.0");
}

#[test]
fn an_app_keeps_the_reviewed_palette_through_release_updates_and_rollback() {
    let home = TempHome::new("app-edition");
    let store = home.appearance_paths().theme_store();
    let original = release(&home, "1.0.0", "#8edced", &[]);
    let proposal = release(&home, "2.0.0", "#ffb454", &[]);
    success(&home, &["theme", "install", original.to_str().unwrap(), "--json"]);
    let choose = || {
        success(
            &home,
            &[
                "appearance",
                "set",
                "--app",
                "editor=installed:harbor",
                "--app",
                "foot=installed:harbor",
                "--json",
            ],
        )
    };
    let colors = || {
        let saved = store.display_appearance().unwrap();
        let editor = saved
            .app_theme(serde_json::from_value(json!("editor")).unwrap())
            .unwrap();
        let foot = saved.app_theme(serde_json::from_value(json!("foot")).unwrap()).unwrap();
        assert_eq!(editor.colors, foot.colors);
        let palette = fs::read_to_string(store.xdg_config_dir().join("foot/theme.ini")).unwrap();
        assert!(palette.contains(&format!(" {:06x}", foot.colors.accent)));
        editor.colors
    };
    choose();
    let before = colors();
    let path = proposal.to_str().unwrap();
    accept(&home, path, &review(&home, path));
    assert_eq!(colors(), before);
    let untouched = success(&home, &["appearance", "set", "--reduced-motion", "false", "--json"]);
    assert_eq!(untouched["apps"]["editor"]["available"], false);
    assert_eq!(untouched["apps"]["editor"]["retained"], true);
    let human = home.run(&["appearance", "get"], None);
    let message = String::from_utf8(human.stdout).unwrap();
    assert!(message.contains("Using saved colors."), "{message}");
    assert!(message.contains("Open a new Foot window"), "{message}");
    assert!(!message.contains("Following desktop."), "{message}");
    assert_eq!(colors(), before);
    let after = choose();
    assert_eq!(after["apps"]["editor"]["available"], true);
    let updated = colors();
    assert_ne!(updated, before);
    let review_id = after["revision"].to_string();
    let plan = success(&home, &["theme", "undo", &review_id, "--review", "--json"]);
    let fields = plan["values"].as_array().unwrap();
    assert_eq!(fields.len(), 2);
    for field in fields {
        assert_ne!(field["current"], field["proposed"], "{field}");
    }
    accept(&home, "--rollback", &review(&home, "--rollback"));
    assert_eq!(colors(), updated);
    choose();
    assert_eq!(colors(), before);
}

#[test]
fn pins_and_concurrent_edits_invalidate_review_codes_even_after_unpinning() {
    let home = TempHome::new("pin-update");
    let original = release(&home, "1.0.0", "#8edced", &[]);
    let next = release(&home, "2.0.0", "#ffb454", &[]);
    success(&home, &["theme", "install", original.to_str().unwrap(), "--json"]);
    let path = next.to_str().unwrap();
    let stale = |report: &Value| {
        let args = ["theme", "update", "harbor", path, "--accept", code(report), "--json"];
        refuse(&home, &args, "conflict");
        assert_eq!(installed(&home)["current"]["version"], "1.0.0");
    };
    let first = review(&home, path);
    let pin = review(&home, "--pin");
    assert_eq!(installed(&home)["pinned"], false);
    accept(&home, "--pin", &pin);
    assert_eq!(installed(&home)["pinned"], true);
    let blocked = review(&home, path);
    assert!(blocked["review"].is_null());
    assert!(blocked["conflicts"].to_string().contains("pinned"));
    stale(&first);
    accept(&home, "--unpin", &review(&home, "--unpin"));
    stale(&first);
    let changed = review(&home, path);
    success(&home, &["theme", "apply", "nord", "--json"]);
    stale(&changed);
    let swapped = review(&home, path);
    fs::write(next.join("LICENSE"), "Other terms").unwrap();
    stale(&swapped);
    let ok = review(&home, path);
    accept(&home, path, &ok);
    accept(&home, "--pin", &review(&home, "--pin"));
    assert!(review(&home, "--rollback")["review"].is_null());
    assert_eq!(installed(&home)["current"]["version"], "2.0.0");
}

#[test]
fn a_different_family_an_id_collision_and_a_missing_asset_cannot_be_accepted() {
    let home = TempHome::new("refuse-update");
    let original = release(&home, "1.0.0", "#8edced", &[]);
    success(&home, &["theme", "install", original.to_str().unwrap(), "--json"]);
    let before = success(&home, &["theme", "list", "--json"]);
    let old = installed(&home);
    let mut family = harbor();
    family["version"] = json!("2.0.0");
    family["id"] = json!("other");
    let folder = bundle(&home, "source", &family);
    let path = folder.to_str().unwrap();
    let blocked = |needle: &str| {
        let report = review(&home, path);
        assert!(report["conflicts"].to_string().contains(needle), "{report}");
        assert!(report["review"].is_null());
        let args = ["theme", "update", "harbor", path, "--accept", &"0".repeat(64), "--json"];
        refuse(&home, &args, "conflict");
        assert_eq!(installed(&home), old);
    };
    blocked("source");
    family["id"] = json!("harbor");
    family["variants"]["day"] = family["variants"]["dark"].clone();
    family["default_variant"] = json!("day");
    bundle(&home, "source", &family);
    blocked("default");
    family["default_variant"] = json!("dark");
    bundle(&home, "source", &family);
    let personal = home
        .appearance_paths()
        .theme_store()
        .user_themes_dir()
        .join("harbor-day");
    fs::create_dir_all(&personal).unwrap();
    blocked("harbor-day");
    fs::remove_dir(&personal).unwrap();
    family["variants"]["dark"]["wallpapers"] = json!(["bay"]);
    family["wallpapers"] = json!({"bay":{"file":"missing.png"}});
    bundle(&home, "source", &family);
    let error = refuse(&home, &["theme", "update", "harbor", path, "--json"], "invalid-input");
    assert!(
        error.contains("missing.png") || error.contains("wallpapers.bay"),
        "{error}"
    );
    assert!(!error.contains(path));
    assert_eq!(success(&home, &["theme", "list", "--json"]), before);
    assert!(review(&home, "--rollback")["review"].is_null());
}

#[test]
fn mixed_proposals_and_unknown_fields_never_accept_an_update() {
    let home = TempHome::new("invalid-proposal");
    let original = release(&home, "1.0.0", "#8edced", &[]);
    let path = original.to_str().unwrap();
    success(&home, &["theme", "install", path, "--json"]);
    let first = installed(&home);
    let pin = review(&home, "--pin");
    let code = code(&pin);
    for flags in [
        vec!["--pin", "--unpin"],
        vec!["--pin", path],
        vec!["--rollback", "--pin"],
        vec!["--accept", code],
        vec!["--accept", code, "--accept", code, "--pin"],
        vec!["--pin", "--accept", "bad"],
        vec!["--download", path],
        vec!["--apply"],
        vec!["--review"],
        vec!["--download", &"a".repeat(64), "--pin"],
    ] {
        let mut args = vec!["theme", "update", "harbor", "--json"];
        args.extend(flags);
        refuse(&home, &args, "invalid-input");
    }
    for input in [
        json!({"id":"harbor","accept":code,"proposal":"pin","apply":true}),
        json!({"id":"harbor","accept":null,"proposal":"pin"}),
        json!({"id":"harbor","proposal":null}),
        json!({"id":"harbor","proposal":"../theme.json"}),
        json!({"id":"../harbor","proposal":"pin"}),
        json!({"id":"harbor","proposal":"https://example.org/theme.tar.gz"}),
    ] {
        refuse(
            &home,
            &["theme", "update", "--input", &input.to_string(), "--json"],
            "invalid-input",
        );
    }
    assert_eq!(installed(&home), first);
    let human = home.run(&["theme", "update", "harbor", "--pin"], None);
    assert!(human.status.success());
    let body = String::from_utf8(human.stdout).unwrap();
    for term in ["1.0.0", "Local package", "SHA-256", "--accept", code] {
        assert!(body.contains(term), "{body}");
    }
    let input = json!({"id":"harbor","proposal":"pin","accept":code});
    assert_eq!(
        success(&home, &["theme", "update", "--input", &input.to_string(), "--json"])["pinned"],
        true
    );
}

#[test]
fn successive_reviews_retain_a_remembered_picture_across_desktop_recovery() {
    let home = TempHome::new("reset-release");
    let original = release(&home, "1.0.0", "#8edced", &["bay", "shore"]);
    let second = release(&home, "2.0.0", "#ffb454", &["cloud", "shore"]);
    let third = release(&home, "3.0.0", "#ffd280", &["cove", "shore"]);
    success(&home, &["theme", "install", original.to_str().unwrap(), "--json"]);
    success(&home, &["theme", "apply", "harbor", "shore.png", "--json"]);
    let accept_release = |path: &str| {
        let proposed = review(&home, path);
        assert!(
            proposed["changes"].to_string().contains("Keep wallpaper shore.png"),
            "{proposed}"
        );
        accept(&home, path, &proposed);
    };
    accept_release(second.to_str().unwrap());
    accept_release(third.to_str().unwrap());
    success(&home, &["appearance", "reset", "--json"]);
    let rollback = review(&home, "--rollback");
    assert!(
        rollback["changes"].to_string().contains("Keep wallpaper shore.png"),
        "{rollback}"
    );
    let fresh = success(&home, &["theme", "apply", "harbor", "--json"]);
    assert_eq!(fresh["selected_background"], "shore.png");
    let explicit = success(&home, &["theme", "apply", "harbor", "cove.png", "--json"]);
    assert_eq!(explicit["selected_background"], "cove.png");
    success(&home, &["theme", "apply", "nord", "--json"]);
    let returned = success(&home, &["theme", "apply", "harbor", "--json"]);
    assert_eq!(returned["selected_background"], "cove.png");
}

#[test]
fn rollback_recalls_the_carried_wallpaper_of_an_unapplied_release() {
    let home = TempHome::new("carried-wallpaper");
    let first = release(&home, "1.0.0", "#8edced", &["bay", "shore"]);
    let second = release(&home, "2.0.0", "#ffb454", &["cloud", "shore"]);
    let third = release(&home, "3.0.0", "#ffd280", &["cove"]);
    success(&home, &["theme", "install", first.to_str().unwrap(), "--json"]);
    success(&home, &["theme", "apply", "harbor", "shore.png", "--json"]);
    let original = success(&home, &["appearance", "get", "--json"]);
    let confirm = |proposal| accept(&home, proposal, &review(&home, proposal));
    confirm(second.to_str().unwrap());
    let update = confirm(third.to_str().unwrap());
    assert!(update["missing"].to_string().contains("Selected wallpaper shore.png"));
    confirm("--pin");
    confirm("--unpin");
    let rollback = confirm("--rollback");
    assert_eq!(success(&home, &["appearance", "get", "--json"]), original);
    let apply = || success(&home, &["theme", "apply", "harbor", "--json"]);
    assert_eq!(apply()["selected_background"], "shore.png");
    assert!(rollback["changes"].to_string().contains("Keep wallpaper shore.png"));
    success(&home, &["theme", "apply", "harbor", "cloud.png", "--json"]);
    confirm("--rollback");
    confirm("--rollback");
    assert_eq!(apply()["selected_background"], "cloud.png");
}

#[test]
fn a_later_update_can_restore_the_active_wallpaper_after_unapplied_versions_omit_it() {
    let home = TempHome::new("return-picture");
    let first = release(&home, "1.0.0", "#8edced", &["bay", "shore"]);
    let second = release(&home, "2.0.0", "#ffb454", &["cloud"]);
    let third = release(&home, "3.0.0", "#ffd280", &["cloud"]);
    let fourth = release(&home, "4.0.0", "#eed280", &["cloud", "shore"]);
    success(&home, &["theme", "install", first.to_str().unwrap(), "--json"]);
    success(&home, &["theme", "apply", "harbor", "shore.png", "--json"]);
    let before = success(&home, &["appearance", "get", "--json"]);
    for source in [&second, &third, &fourth] {
        let path = source.to_str().unwrap();
        let proposal = review(&home, path);
        if source == &fourth {
            assert!(proposal["changes"].to_string().contains("Keep wallpaper shore.png"));
        }
        accept(&home, path, &proposal);
    }
    assert_eq!(success(&home, &["appearance", "get", "--json"]), before);
    let applied = success(&home, &["theme", "apply", "harbor", "--json"]);
    assert_eq!(applied["selected_background"], "shore.png");
}

#[test]
fn a_returning_variant_lists_and_recovers_its_accent_and_picture_on_rollback_and_update() {
    let home = TempHome::new("return-variant");
    let first = release(&home, "1.0.0", "#8edced", &["dawn", "noon"]);
    let second = release(&home, "2.0.0", "#ffb454", &[]);
    let third = release(&home, "3.0.0", "#ffd280", &["dawn", "noon"]);
    for root in [&first, &third] {
        let file = root.join("theme.json");
        let mut family: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        family["variants"]["day"] = family["variants"]["dark"].clone();
        family["variants"]["day"]["appearance"] = json!("light");
        fs::write(file, serde_json::to_vec(&family).unwrap()).unwrap();
    }
    success(&home, &["theme", "install", first.to_str().unwrap(), "--json"]);
    success(&home, &["theme", "apply", "harbor-day", "noon.png", "--json"]);
    success(&home, &["appearance", "set", "--accent", "#46c992", "--json"]);
    let path = second.to_str().unwrap();
    accept(&home, path, &review(&home, path));
    let check = |proposal: &str| {
        let report = review(&home, proposal);
        let changes = report["changes"].to_string();
        assert!(changes.contains("harbor-day · Keep personal accent."));
        assert!(changes.contains("harbor-day · Keep wallpaper noon.png."));
        report
    };
    check("--rollback");
    success(&home, &["theme", "apply", "nord", "--json"]);
    let path = third.to_str().unwrap();
    accept(&home, path, &check(path));
    let applied = success(&home, &["theme", "apply", "harbor-day", "--json"]);
    assert_eq!(applied["selected_background"], "noon.png");
    assert_eq!(applied["theme_accent"], "#46c992");
}

#[test]
fn a_different_local_author_needs_a_separate_installation() {
    let home = TempHome::new("local-author");
    let mut manifest = harbor();
    manifest["author"] = json!("Harbor Studio");
    let source = bundle(&home, "original", &manifest);
    success(&home, &["theme", "install", source.to_str().unwrap(), "--json"]);
    manifest["version"] = json!("1.1.0");
    manifest["author"] = json!("Bay Studio");
    let next = bundle(&home, "other", &manifest);
    let report = review(&home, next.to_str().unwrap());
    assert!(report["review"].is_null());
    assert!(report["conflicts"].to_string().contains("author"));
    assert_eq!(installed(&home)["current"]["author"], "Harbor Studio");
}

#[test]
fn the_command_names_the_selected_release_after_acceptance() {
    let home = TempHome::new("accepted-text");
    let original = release(&home, "1.0.0", "#8edced", &[]);
    let next = release(&home, "2.0.0", "#ffb454", &[]);
    success(&home, &["theme", "install", original.to_str().unwrap(), "--json"]);
    let path = next.to_str().unwrap();
    let report = review(&home, path);
    let out = home.run(&["theme", "update", "harbor", path, "--accept", code(&report)], None);
    assert!(out.status.success());
    let result = String::from_utf8(out.stdout).unwrap();
    assert!(result.contains("Selected · harbor · 2.0.0"), "{result}");
    assert!(!result.contains("Current · harbor · 1.0.0"));
    assert!(result.contains("Desktop unchanged."));
}

#[test]
fn a_variant_can_roll_back_to_inherited_art_with_no_source_or_parent_left() {
    let home = TempHome::new("inherited-rollback");
    let parent = release(&home, "1.0.0", "#8edced", &["sea"]);
    success(&home, &["theme", "install", parent.to_str().unwrap(), "--json"]);
    let mut child: Value = serde_json::from_str(include_str!(
        "../../../../../../crowbar-theme/tests/fixtures/theme-v2/valid/harbor-amber/theme.json"
    ))
    .unwrap();
    child["variants"]["moon"] = json!({"colors":{"accent":"#aabbcc"}});
    let folder = bundle(&home, "child", &child);
    let path = folder.to_str().unwrap();
    success(&home, &["theme", "install", path, "--as", "gold", "--json"]);
    success(&home, &["theme", "apply", "gold-moon", "--json"]);
    success(&home, &["appearance", "set", "--accent", "#46c992", "--json"]);
    let design = success(&home, &["appearance", "get", "--json"]);
    let store = home.appearance_paths().theme_store();
    let before = store.get_theme("gold-moon").unwrap();
    let saved = store.display_appearance().unwrap().wallpaper_bytes(&store).unwrap();
    child["version"] = json!("2.0.0");
    child["variants"].as_object_mut().unwrap().remove("moon");
    bundle(&home, "child", &child);
    let change = |proposal: &str| {
        let args = ["theme", "update", "gold", proposal, "--json"];
        let report = success(&home, &args);
        let commit = [args.as_slice(), &["--accept", code(&report)]].concat();
        assert_eq!(success(&home, &commit)["accepted"], true);
        report
    };
    assert!(change(path)["missing"].to_string().contains("gold-moon"));
    assert!(store.get_theme("gold-moon").is_none());
    assert_eq!(success(&home, &["appearance", "get", "--json"]), design);
    fs::remove_dir_all(folder).unwrap();
    fs::remove_dir_all(parent).unwrap();
    fs::remove_dir_all(store.releases_dir().join("harbor")).unwrap();
    let rollback = change("--rollback");
    assert_eq!(rollback["proposed"]["version"], "1.0.0");
    let changes = rollback["changes"].to_string();
    assert!(changes.contains("gold-moon · Keep personal accent."));
    assert!(changes.contains("gold-moon · Keep wallpaper sea.png."));
    let restored = store.get_theme("gold-moon").unwrap();
    assert_eq!(restored, before);
    assert_eq!(
        fs::read(store.resolve_background_path(&restored, None).unwrap()).unwrap(),
        picture(&home)
    );
    assert_eq!(
        store.display_appearance().unwrap().wallpaper_bytes(&store).unwrap(),
        saved
    );
    assert_eq!(success(&home, &["appearance", "get", "--json"]), design);
}

#[test]
fn apply_checks_each_wallpaper_against_the_file_accepted_under_that_name() {
    let home = TempHome::new("changed-wallpaper");
    let store = home.appearance_paths().theme_store();
    let first = release(&home, "1.0.0", "#8edced", &["sea"]);
    let second = release(&home, "2.0.0", "#8edced", &["sea", "bay"]);
    let light = store.get_theme("nullkeel-light").unwrap();
    let accepted = fs::read(store.resolve_background_path(&light, None).unwrap()).unwrap();
    fs::write(second.join("wallpapers/sea.png"), &accepted).unwrap();
    success(&home, &["theme", "install", first.to_str().unwrap(), "--json"]);
    let apply = ["theme", "apply", "harbor", "--json"];
    success(&home, &apply);
    let before = store.display_appearance().unwrap();
    let pixels = before.wallpaper_bytes(&store).unwrap();
    let path = second.to_str().unwrap();
    accept(&home, path, &review(&home, path));
    let design = store.get_theme("harbor").unwrap();
    let sea = store.resolve_background_path(&design, Some("sea.png")).unwrap();
    let bay = store.resolve_background_path(&design, Some("bay.png")).unwrap();
    fs::copy(&bay, &sea).unwrap();
    refuse(&home, &apply, "conflict");
    assert_eq!(store.display_appearance().unwrap(), before);
    assert_eq!(before.wallpaper_bytes(&store).unwrap(), pixels);
    fs::write(&sea, &accepted).unwrap();
    success(&home, &apply);
    assert_ne!(
        store.display_appearance().unwrap().wallpaper_bytes(&store).unwrap(),
        pixels
    );
}

#[test]
fn a_reviewed_update_keeps_the_full_wallpaper_filename_at_the_filesystem_limit() {
    let home = TempHome::new("long-art");
    let original = release(&home, "1.0.0", "#8edced", &["bay"]);
    success(&home, &["theme", "install", original.to_str().unwrap(), "--json"]);
    let filename = format!("{}.png", "w".repeat(251));
    let mut family = harbor();
    family["version"] = json!("2.0.0");
    family["variants"]["dark"]["wallpapers"] = json!(["sky"]);
    family["wallpapers"] = json!({"sky":{"file":filename}});
    let next = bundle(&home, "update", &family);
    fs::create_dir(next.join("wallpapers")).unwrap();
    fs::write(next.join("wallpapers").join(&filename), picture(&home)).unwrap();
    let path = next.to_str().unwrap();
    let report = review(&home, path);
    assert!(report["changes"].to_string().contains(&filename));
    accept(&home, path, &report);
    fs::remove_dir_all(next).unwrap();
    let store = home.appearance_paths().theme_store();
    let selected = store.get_theme("harbor").unwrap();
    let art = store.resolve_background_path(&selected, Some(&filename)).unwrap();
    assert_eq!(fs::read(art).unwrap(), picture(&home));
    accept(&home, "--rollback", &review(&home, "--rollback"));
    assert_eq!(installed(&home)["current"]["version"], "1.0.0");
}

#[test]
fn repeating_a_tone_choice_adopts_a_newly_available_companion_only_on_request() {
    let home = TempHome::new("app-companion");
    let mut family = harbor();
    let original = bundle(&home, "first", &family);
    success(&home, &["theme", "install", original.to_str().unwrap(), "--json"]);
    let choose = ["appearance", "set", "--app", "editor=always-light", "--json"];
    success(&home, &choose);
    success(&home, &["theme", "apply", "nord", "--json"]);
    success(&home, &["theme", "apply", "harbor", "--json"]);
    let human = home.run(&["appearance", "get"], None);
    let message = String::from_utf8(human.stdout).unwrap();
    assert!(message.contains("Choice unavailable. Following desktop."), "{message}");
    assert!(!message.contains("Using saved colors."), "{message}");
    family["version"] = json!("2.0.0");
    family["variants"]["day"] = family["variants"]["dark"].clone();
    family["variants"]["day"]["appearance"] = json!("light");
    let proposal = bundle(&home, "second", &family);
    let path = proposal.to_str().unwrap();
    accept(&home, path, &review(&home, path));
    let saved = success(&home, &["appearance", "get", "--json"]);
    assert_eq!(saved["apps"]["editor"]["theme_id"], "harbor");
    assert_eq!(saved["apps"]["editor"]["light_available"], true);
    let human = home.run(&["appearance", "get"], None);
    let message = String::from_utf8(human.stdout).unwrap();
    assert!(
        message.contains("Repeat the choice to use the new variant."),
        "{message}"
    );
    assert_eq!(saved["revision"], 3);
    let review = success(&home, &["theme", "undo", "2", "--review", "--json"]);
    assert_eq!(review["fields"], json!([]));
    let kept = success(
        &home,
        &[
            "theme",
            "undo",
            "2",
            "--overlap",
            "keep",
            "--expected-revision",
            "3",
            "--json",
        ],
    );
    assert_eq!(kept["status"], "unchanged");
    assert_eq!(success(&home, &["appearance", "get", "--json"]), saved);
    let store = home.appearance_paths().theme_store();
    let generation = store.load_active().generation;
    let repeated = success(&home, &choose);
    assert_eq!(store.load_active().generation, generation + 1);
    assert_eq!(repeated["apps"]["editor"]["theme_id"], "harbor-day");
    assert_eq!(repeated["apps"]["editor"]["available"], true);
}

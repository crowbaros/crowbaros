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

// SPDX-License-Identifier: MIT

mod artwork;
mod colors;
mod imports;

use super::super::{AppearancePaths, tests::ONE_BLUE_PIXEL_PNG};
use crate::{
    ErrorKind,
    dispatch::{format_human, run_json},
};
use serde_json::json;
use std::fs;

#[test]
fn returned_artwork_can_only_be_reviewed_for_a_desktop_trial_after_keep() {
    use super::super::LiveEdit;
    use super::{Draft, keep_artwork, open_draft, storage};
    let home = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(home.path().join("config"), home.path().join("system"));
    let picture = home.path().join("art.png");
    fs::write(&picture, ONE_BLUE_PIXEL_PNG).unwrap();
    let draft = Draft::returned_artwork(&picture).unwrap();
    assert!(LiveEdit::design(&draft, None).is_none());
    let info = storage::stage_artwork(&paths, &draft, || Ok(())).unwrap();
    let pending = open_draft(&paths, &info.id).unwrap();
    assert!(LiveEdit::design(&pending, None).is_none());
    let review = pending.saved().unwrap().review(pending.variant);
    assert!(review.is_err_and(|e| e.kind == ErrorKind::Conflict));
    let kept = keep_artwork(&paths, &pending).unwrap();
    assert!(LiveEdit::design(&kept, None).is_some());
    let reviewed = kept.saved().unwrap().review(kept.variant).unwrap();
    let trial = super::super::ThemeTrial::stage_draft(&paths, &reviewed).unwrap();
    assert!(trial.wallpaper().is_some());
    assert!(paths.theme_store().saved_appearance().unwrap().is_none());
}

#[test]
fn theme_actions_create_edit_reopen_and_save_a_reviewed_draft_without_applying_it() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path();
    let paths = AppearancePaths::in_dir(root.join("config"), root.join("system"));
    let run = |act, args| run_json("theme", act, args, &paths);
    let (_, empty) = run("drafts", json!({})).unwrap();
    assert_eq!(empty, json!({"drafts": [], "next_offset": null}));
    assert!(!paths.config_dir().exists());
    let photo = root.join("Source.png");
    fs::write(&photo, ONE_BLUE_PIXEL_PNG).unwrap();
    let (created, choice) = run("create", json!({"name":"Bay","image":photo,"study":"vivid"})).unwrap();
    assert_eq!(choice["id"], "bay");
    assert_eq!(choice["revision"], 1);
    assert_eq!(choice["study"], "vivid");
    assert_eq!(choice["pictures"], 1);
    assert!(!choice.to_string().contains("Source"));
    assert!(format_human(created, &choice).contains("Bay"));
    fs::remove_file(&photo).unwrap();
    let (edited, mut design) = run(
        "edit",
        json!({"id":"bay","expected_revision":1,"variant":"light","accent":"#ae2456","study":"muted"}),
    )
    .unwrap();
    assert_eq!(design["variant"], "light");
    assert_eq!(design["accent"], "#ae2456");
    assert_eq!(design["revision"], 2);
    assert!(format_human(edited, &design).contains("Muted"));
    let stale = json!({"id":"bay","expected_revision":1});
    for act in ["edit", "save"] {
        assert_eq!(run(act, stale.clone()).unwrap_err().kind, ErrorKind::Conflict);
    }
    let (listed, page) = run("drafts", json!({})).unwrap();
    design.as_object_mut().unwrap().remove("contrast").unwrap();
    assert_eq!(page["drafts"], json!([design]));
    assert!(format_human(listed, &page).contains("bay"));
    let store = paths.theme_store();
    assert!(store.get_theme("bay").is_none());
    let save = json!({"id":"bay","expected_revision":2});
    let (saved, theme) = run("save", save.clone()).unwrap();
    assert_eq!(theme, json!({"id":"bay","name":"Bay"}));
    assert!(format_human(saved, &theme).contains("Bay"));
    assert_eq!(run("save", save).unwrap_err().kind, ErrorKind::Conflict);
    let installed = store.get_theme("bay").unwrap();
    assert_eq!(installed.backgrounds, ["source.png"]);
    assert_eq!(
        installed.colors,
        crowbar_theme::extract::Study::Muted.palette(0xae2456, crowbar_theme::Appearance::Light)
    );
    run("edit", json!({"id":"bay","expected_revision":2,"study":"monochrome"})).unwrap();
    let (_, copy) = run("create", json!({"name":"Another","from":"bay"})).unwrap();
    assert_eq!(copy["pictures"], 1);
    assert_eq!(store.get_theme("bay").unwrap(), installed);
    assert!(store.saved_appearance().unwrap().is_none());
}

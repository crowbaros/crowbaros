// SPDX-License-Identifier: MIT

use crate::{ErrorKind, appearance::AppearancePaths, dispatch};
use serde_json::json;
use std::fs;

#[test]
fn export_explains_a_private_draft_name_and_trims_a_new_public_credit() {
    let folder = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(folder.path().join("settings"), folder.path().join("installed"));
    let target = folder.path().join("Night");
    let run = |action, args| dispatch::run_json("theme", action, args, &paths).map(|(_, value)| value);
    run("create", json!({"name":"Harbor: Night"})).unwrap();
    let mut args = json!({"source":{"draft":"harbor-night","expected_revision":1,"author":" Tide ","license":"CC-BY-4.0"},"destination":target});
    let error = run("export", args.clone()).unwrap_err();
    assert_eq!(error.kind, ErrorKind::InvalidInput);
    assert_eq!(error.message, "Remove “:” to export.");
    assert!(!target.exists());
    run(
        "edit",
        json!({"id":"harbor-night","expected_revision":1,"name":"Harbor Night"}),
    )
    .unwrap();
    args["source"]["expected_revision"] = json!(2);
    let mut too_long = args.clone();
    too_long["source"]["author"] = json!(format!("{} ", "é".repeat(128)));
    assert_eq!(run("export", too_long).unwrap_err().kind, ErrorKind::InvalidInput);
    let review = run("export", args.clone()).unwrap();
    assert_eq!(review["attribution"]["author"], "Tide");
    args["confirm"] = review["review"].clone();
    assert_eq!(run("export", args).unwrap()["written"], true);
    let copy = crowbar_theme::validation::resolve_chain(&target, &[]).unwrap();
    assert_eq!(copy.name, "Harbor Night");
    assert_eq!(copy.attribution.author.as_deref(), Some("Tide"));
}

#[test]
fn draft_name_guidance_agrees_with_portable_validation() {
    let source =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../crowbar-theme/tests/fixtures/theme-v2/valid/harbor");
    for (name, guidance) in [
        ("Harbor: Night", Some("Remove “:” to export.")),
        ("Tide @ Dusk", Some("Remove “@” to export.")),
        ("Tide ~ Dusk", Some("Remove “~” to export.")),
        ("Tide 127.0.0.1", Some("Remove the address.")),
        ("Tide.\u{2067}Dusk", Some("Use a plain name.")),
        ("Marée du soir", None),
    ] {
        assert_eq!(super::name_error(name).as_deref(), guidance);
        let mut family = crowbar_theme::validation::resolve_chain(&source, &[]).unwrap();
        family.attribution.author = Some("Studio".into());
        family.attribution.license = Some("CC0".into());
        family.name = name.into();
        let result = family.portable(&[]);
        if guidance.is_some() {
            assert_eq!(result.unwrap_err().path(), "name");
        } else {
            assert_eq!(result.unwrap().manifest["name"], name);
        }
    }
}

#[test]
fn a_duplicate_keeps_the_shipped_palette_credit_after_the_catalog_is_gone() {
    use crate::appearance::drafts::{self, Draft};

    let folder = tempfile::tempdir().unwrap();
    let installed = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../crowbar-theme");
    let config = folder.path().join("config");
    let paths = AppearancePaths::in_dir(config.clone(), installed.clone());
    let work = Draft::duplicate(&paths, "one-light").unwrap();
    let saved = drafts::save_draft(&paths, &work).unwrap();
    let isolated = AppearancePaths::in_dir(config, folder.path().join("empty"));
    assert!(isolated.theme_store().get_theme("one-light").is_none());
    let target = folder.path().join("Art");
    let mut args = json!({"source":{"draft":saved.id(),"expected_revision":1,"author":"Tide","license":"CC-BY-4.0"},"destination":target});
    let export = |args| dispatch::run_json("theme", "export", args, &isolated).unwrap().1;
    let preview = export(args.clone());
    let credit = preview["attribution"]["credits"].as_str().unwrap_or_default();
    assert!(credit.contains("one-light") && credit.contains("simurai and Atom contributors") && credit.contains("MIT"));
    assert_eq!(preview["attribution"]["author"], "Tide");
    assert_eq!(preview["notices"], json!(["LICENSES.txt"]));
    assert!(preview["included"].as_array().unwrap().is_empty());
    args["confirm"] = preview["review"].clone();
    assert_eq!(export(args)["written"], true);
    assert_eq!(
        fs::read(target.join("LICENSES.txt")).unwrap(),
        fs::read(installed.join("collection/one-dark/LICENSES.txt")).unwrap()
    );
    let copy = export(json!({"source":{"bundle":target},"destination":folder.path().join("again")}));
    assert_eq!(copy["notices"], preview["notices"]);
    assert_eq!(copy["attribution"], preview["attribution"]);
}

#[test]
fn a_personal_theme_keeps_the_collection_credit_when_copied_or_exported_without_the_original() {
    let folder = tempfile::tempdir().unwrap();
    let installed = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../crowbar-theme");
    let config = folder.path().join("config");
    let paths = AppearancePaths::in_dir(config.clone(), installed.clone());
    let source = paths.theme_store().get_theme("one-light").unwrap();
    let credit = source.palette_credit().unwrap().unwrap();
    let notice = fs::read(installed.join("collection/one-dark/LICENSES.txt")).unwrap();
    let run = |paths, action, args| dispatch::run_json("theme", action, args, paths).unwrap().1;
    run(&paths, "create", json!({"name":"First","from":"one-light"}));
    run(
        &paths,
        "save",
        json!({"id":"first","expected_revision":1,"name":"Coast"}),
    );
    let isolated = AppearancePaths::in_dir(config, folder.path().join("empty"));
    let store = isolated.theme_store();
    assert!(store.get_theme("one-light").is_none());
    run(&isolated, "create", json!({"name":"Second","from":"coast"}));
    let coast = store.user_themes_dir().join("coast");
    let before = fs::read(coast.join("theme.json")).unwrap();
    for (name, source) in [
        (
            "Draft",
            json!({"draft":"second","expected_revision":1,"author":"Tide","license":"CC-BY-4.0"}),
        ),
        ("Catalog", json!({"bundle":coast,"author":"Custom","license":"CC0-1.0"})),
    ] {
        let target = folder.path().join(name);
        let mut args = json!({"source":source,"destination":target});
        let review = run(&isolated, "export", args.clone());
        assert_eq!(review["attribution"]["credits"], credit);
        assert_eq!(review["notices"], json!(["LICENSES.txt"]));
        assert_eq!(review["included"], json!([]));
        args["confirm"] = review["review"].clone();
        assert_eq!(run(&isolated, "export", args)["written"], true);
        let copy = crowbar_theme::validation::resolve_chain(&target, &[]).unwrap();
        assert_eq!(copy.attribution.credits.as_ref(), Some(&credit));
        assert_eq!(fs::read(target.join("LICENSES.txt")).unwrap(), notice);
    }
    assert_eq!(fs::read(coast.join("theme.json")).unwrap(), before);
    let mut manifest: serde_json::Value = serde_json::from_slice(&before).unwrap();
    manifest["credits"] = json!("studio@example.org");
    fs::write(coast.join("theme.json"), manifest.to_string()).unwrap();
    let target = folder.path().join("Private");
    let args = json!({"source":{"bundle":coast,"author":"Custom","license":"CC0-1.0"},"destination":target});
    assert_eq!(
        dispatch::run_json("theme", "export", args, &isolated).unwrap_err().kind,
        ErrorKind::InvalidInput
    );
    assert!(!target.exists());
    assert!(!store.active_path().exists());
}

#[test]
fn a_duplicate_cannot_publish_an_unlicensed_recipe_alongside_new_studies() {
    use crate::appearance::drafts::{self, Draft, WallpaperStudy};
    use crowbar_theme::artwork::{Generator, Recipe, Settings};

    let folder = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(folder.path().join("config"), folder.path().join("installed"));
    let mut original = Draft::blank();
    original.name = "Breaker".into();
    let art = |seed| {
        let settings = Settings {
            generator: Generator::Waves,
            seed,
            ..Settings::default()
        };
        WallpaperStudy::render(Recipe::new(settings, &Draft::blank().colors()), &|| false).unwrap()
    };
    let first = art(14);
    original.use_wallpaper(&first, None).unwrap();
    let saved = drafts::save_draft(&paths, &original).unwrap();
    drafts::save_as_theme(&paths, &saved, "Tide").unwrap();
    let copy = Draft::duplicate(&paths, "tide").unwrap();
    drafts::save_draft(&paths, &copy).unwrap();
    let mut copy = drafts::open_draft(&paths, "tide-copy").unwrap();
    copy.use_wallpaper(&first, Some(0)).unwrap();
    copy.use_wallpaper(&art(15), None).unwrap();
    copy.select(0).unwrap();
    drafts::save_draft(&paths, &copy).unwrap();
    let target = folder.path().join("Art");
    let args = json!({"source":{"draft":"tide-copy","expected_revision":2,"author":"Coast","license":"CC0-1.0","include_generated":true},"destination":target});
    let preview = dispatch::run_json("theme", "export", args, &paths).unwrap().1;
    assert_eq!(preview["included"].as_array().unwrap().len(), 1);
    assert_eq!(preview["included"][0]["id"], "waves-2");
    assert_eq!(preview["excluded"][0]["item"], "waves-1");
    assert!(preview["excluded"][0]["reason"].as_str().unwrap().contains("license"));
    assert_eq!(preview["variants"][0]["default"], "waves-2");
    assert!(!target.exists());
}

#[test]
fn a_portable_family_carries_the_required_mit_notices_without_copying_unreviewed_files() {
    let folder = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(folder.path().join("settings"), folder.path().join("installed"));
    let export = |args| dispatch::run_json("theme", "export", args, &paths).unwrap().1;
    let collection = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../crowbar-theme/collection");
    let index = fs::read_to_string(collection.join("community.txt")).unwrap();
    for row in index.lines().chain(["glacier LICENSE"]) {
        let mut fields = row.split_whitespace();
        let family = fields.next().unwrap();
        let notices = fields.collect::<Vec<_>>();
        let source = folder.path().join(family);
        let out = folder.path().join(format!("{family}-export"));
        fs::create_dir_all(source.join("wallpapers")).unwrap();
        let manifest = fs::read(collection.join(family).join("theme.json")).unwrap();
        let mut theme: serde_json::Value = serde_json::from_slice(&manifest).unwrap();
        let artwork = theme["wallpapers"].as_object_mut().unwrap();
        let names = artwork.keys().cloned().collect::<Vec<_>>();
        for (id, art) in artwork {
            art["file"] = json!(format!("{id}.png"));
            fs::write(
                source.join(format!("wallpapers/{id}.png")),
                crate::appearance::tests::ONE_BLUE_PIXEL_PNG,
            )
            .unwrap();
        }
        fs::write(source.join("theme.json"), theme.to_string()).unwrap();
        fs::write(source.join("NOTICES"), "private notes").unwrap();
        let mut args = json!({"source":{"bundle":source,"include":names},"destination":out});
        let preview = export(args.clone());
        assert!(!out.exists());
        assert_eq!(preview["notices"], json!(notices), "{family}");
        assert_eq!(preview["included"].as_array().unwrap().len(), names.len(), "{family}");
        args["confirm"] = preview["review"].clone();
        assert_eq!(export(args)["written"], true);
        for name in &notices {
            let expected = if *name == "LICENSE" {
                collection.join("../../../LICENSE")
            } else {
                collection.join(family).join(name)
            };
            assert_eq!(
                fs::read(out.join(name)).unwrap(),
                fs::read(expected).unwrap(),
                "{family}"
            );
        }
        let copy = export(json!({"source":{"bundle":out,"include":names},"destination":folder.path().join("again")}));
        assert_eq!(copy["notices"], preview["notices"]);
        assert_eq!(copy["attribution"], preview["attribution"]);
        assert_eq!(copy["included"], preview["included"]);
        assert_eq!(fs::read_to_string(source.join("NOTICES")).unwrap(), "private notes");
    }
}

#[test]
fn export_requires_a_matching_review_before_writing_a_new_design() {
    let folder = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(folder.path().join("settings"), folder.path().join("installed"));
    let target = folder.path().join("Cove");
    let root = folder.path().join("original");
    fs::create_dir(&root).unwrap();
    let mut theme = serde_json::to_value(crowbar_theme::builtin::warm_paper()).unwrap();
    theme["backgrounds"] = json!([]);
    theme["author"] = json!(" Coast ");
    let bytes = serde_json::to_vec(&theme).unwrap();
    fs::write(root.join("theme.json"), &bytes).unwrap();
    let mut args = json!({
        "source":{"bundle":root, "author":" Coast ", "license":"CC-BY-4.0"},
        "destination":target
    });
    let export = |args| dispatch::run_json("theme", "export", args, &paths).map(|(_, report)| report);
    let mut wrong = args.clone();
    wrong["source"]["author"] = json!("Coast");
    assert_eq!(export(wrong).unwrap_err().kind, ErrorKind::InvalidInput);
    let review = export(args.clone()).unwrap();
    assert_eq!(review["attribution"]["author"], " Coast ");
    assert_eq!(review["written"], false);
    assert_eq!(review["review"].as_str().unwrap().len(), 64);
    assert!(!target.exists());
    args["confirm"] = review["review"].clone();
    let mut moved = args.clone();
    moved["destination"] = json!(folder.path().join("Other"));
    assert_eq!(export(moved).unwrap_err().kind, ErrorKind::Conflict);
    assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
    let done = export(args.clone()).unwrap();
    assert_eq!(done["written"], true);
    assert_eq!(done["review"], review["review"]);
    assert_eq!(export(args).unwrap_err().kind, ErrorKind::Conflict);
    assert_eq!(fs::read(root.join("theme.json")).unwrap(), bytes);
    assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 2);
    let result = crowbar_theme::validation::resolve_bundle(&target, &Default::default()).unwrap();
    assert_eq!(result.report.schema_version, 2);
    assert_eq!(
        result.variants["warm-paper"].colors,
        crowbar_theme::builtin::warm_paper().colors
    );
    assert_eq!(result.attribution.author.as_deref(), Some(" Coast "));
    assert!(result.report.export_restrictions.is_empty());
}

#[test]
fn private_draft_export_flattens_every_tone_but_only_shares_cleared_recipes() {
    use crate::appearance::{drafts, tests::ONE_BLUE_PIXEL_PNG};
    use crowbar_theme::{
        Appearance,
        validation::{LocalCatalog, resolve_bundle},
    };

    let root = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(root.path().join("config"), root.path().join("system"));
    let invoke = |action, args| dispatch::run_json("theme", action, args, &paths).map(|(_, value)| value);
    let image = root.path().join("private-beach.png");
    fs::write(&image, ONE_BLUE_PIXEL_PNG).unwrap();
    invoke("create", json!({"name":"Old private name","image":image})).unwrap();
    let edit = |rev, mut args: serde_json::Value| {
        args["id"] = json!("old-private-name");
        args["expected_revision"] = json!(rev);
        invoke("edit", args).unwrap()
    };
    edit(
        1,
        json!({"name":"Surf","color":{"action":"set","role":"keyword","value":"#3456cd"},"generate":{"generator":"waves","seed":7}}),
    );
    edit(
        2,
        json!({"color":{"action":"lock","role":"focus"},"generate":{"generator":"waves","seed":19}}),
    );
    edit(3, json!({"color":{"action":"companion"},"select":0}));
    let design = drafts::open_draft(&paths, "old-private-name").unwrap();
    let snapshot = design.saved().unwrap();
    let stored = paths.config_dir().join("theme-drafts/old-private-name");
    let original = fs::read(stored.join("draft.json")).unwrap();
    let target = root.path().join("Surf");
    let mut args = json!({"source":{"draft":"old-private-name","expected_revision":4,"author":"Blue Studio","license":"CC-BY-4.0"},"destination":target});
    let review = invoke("export", args.clone()).unwrap();
    assert_eq!(review["included"], json!([]));
    assert_eq!(review["excluded"].as_array().unwrap().len(), 3);
    assert!(
        review["variants"]
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["default"].is_null())
    );
    args["source"]["include_generated"] = json!(true);
    let mut stale = args.clone();
    stale["confirm"] = review["review"].clone();
    assert_eq!(invoke("export", stale).unwrap_err().kind, ErrorKind::Conflict);
    let preview = invoke("export", args.clone()).unwrap();
    assert_eq!(
        preview["excluded"],
        json!([{"item":"photo-1","reason":"Private picture"}])
    );
    assert_eq!(preview["included"].as_array().unwrap().len(), 2);
    assert_eq!(preview["default_variant"], "light");
    assert_eq!(preview["id"], "surf");
    assert_eq!(preview["variants"].as_array().unwrap().len(), 3);
    for choice in preview["variants"].as_array().unwrap() {
        assert_eq!(choice["original"], "photo-1");
        assert_eq!(choice["default"], "waves-2");
        assert_eq!(choice["wallpapers"], json!(["waves-2", "waves-3"]));
    }
    assert!(!target.exists());
    args["confirm"] = preview["review"].clone();
    invoke("export", args).unwrap();
    let manifest = fs::read_to_string(target.join("theme.json")).unwrap();
    for private in [
        "old-private-name",
        "private-beach",
        "revision",
        "history",
        "locked",
        "samples",
        "theme-drafts",
        root.path().to_str().unwrap(),
    ] {
        assert!(!manifest.contains(private));
        assert!(!preview.to_string().contains(private));
    }
    assert_eq!(fs::read_dir(&target).unwrap().count(), 2);
    let release = resolve_bundle(&target, &LocalCatalog::new()).unwrap();
    assert_eq!(release.variants.len(), 3);
    for tone in Appearance::ALL {
        assert_eq!(release.variants[tone.as_str()].colors, design.colors_for(tone));
    }
    for (i, id) in [(1, "waves-2"), (2, "waves-3")] {
        let art = &release.wallpapers[id];
        assert_eq!(art.attribution, release.attribution);
        assert_eq!(art.bytes, design.pictures()[i].recipe().unwrap().encode().unwrap());
    }
    assert_eq!(fs::read(stored.join("draft.json")).unwrap(), original);
    assert_eq!(
        drafts::open_draft(&paths, "old-private-name").unwrap().saved(),
        Some(snapshot)
    );
    assert!(!paths.theme_store().appearance_directory().exists());
    assert!(!paths.theme_store().user_themes_dir().exists());
}

#[test]
fn export_refuses_a_changed_source_parent_directory_or_destination_without_staging() {
    use std::{os::unix::fs::symlink, path::Path};

    let root = tempfile::tempdir().unwrap();
    let base = root.path();
    let paths = AppearancePaths::in_dir(base.join("config"), base.join("system"));
    let source = base.join("source");
    let parent = base.join("output");
    for dir in [&source, &parent, paths.config_dir(), paths.system_themes_dir()] {
        fs::create_dir(dir).unwrap();
    }
    let mut theme: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../crowbar-theme/tests/fixtures/theme-v2/valid/harbor/theme.json"
    ))
    .unwrap();
    theme["author"] = json!("Studio");
    theme["license"] = json!("CC0-1.0");
    let write = |value: &serde_json::Value| fs::write(source.join("theme.json"), value.to_string()).unwrap();
    write(&theme);
    let target = parent.join("new");
    let args = json!({"source":{"bundle":source},"destination":target});
    let export = |args| dispatch::run_json("theme", "export", args, &paths).map(|(_, value)| value);
    let mut commit = args.clone();
    commit["confirm"] = export(args.clone()).unwrap()["review"].clone();
    let mut modified = theme.clone();
    modified["variants"]["dark"]["colors"]["accent"] = json!("#456789");
    write(&modified);
    assert_eq!(export(commit.clone()).unwrap_err().kind, ErrorKind::Conflict);
    write(&theme);
    fs::rename(&parent, base.join("old-parent")).unwrap();
    fs::create_dir(&parent).unwrap();
    assert_eq!(export(commit).unwrap_err().kind, ErrorKind::Conflict);
    symlink(&parent, base.join("alias")).unwrap();
    symlink(&source, base.join("linked-source")).unwrap();
    for location in [
        base.join("alias/new"),
        source.join("new"),
        base.join("absent/new"),
        paths.config_dir().join("new"),
        paths.system_themes_dir().join("new"),
        Path::new("relative").into(),
    ] {
        let mut blocked = args.clone();
        blocked["destination"] = json!(location);
        assert_eq!(export(blocked).unwrap_err().kind, ErrorKind::InvalidInput);
        assert!(!location.exists());
    }
    let mut changed = args.clone();
    changed["source"]["bundle"] = json!(base.join("linked-source"));
    assert_eq!(export(changed).unwrap_err().kind, ErrorKind::InvalidInput);
    let mut reviewed = args.clone();
    reviewed["confirm"] = export(args).unwrap()["review"].clone();
    fs::write(&target, "keep").unwrap();
    assert_eq!(export(reviewed).unwrap_err().kind, ErrorKind::Conflict);
    assert_eq!(fs::read_to_string(target).unwrap(), "keep");
    assert_eq!(fs::read_dir(&parent).unwrap().count(), 1);
    assert_eq!(fs::read_dir(&source).unwrap().count(), 1);
    assert_eq!(
        fs::read_to_string(source.join("theme.json")).unwrap(),
        theme.to_string()
    );
}

#[test]
fn a_failed_staging_check_cleans_up_and_a_competing_directory_is_never_replaced() {
    use super::{Destination, ExportSource};
    use crowbar_theme::validation::resolve_chain;

    let root = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(root.path().join("config"), root.path().join("system"));
    let source = root.path().join("source");
    fs::create_dir(&source).unwrap();
    let mut value: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../crowbar-theme/tests/fixtures/theme-v2/valid/harbor/theme.json"
    ))
    .unwrap();
    value["license"] = json!("CC0");
    value["author"] = json!("Author");
    fs::write(source.join("theme.json"), value.to_string()).unwrap();
    let request = ExportSource::Bundle {
        bundle: source.clone(),
        parents: Vec::new(),
        include: Vec::new(),
    };
    let target = root.path().join("copy");
    let mut plan = resolve_chain(&source, &[]).unwrap().portable(&[]).unwrap();
    let dest = || Destination::inspect(&paths, &target, &request).unwrap();
    plan.manifest["history"] = json!(true);
    assert_eq!(dest().publish(&plan).unwrap_err().kind, ErrorKind::IoError);
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
    plan.manifest = value;
    let ready = dest();
    fs::create_dir(&target).unwrap();
    assert_eq!(ready.publish(&plan).unwrap_err().kind, ErrorKind::Conflict);
    assert_eq!(fs::read_dir(target).unwrap().count(), 0);
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 2);
}
